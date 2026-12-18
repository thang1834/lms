//! Tuition refunds for paid course orders (phase 8,
//! ADR-0012, migration 0068).
//!
//! Before the course starts (`attendedSessions = 0`) the
//! refund is 100% of the order's final amount; after
//! partial study it is pro-rated by the sessions not yet
//! attended (`final * (total - attended) / total`, integer
//! VND, rounded down) minus the per-center administrative
//! fee from `refund_policies` (no policy row = fee 0 until
//! the center configures one). The refund is its own
//! transaction record with an amount snapshot; the order
//! row is never edited. Two people are required
//! (ADR-0012): the requester can neither approve/reject
//! their own request nor record its payout
//! (`403 REFUND_SELF_APPROVAL`, also a database CHECK,
//! mirroring payroll). Recording the payout (manual bank
//! transfer or cash, reference entered by staff; the
//! system sends no money and stores no bank account)
//! withdraws the course enrollment in the same
//! transaction. One non-rejected refund per order: a
//! rejected request frees the order for a corrected one.
//!
//! Explicit assumptions pending the owner's decision:
//! attended sessions are stated by the requesting finance
//! staff because course enrollments are not class-linked,
//! so attendance cannot be derived yet; access ends when
//! the payout is recorded, not at approval; practice-pack
//! orders, invoice/receipt documents, debt/installments
//! and student/parent self-service requests are later
//! slices. Roles follow RBAC matrix 3.7
//! (`refunds:create/approve`): SUPER_ADMIN and
//! ACADEMIC_MANAGER create/read/decide/pay out,
//! SUPER_ADMIN alone configures the fee; everyone else,
//! including platform accounts, is refused, and a refund
//! or order outside the caller's center answers the same
//! not-found as a missing one.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::billing::handler::{fresh_prefixed_order_code, require_payments};
use crate::modules::teacher::handler::audit_tx;

/// Roles that create, read, decide and pay out refunds
/// (RBAC matrix 3.7, `refunds:create/approve`).
const FINANCE_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Role that configures the administrative fee.
const CONFIGURE_ROLES: [&str; 1] = ["SUPER_ADMIN"];
pub(crate) const REFUND_STATUSES: [&str; 4] = ["pending", "approved", "rejected", "paid"];
const PAYOUT_METHODS: [&str; 2] = ["bank_transfer", "cash"];
const MAX_REASON_CHARS: usize = 1000;
const MAX_REFERENCE_CHARS: usize = 100;
const MAX_ADMIN_FEE_VND: i64 = 1_000_000_000_000;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create a refund request for one paid course order.
/// The amount is computed by the server from the order
/// snapshot, the course session count and the center fee;
/// the client states only how many sessions were attended
/// and why.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateRefundRequest {
    /// Sessions already attended (0 = before the course
    /// starts, refunded at 100% with no fee).
    pub attended_sessions: i64,
    pub reason: String,
}

/// Approve or reject a pending refund. A note is required
/// when rejecting, optional when approving.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecideRefundRequest {
    pub note: Option<String>,
}

/// Record the manual payout of an approved refund.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarkRefundPaidRequest {
    /// `bank_transfer` or `cash`.
    pub payout_method: String,
    /// Bank transaction reference or cash receipt note.
    pub payout_reference: Option<String>,
}

/// The per-center refund policy. `adminFeeVnd` is deducted
/// from a partial-study refund only; 0 until configured.
#[derive(Serialize, Deserialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RefundPolicy {
    pub admin_fee_vnd: i64,
}

/// One tuition refund transaction with its amount
/// snapshot and four-eyes trail.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CourseRefund {
    pub id: String,
    /// Unique refund code (`RFD...`), the payout reference.
    pub refund_code: String,
    pub order_id: String,
    pub order_code: String,
    pub course_id: String,
    pub course_code: String,
    pub course_name: String,
    pub student_id: String,
    pub student_name: String,
    /// `pending`, `approved`, `rejected` or `paid`.
    pub status: String,
    pub order_final_amount_vnd: i64,
    pub total_sessions: i64,
    pub attended_sessions: i64,
    pub gross_refund_vnd: i64,
    pub admin_fee_vnd: i64,
    pub refund_amount_vnd: i64,
    pub reason: String,
    pub requested_by_id: String,
    pub requested_by_name: String,
    pub decided_by_name: Option<String>,
    pub decided_at: Option<String>,
    pub decision_note: Option<String>,
    /// `bank_transfer` or `cash`, once paid.
    pub payout_method: Option<String>,
    pub payout_reference: Option<String>,
    pub paid_by_name: Option<String>,
    pub paid_at: Option<String>,
    pub created_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListRefundsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `pending`, `approved`, `rejected` or `paid`.
    pub status: Option<String>,
}

// ---------------------------------------------------------------------
// Pure decision logic (unit-tested without a database)
// ---------------------------------------------------------------------

/// The ADR-0012 amount: `(gross, fee, net)` in integer
/// VND. Zero attended sessions refunds the full final
/// amount with no fee; partial study pro-rates by the
/// unattended sessions (rounded down) and deducts the
/// configured fee, never below zero.
pub(crate) fn compute_refund(
    final_amount_vnd: i64,
    total_sessions: i64,
    attended_sessions: i64,
    configured_fee_vnd: i64,
) -> (i64, i64, i64) {
    if attended_sessions == 0 {
        return (final_amount_vnd, 0, final_amount_vnd);
    }
    let remaining = (total_sessions - attended_sessions).max(0);
    // i128 keeps final (<= 1e12) * sessions (<= 500) exact.
    let gross = i64::try_from(
        i128::from(final_amount_vnd) * i128::from(remaining) / i128::from(total_sessions.max(1)),
    )
    .unwrap_or(0);
    let fee = configured_fee_vnd.clamp(0, gross);
    (gross, fee, gross - fee)
}

/// Whether a refund in `status` may move to `next`:
/// `pending -> approved|rejected`, `approved -> paid`.
/// Everything else (including deciding twice or paying a
/// pending/rejected refund) is refused.
pub(crate) fn transition_allowed(status: &str, next: &str) -> bool {
    matches!(
        (status, next),
        ("pending", "approved" | "rejected") | ("approved", "paid")
    )
}

fn refund_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "REFUND_NOT_FOUND",
        "Refund not found.",
    )
}

fn order_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "ORDER_NOT_FOUND",
        "Course order not found.",
    )
}

fn self_approval() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "REFUND_SELF_APPROVAL",
        "The refund requester cannot decide or pay out their own refund.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "REFUND_INVALID_TRANSITION",
        "The refund is not in a state that allows this action.",
    )
}

fn clean_text(value: &str, max_chars: usize) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        None
    } else {
        Some(trimmed.to_string())
    }
}

const REFUND_COLUMNS: &str = "r.id::text AS id, r.refund_code, \
     r.order_id::text AS order_id, o.order_code, \
     o.course_id::text AS course_id, co.code AS course_code, \
     co.name AS course_name, o.student_id::text AS student_id, \
     su.full_name AS student_name, r.status, \
     r.order_final_amount_vnd, r.total_sessions, \
     r.attended_sessions, r.gross_refund_vnd, r.admin_fee_vnd, \
     r.refund_amount_vnd, r.reason, \
     r.requested_by::text AS requested_by_id, \
     ru.full_name AS requested_by_name, \
     du.full_name AS decided_by_name, \
     r.decided_at::text AS decided_at, r.decision_note, \
     r.payout_method, r.payout_reference, \
     pu.full_name AS paid_by_name, r.paid_at::text AS paid_at, \
     r.created_at::text AS created_at";

const REFUND_JOINS: &str = "FROM course_refunds r \
     JOIN course_orders o ON o.id = r.order_id \
     JOIN courses co ON co.id = o.course_id \
     JOIN users su ON su.id = o.student_id \
     JOIN users ru ON ru.id = r.requested_by \
     LEFT JOIN users du ON du.id = r.decided_by \
     LEFT JOIN users pu ON pu.id = r.paid_by";

fn refund_from_row(row: &sqlx::postgres::PgRow) -> Result<CourseRefund, ApiError> {
    Ok(CourseRefund {
        id: row.try_get("id")?,
        refund_code: row.try_get("refund_code")?,
        order_id: row.try_get("order_id")?,
        order_code: row.try_get("order_code")?,
        course_id: row.try_get("course_id")?,
        course_code: row.try_get("course_code")?,
        course_name: row.try_get("course_name")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        status: row.try_get("status")?,
        order_final_amount_vnd: row.try_get("order_final_amount_vnd")?,
        total_sessions: i64::from(row.try_get::<i32, _>("total_sessions")?),
        attended_sessions: i64::from(row.try_get::<i32, _>("attended_sessions")?),
        gross_refund_vnd: row.try_get("gross_refund_vnd")?,
        admin_fee_vnd: row.try_get("admin_fee_vnd")?,
        refund_amount_vnd: row.try_get("refund_amount_vnd")?,
        reason: row.try_get("reason")?,
        requested_by_id: row.try_get("requested_by_id")?,
        requested_by_name: row.try_get("requested_by_name")?,
        decided_by_name: row.try_get("decided_by_name")?,
        decided_at: row.try_get("decided_at")?,
        decision_note: row.try_get("decision_note")?,
        payout_method: row.try_get("payout_method")?,
        payout_reference: row.try_get("payout_reference")?,
        paid_by_name: row.try_get("paid_by_name")?,
        paid_at: row.try_get("paid_at")?,
        created_at: row.try_get("created_at")?,
    })
}

async fn load_refund(
    pool: &sqlx::PgPool,
    center_id: &str,
    refund_id: &str,
) -> Result<CourseRefund, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {REFUND_COLUMNS} {REFUND_JOINS} \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL"
    )))
    .bind(refund_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => refund_from_row(&row),
        None => Err(refund_not_found()),
    }
}

// ---------------------------------------------------------------------
// Endpoints: policy
// ---------------------------------------------------------------------

/// `GET /api/v1/refund-policy` — the center fee (0 when
/// never configured).
#[utoipa::path(
    get,
    path = "/api/v1/refund-policy",
    tag = "billing",
    description = "Read the center refund policy: the administrative fee deducted from a partial-study refund (ADR-0012). A center that never configured one reads adminFeeVnd 0. Requires permission refunds:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Refund policy", body = Envelope<RefundPolicy>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_refund_policy(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<RefundPolicy>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_payments(&state, &headers, "refunds:read", &FINANCE_ROLES).await?;
    let admin_fee_vnd: Option<i64> = sqlx::query_scalar(
        "SELECT admin_fee_vnd FROM refund_policies \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .fetch_optional(&state.pool)
    .await?;
    Ok(Envelope::ok(RefundPolicy {
        admin_fee_vnd: admin_fee_vnd.unwrap_or(0),
    }))
}

/// `PUT /api/v1/refund-policy` — set the center fee
/// (`SUPER_ADMIN` only); pending refunds keep their
/// snapshot.
#[utoipa::path(
    put,
    path = "/api/v1/refund-policy",
    tag = "billing",
    description = "Set the center refund administrative fee in integer VND (ADR-0012: deducted from a partial-study refund only, never from a before-start 100% refund). Pending refunds keep the fee snapshot taken at creation. Requires permission refunds:configure (SUPER_ADMIN only).",
    request_body = RefundPolicy,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated refund policy", body = Envelope<RefundPolicy>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_refund_policy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RefundPolicy>,
) -> Result<Json<Envelope<RefundPolicy>>, ApiError> {
    let (caller, center_id, _roles) =
        require_payments(&state, &headers, "refunds:configure", &CONFIGURE_ROLES).await?;
    if !(0..=MAX_ADMIN_FEE_VND).contains(&body.admin_fee_vnd) {
        return Err(ApiError::validation(
            "adminFeeVnd must be between 0 and 1000000000000.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    // Serialize policy writes per center so the partial
    // unique index never has to arbitrate a race.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("refund-policy:{center_id}"))
        .execute(&mut *tx)
        .await?;
    let updated = sqlx::query(
        "UPDATE refund_policies SET admin_fee_vnd = $3, \
             updated_at = now(), updated_by = $2::uuid \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(body.admin_fee_vnd)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        sqlx::query(
            "INSERT INTO refund_policies \
                 (center_id, admin_fee_vnd, created_by, updated_by) \
             VALUES ($1::uuid, $3, $2::uuid, $2::uuid)",
        )
        .bind(&center_id)
        .bind(caller.user_id())
        .bind(body.admin_fee_vnd)
        .execute(&mut *tx)
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "billing.refund_policy_updated",
        "refund_policy",
        &center_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(RefundPolicy {
        admin_fee_vnd: body.admin_fee_vnd,
    }))
}

// ---------------------------------------------------------------------
// Endpoints: refunds
// ---------------------------------------------------------------------

/// `POST /api/v1/course-orders/{id}/refunds` — create a
/// pending refund request on a paid order.
#[utoipa::path(
    post,
    path = "/api/v1/course-orders/{id}/refunds",
    tag = "billing",
    description = "Create a pending tuition refund request for a paid course order (ADR-0012). The server computes the amount: attendedSessions 0 refunds 100% of the order final amount with no fee; partial study pro-rates by unattended sessions of the course total, minus the center administrative fee. A non-paid order answers 409 REFUND_ORDER_NOT_PAID, a zero-value order (100% discount) or a fee that consumes the whole amount 422 REFUND_AMOUNT_ZERO, attendedSessions above the course total 422 REFUND_SESSIONS_EXCEEDED, and an order that already has a non-rejected refund 409 REFUND_ALREADY_EXISTS; an order outside the center answers ORDER_NOT_FOUND. The requester cannot later decide or pay out this refund. Requires permission refunds:create (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Course order id")),
    request_body = CreateRefundRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Pending refund request", body = Envelope<CourseRefund>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_refund(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(order_id): Path<String>,
    Json(body): Json<CreateRefundRequest>,
) -> Result<(StatusCode, Json<Envelope<CourseRefund>>), ApiError> {
    let (caller, center_id, _roles) =
        require_payments(&state, &headers, "refunds:create", &FINANCE_ROLES).await?;
    if uuid::Uuid::parse_str(&order_id).is_err() {
        return Err(order_not_found());
    }
    let reason = clean_text(&body.reason, MAX_REASON_CHARS)
        .ok_or_else(|| ApiError::validation("reason must be 1 to 1000 characters."))?;
    if body.attended_sessions < 0 {
        return Err(ApiError::validation(
            "attendedSessions must not be negative.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    // Lock the order row: concurrent refund creations for
    // one order serialize here, and the partial unique
    // index is the backstop.
    let order = sqlx::query(
        "SELECT o.status, o.final_amount_vnd, co.total_sessions \
         FROM course_orders o \
         JOIN courses co ON co.id = o.course_id \
         WHERE o.id = $1::uuid AND o.center_id = $2::uuid \
           AND o.deleted_at IS NULL \
         FOR UPDATE OF o",
    )
    .bind(&order_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(order) = order else {
        return Err(order_not_found());
    };
    let status: String = order.try_get("status")?;
    if status != "paid" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "REFUND_ORDER_NOT_PAID",
            "Only a paid course order can be refunded.",
        ));
    }
    let final_amount_vnd: i64 = order.try_get("final_amount_vnd")?;
    let total_sessions = i64::from(order.try_get::<i32, _>("total_sessions")?);
    if body.attended_sessions > total_sessions {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "REFUND_SESSIONS_EXCEEDED",
            "attendedSessions exceeds the course total sessions.",
        ));
    }
    let existing: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM course_refunds \
         WHERE order_id = $1::uuid AND status <> 'rejected' \
           AND deleted_at IS NULL)",
    )
    .bind(&order_id)
    .fetch_one(&mut *tx)
    .await?;
    if existing {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "REFUND_ALREADY_EXISTS",
            "This order already has a refund that was not rejected.",
        ));
    }
    let configured_fee_vnd: Option<i64> = sqlx::query_scalar(
        "SELECT admin_fee_vnd FROM refund_policies \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (gross, fee, net) = compute_refund(
        final_amount_vnd,
        total_sessions,
        body.attended_sessions,
        configured_fee_vnd.unwrap_or(0),
    );
    if net <= 0 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "REFUND_AMOUNT_ZERO",
            "The computed refund amount is zero.",
        ));
    }
    let refund_id: String = sqlx::query_scalar(
        "INSERT INTO course_refunds \
             (center_id, refund_code, order_id, \
              order_final_amount_vnd, total_sessions, \
              attended_sessions, gross_refund_vnd, \
              admin_fee_vnd, refund_amount_vnd, reason, \
              requested_by, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3::uuid, $4, $5, $6, $7, $8, \
                 $9, $10, $11::uuid, $11::uuid, $11::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(fresh_prefixed_order_code("RFD"))
    .bind(&order_id)
    .bind(final_amount_vnd)
    .bind(i32::try_from(total_sessions).unwrap_or(0))
    .bind(i32::try_from(body.attended_sessions).unwrap_or(0))
    .bind(gross)
    .bind(fee)
    .bind(net)
    .bind(&reason)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "billing.refund_requested",
        "course_refund",
        &refund_id,
    )
    .await?;
    tx.commit().await?;
    let refund = load_refund(&state.pool, &center_id, &refund_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(refund)))
}

/// `GET /api/v1/refunds` — center refund list, newest
/// first.
#[utoipa::path(
    get,
    path = "/api/v1/refunds",
    tag = "billing",
    description = "List tuition refunds of the caller's center newest first, paginated page/perPage (default 20, max 100), optionally filtered by status pending/approved/rejected/paid. Requires permission refunds:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(ListRefundsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of refunds with meta", body = Envelope<Vec<CourseRefund>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_refunds(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListRefundsQuery>,
) -> Result<Json<Envelope<Vec<CourseRefund>>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_payments(&state, &headers, "refunds:read", &FINANCE_ROLES).await?;
    if let Some(status) = query.status.as_deref() {
        if !REFUND_STATUSES.contains(&status) {
            return Err(ApiError::validation(
                "status must be pending, approved, rejected or paid.",
            ));
        }
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "r.center_id = $1::uuid AND r.deleted_at IS NULL \
         AND ($2::text IS NULL OR r.status = $2)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM course_refunds r WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {REFUND_COLUMNS} {REFUND_JOINS} WHERE {scope} \
         ORDER BY r.created_at DESC, r.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut refunds = Vec::with_capacity(rows.len());
    for row in &rows {
        refunds.push(refund_from_row(row)?);
    }
    Ok(Envelope::paged(refunds, page_meta(page, per_page, total)))
}

/// `GET /api/v1/refunds/{id}` — one refund of the center.
#[utoipa::path(
    get,
    path = "/api/v1/refunds/{id}",
    tag = "billing",
    description = "Read one tuition refund of the caller's center; outside the center answers REFUND_NOT_FOUND. Requires permission refunds:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Refund id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Refund", body = Envelope<CourseRefund>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_refund(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(refund_id): Path<String>,
) -> Result<Json<Envelope<CourseRefund>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_payments(&state, &headers, "refunds:read", &FINANCE_ROLES).await?;
    if uuid::Uuid::parse_str(&refund_id).is_err() {
        return Err(refund_not_found());
    }
    Ok(Envelope::ok(
        load_refund(&state.pool, &center_id, &refund_id).await?,
    ))
}

/// Shared approve/reject path: locks the refund, enforces
/// the state machine and four-eyes, records the decision
/// and the audit entry in one transaction.
async fn decide_refund(
    state: &AppState,
    headers: &HeaderMap,
    refund_id: &str,
    next_status: &str,
    note: Option<&str>,
) -> Result<CourseRefund, ApiError> {
    let (caller, center_id, _roles) =
        require_payments(state, headers, "refunds:approve", &FINANCE_ROLES).await?;
    if uuid::Uuid::parse_str(refund_id).is_err() {
        return Err(refund_not_found());
    }
    let note = match note {
        Some(value) => Some(clean_text(value, MAX_REASON_CHARS).ok_or_else(|| {
            ApiError::validation("note must be 1 to 1000 characters when present.")
        })?),
        None => None,
    };
    if next_status == "rejected" && note.is_none() {
        return Err(ApiError::validation(
            "note is required when rejecting a refund.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    let row = sqlx::query(
        "SELECT status, requested_by::text AS requested_by \
         FROM course_refunds \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(refund_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(refund_not_found());
    };
    let status: String = row.try_get("status")?;
    if !transition_allowed(&status, next_status) {
        return Err(invalid_transition());
    }
    let requested_by: String = row.try_get("requested_by")?;
    if requested_by == caller.user_id() {
        return Err(self_approval());
    }
    sqlx::query(
        "UPDATE course_refunds SET status = $3, \
             decided_by = $4::uuid, decided_at = now(), \
             decision_note = $5, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(refund_id)
    .bind(&center_id)
    .bind(next_status)
    .bind(caller.user_id())
    .bind(note.as_deref())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        if next_status == "approved" {
            "billing.refund_approved"
        } else {
            "billing.refund_rejected"
        },
        "course_refund",
        refund_id,
    )
    .await?;
    tx.commit().await?;
    load_refund(&state.pool, &center_id, refund_id).await
}

/// `POST /api/v1/refunds/{id}/approve` — second-person
/// approval of a pending refund.
#[utoipa::path(
    post,
    path = "/api/v1/refunds/{id}/approve",
    tag = "billing",
    description = "Approve a pending tuition refund (ADR-0012 two-person rule: the requester answers 403 REFUND_SELF_APPROVAL; a refund not pending answers 409 REFUND_INVALID_TRANSITION; outside the center REFUND_NOT_FOUND). Approval moves no money and keeps course access until the payout is recorded. Requires permission refunds:approve (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Refund id")),
    request_body = DecideRefundRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Approved refund", body = Envelope<CourseRefund>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn approve_refund(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(refund_id): Path<String>,
    Json(body): Json<DecideRefundRequest>,
) -> Result<Json<Envelope<CourseRefund>>, ApiError> {
    let refund = decide_refund(
        &state,
        &headers,
        &refund_id,
        "approved",
        body.note.as_deref(),
    )
    .await?;
    Ok(Envelope::ok(refund))
}

/// `POST /api/v1/refunds/{id}/reject` — second-person
/// rejection with a required note; frees the order for a
/// corrected request.
#[utoipa::path(
    post,
    path = "/api/v1/refunds/{id}/reject",
    tag = "billing",
    description = "Reject a pending tuition refund with a required note (ADR-0012 two-person rule: the requester answers 403 REFUND_SELF_APPROVAL; a refund not pending answers 409 REFUND_INVALID_TRANSITION; outside the center REFUND_NOT_FOUND). A rejected refund frees the order for a corrected request. Requires permission refunds:approve (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Refund id")),
    request_body = DecideRefundRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Rejected refund", body = Envelope<CourseRefund>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reject_refund(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(refund_id): Path<String>,
    Json(body): Json<DecideRefundRequest>,
) -> Result<Json<Envelope<CourseRefund>>, ApiError> {
    let refund = decide_refund(
        &state,
        &headers,
        &refund_id,
        "rejected",
        body.note.as_deref(),
    )
    .await?;
    Ok(Envelope::ok(refund))
}

/// `POST /api/v1/refunds/{id}/mark-paid` — record the
/// manual payout and withdraw course access.
#[utoipa::path(
    post,
    path = "/api/v1/refunds/{id}/mark-paid",
    tag = "billing",
    description = "Record the manual payout of an approved tuition refund (bank_transfer or cash, optional reference; the system sends no money and stores no bank account). The requester answers 403 REFUND_SELF_APPROVAL, a refund not approved 409 REFUND_INVALID_TRANSITION, outside the center REFUND_NOT_FOUND. The course enrollment bought by the order is withdrawn in the same transaction. Requires permission refunds:approve (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Refund id")),
    request_body = MarkRefundPaidRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Paid refund", body = Envelope<CourseRefund>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn mark_refund_paid(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(refund_id): Path<String>,
    Json(body): Json<MarkRefundPaidRequest>,
) -> Result<Json<Envelope<CourseRefund>>, ApiError> {
    let (caller, center_id, _roles) =
        require_payments(&state, &headers, "refunds:approve", &FINANCE_ROLES).await?;
    if uuid::Uuid::parse_str(&refund_id).is_err() {
        return Err(refund_not_found());
    }
    if !PAYOUT_METHODS.contains(&body.payout_method.as_str()) {
        return Err(ApiError::validation(
            "payoutMethod must be bank_transfer or cash.",
        ));
    }
    let reference = match body.payout_reference.as_deref() {
        Some(value) => Some(clean_text(value, MAX_REFERENCE_CHARS).ok_or_else(|| {
            ApiError::validation("payoutReference must be 1 to 100 characters when present.")
        })?),
        None => None,
    };
    let mut tx = state.pool.begin().await?;
    let row = sqlx::query(
        "SELECT status, requested_by::text AS requested_by, \
             order_id::text AS order_id \
         FROM course_refunds \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(&refund_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(refund_not_found());
    };
    let status: String = row.try_get("status")?;
    if !transition_allowed(&status, "paid") {
        return Err(invalid_transition());
    }
    let requested_by: String = row.try_get("requested_by")?;
    if requested_by == caller.user_id() {
        return Err(self_approval());
    }
    let order_id: String = row.try_get("order_id")?;
    sqlx::query(
        "UPDATE course_refunds SET status = 'paid', \
             payout_method = $3, payout_reference = $4, \
             paid_by = $5::uuid, paid_at = now(), \
             updated_at = now(), updated_by = $5::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(&refund_id)
    .bind(&center_id)
    .bind(&body.payout_method)
    .bind(reference.as_deref())
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    // Access ends with the payout: withdraw the enrollment
    // this order bought (a no-op if already withdrawn).
    sqlx::query(
        "UPDATE course_enrollments SET status = 'withdrawn', \
             withdrawn_at = now(), updated_at = now(), \
             updated_by = $3::uuid \
         WHERE order_id = $1::uuid AND center_id = $2::uuid \
           AND status = 'active' AND deleted_at IS NULL",
    )
    .bind(&order_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "billing.refund_paid",
        "course_refund",
        &refund_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_refund(&state.pool, &center_id, &refund_id).await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn before_start_refunds_everything_without_fee() {
        // ADR-0012: 100% before the course starts, and the
        // configured fee never applies.
        assert_eq!(
            compute_refund(2_000_000, 20, 0, 200_000),
            (2_000_000, 0, 2_000_000)
        );
    }

    #[test]
    fn partial_study_pro_rates_and_deducts_fee() {
        // 5 of 20 sessions attended: 15/20 of 2,000,000
        // minus the 200,000 fee.
        assert_eq!(
            compute_refund(2_000_000, 20, 5, 200_000),
            (1_500_000, 200_000, 1_300_000)
        );
        // No configured policy: fee 0.
        assert_eq!(
            compute_refund(2_000_000, 20, 5, 0),
            (1_500_000, 0, 1_500_000)
        );
    }

    #[test]
    fn pro_rata_rounds_down_and_fee_never_exceeds_gross() {
        // 1 of 3 sessions left on 1,000,000 -> 333,333.
        assert_eq!(compute_refund(1_000_000, 3, 2, 0), (333_333, 0, 333_333));
        // A fee above the gross is clamped, net floors at 0
        // (the handler then refuses with REFUND_AMOUNT_ZERO).
        assert_eq!(
            compute_refund(1_000_000, 10, 9, 500_000),
            (100_000, 100_000, 0)
        );
        // Fully attended: nothing left to refund.
        assert_eq!(compute_refund(1_000_000, 10, 10, 0), (0, 0, 0));
    }

    #[test]
    fn state_machine_only_allows_the_documented_moves() {
        assert!(transition_allowed("pending", "approved"));
        assert!(transition_allowed("pending", "rejected"));
        assert!(transition_allowed("approved", "paid"));
        for (from, to) in [
            ("pending", "paid"),
            ("approved", "approved"),
            ("approved", "rejected"),
            ("rejected", "approved"),
            ("rejected", "paid"),
            ("paid", "paid"),
            ("paid", "approved"),
        ] {
            assert!(!transition_allowed(from, to), "{from} -> {to}");
        }
    }

    #[test]
    fn roles_are_the_matrix_finance_roles_only() {
        assert_eq!(FINANCE_ROLES, ["SUPER_ADMIN", "ACADEMIC_MANAGER"]);
        assert_eq!(CONFIGURE_ROLES, ["SUPER_ADMIN"]);
        assert_eq!(REFUND_STATUSES, ["pending", "approved", "rejected", "paid"]);
    }
}
