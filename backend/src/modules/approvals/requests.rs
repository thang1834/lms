//! HTTP handlers for the generic approval workflow
//! (phase 1, feature 52): a staff member records one
//! center-scoped approval request -- class transfer,
//! enrollment deferral, tuition refund, discount,
//! payroll adjustment, leave request or other -- with an
//! optional generic `subjectId` (no foreign key: the
//! subject belongs to its own module), an optional
//! non-negative `amountMinor`, an optional due time, and
//! a manager approves or rejects it in one step, or the
//! requester (or a `SUPER_ADMIN`) cancels it while it is
//! still pending.
//!
//! Boundary: recording and deciding only. Approving a
//! request does NOT execute the underlying transfer,
//! deferral, refund, discount, payroll adjustment or
//! leave -- the owning module still performs (or
//! refuses) that action under its own rules -- no
//! notification is sent, and there is no multi-level
//! approval chain yet (flows that need two levels, such
//! as coordinator transfers, keep their own endpoints).
//!
//! Assumptions pending the owner's word: the seven
//! request types, the role grants below, the ban on
//! deciding one's own request (separation of duties,
//! also a database CHECK), and the required decision
//! note on rejection.
//!
//! RBAC: `approvals:request` (create, cancel) and
//! `approvals:read` (list, detail, summary) go to
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER`,
//! `CLASS_COORDINATOR` and `TEACHER`; `approvals:decide`
//! (approve/reject) goes to `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER` only. Non-deciders see only their
//! own requests, narrowed inside the query; deciders see
//! the whole center. Every handler additionally requires
//! a matrix role plus a center scope, so a custom role
//! holding the permission alone and a platform-level
//! account reach nothing. A request outside the caller's
//! scope answers `APPROVAL_REQUEST_NOT_FOUND`, never
//! leaking existence. Audit rows carry ids, the request
//! type and the status only -- never the title,
//! description, amount or decision note.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Request types the generic workflow accepts, in
/// display order.
const REQUEST_TYPES: [&str; 7] = [
    "class_transfer",
    "enrollment_deferral",
    "tuition_refund",
    "discount",
    "payroll_adjustment",
    "leave_request",
    "other",
];
/// Approval lifecycle states.
const STATUSES: [&str; 4] = ["pending", "approved", "rejected", "cancelled"];
/// Roles that may create requests and read them (own
/// rows only unless they are also deciders).
const REQUESTER_ROLES: [&str; 4] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
];
/// Roles that decide requests and read them center-wide.
const DECIDER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

/// Whether a decision or cancel is allowed: only a
/// pending request can still move; approved, rejected
/// and cancelled are final.
fn transition_allowed(status: &str) -> bool {
    status == "pending"
}

/// Whether the caller may see one request: deciders see
/// the whole center, everyone else only their own rows.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "decider scope and ownership are the two scope facts of the caller"
)]
fn can_view(is_decider: bool, is_own: bool) -> bool {
    is_decider || is_own
}

/// Whether the caller may cancel one pending request:
/// the requester themselves, or a `SUPER_ADMIN`
/// withdrawing any pending request of the center.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "super-admin scope and ownership are the two cancel facts of the caller"
)]
fn can_cancel(is_super_admin: bool, is_own: bool) -> bool {
    is_super_admin || is_own
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create one generic approval request.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateApprovalRequestRequest {
    /// One of `class_transfer`, `enrollment_deferral`,
    /// `tuition_refund`, `discount`,
    /// `payroll_adjustment`, `leave_request`, `other`.
    pub request_type: String,
    /// Optional generic id of the record the request is
    /// about (an enrollment, an order, a payroll line);
    /// stored as-is, never resolved against another
    /// module's table.
    pub subject_id: Option<String>,
    /// Short title of what is being asked, 1-200
    /// characters.
    pub title: String,
    /// Optional detail for the decider, at most 2000
    /// characters.
    pub description: Option<String>,
    /// Optional amount in minor units, non-negative
    /// integer money; what the unit means belongs to the
    /// request type's owning module.
    pub amount_minor: Option<i64>,
    /// Optional decision deadline, ISO-8601 with an
    /// explicit offset; a pending request past it counts
    /// as overdue in the summary.
    pub due_at: Option<String>,
}

/// Decide one pending approval request.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecideApprovalRequestRequest {
    /// `approve` or `reject`.
    pub decision: String,
    /// Decision note, at most 1000 characters; required
    /// when rejecting, optional when approving. Stored
    /// on the row, never written to the audit log.
    pub decision_note: Option<String>,
}

/// One generic approval request and its decision.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequest {
    pub id: String,
    pub request_type: String,
    pub subject_id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub amount_minor: Option<i64>,
    pub requested_by: String,
    pub requested_by_name: String,
    /// `pending`, `approved`, `rejected` or `cancelled`.
    pub status: String,
    pub decided_by: Option<String>,
    pub decided_by_name: Option<String>,
    pub decided_at: Option<String>,
    pub decision_note: Option<String>,
    pub due_at: Option<String>,
    /// Still pending past its `dueAt`.
    pub is_overdue: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListApprovalRequestsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub request_type: Option<String>,
    pub requester_id: Option<String>,
}

/// Count of requests in one lifecycle state.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalStatusCount {
    pub status: String,
    pub count: i64,
}

/// Count of requests of one type, with its pending part.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalTypeCount {
    pub request_type: String,
    pub count: i64,
    pub pending: i64,
}

/// Approval board counts in the caller's scope.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequestSummary {
    pub total: i64,
    /// Pending requests past their due time.
    pub overdue_pending: i64,
    /// Zero-filled counts for all four statuses, in
    /// lifecycle order.
    pub by_status: Vec<ApprovalStatusCount>,
    /// Zero-filled counts for all seven request types,
    /// in type order.
    pub by_type: Vec<ApprovalTypeCount>,
    pub generated_at: String,
}

// ---------------------------------------------------------------------
// Validation (pure, unit-tested without a database)
// ---------------------------------------------------------------------

fn validate_choice(
    message: &'static str,
    raw: Option<String>,
    allowed: &[&str],
    default: &str,
) -> Result<String, ApiError> {
    let Some(value) = raw else {
        return Ok(default.to_string());
    };
    let value = value.trim();
    if allowed.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

fn validate_required_text(
    message: &'static str,
    raw: &str,
    max_chars: usize,
) -> Result<String, ApiError> {
    let value = raw.trim();
    if value.is_empty() || value.chars().count() > max_chars {
        return Err(ApiError::validation(message));
    }
    Ok(value.to_string())
}

fn validate_optional_text(
    message: &'static str,
    raw: Option<String>,
    max_chars: usize,
) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.trim().to_string();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > max_chars {
        return Err(ApiError::validation(message));
    }
    Ok(Some(value))
}

/// ISO-8601 timestamp with an explicit offset
/// (`YYYY-MM-DDTHH:MM[:SS](Z|±HH:MM)`), shape-checked here
/// so a malformed value is a validation error, never a
/// database cast failure.
fn validate_timestamp(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    let invalid = || ApiError::validation(message);
    let bytes = value.as_bytes();
    // Shortest accepted form: 2026-12-19T08:00Z (17 chars).
    if bytes.len() < 17
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
    {
        return Err(invalid());
    }
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    if !digits(0..4) || !digits(5..7) || !digits(8..10) || !digits(11..13) || !digits(14..16) {
        return Err(invalid());
    }
    let month: u32 = value[5..7].parse().unwrap_or(0);
    let day: u32 = value[8..10].parse().unwrap_or(0);
    let hour: u32 = value[11..13].parse().unwrap_or(99);
    let minute: u32 = value[14..16].parse().unwrap_or(99);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return Err(invalid());
    }
    let rest = &value[16..];
    let offset_ok = |offset: &str| {
        offset == "Z"
            || (offset.len() == 6
                && (offset.starts_with('+') || offset.starts_with('-'))
                && offset.as_bytes()[3] == b':'
                && offset[1..3].bytes().all(|b| b.is_ascii_digit())
                && offset[4..6].bytes().all(|b| b.is_ascii_digit()))
    };
    let shape_ok = offset_ok(rest)
        || (rest.len() > 3
            && rest.starts_with(':')
            && rest[1..3].bytes().all(|b| b.is_ascii_digit())
            && offset_ok(&rest[3..]));
    if shape_ok {
        Ok(value.to_string())
    } else {
        Err(invalid())
    }
}

fn validate_uuid(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

fn validate_optional_uuid(
    message: &'static str,
    raw: Option<String>,
) -> Result<Option<String>, ApiError> {
    match raw {
        Some(value) if !value.trim().is_empty() => Ok(Some(validate_uuid(message, &value)?)),
        _ => Ok(None),
    }
}

struct ValidatedCreate {
    request_type: String,
    subject_id: Option<String>,
    title: String,
    description: Option<String>,
    amount_minor: Option<i64>,
    due_at: Option<String>,
}

fn validate_create(request: CreateApprovalRequestRequest) -> Result<ValidatedCreate, ApiError> {
    if request.amount_minor.is_some_and(|amount| amount < 0) {
        return Err(ApiError::validation(
            "amountMinor must be a non-negative integer.",
        ));
    }
    Ok(ValidatedCreate {
        request_type: validate_choice(
            "requestType must be one of class_transfer, enrollment_deferral, \
             tuition_refund, discount, payroll_adjustment, leave_request, other.",
            Some(request.request_type),
            &REQUEST_TYPES,
            "other",
        )?,
        subject_id: validate_optional_uuid("subjectId must be a subject id.", request.subject_id)?,
        title: validate_required_text("title must be 1-200 characters.", &request.title, 200)?,
        description: validate_optional_text(
            "description must be at most 2000 characters.",
            request.description,
            2000,
        )?,
        amount_minor: request.amount_minor,
        due_at: request
            .due_at
            .as_deref()
            .map(|value| {
                validate_timestamp(
                    "dueAt must be an ISO-8601 timestamp with an explicit offset.",
                    value,
                )
            })
            .transpose()?,
    })
}

/// Maps a decision body to the target status and its
/// note; rejecting without a note is a validation error
/// so the requester always learns why.
fn validate_decide(
    request: DecideApprovalRequestRequest,
) -> Result<(&'static str, Option<String>), ApiError> {
    let decision = validate_choice(
        "decision must be one of approve, reject.",
        Some(request.decision),
        &["approve", "reject"],
        "approve",
    )?;
    let note = validate_optional_text(
        "decisionNote must be at most 1000 characters.",
        request.decision_note,
        1000,
    )?;
    if decision == "reject" && note.is_none() {
        return Err(ApiError::validation(
            "decisionNote is required when rejecting.",
        ));
    }
    Ok((
        if decision == "approve" {
            "approved"
        } else {
            "rejected"
        },
        note,
    ))
}

/// Builds the summary from raw aggregates, zero-filling
/// every status and request type so the board renders
/// the same shape whether or not a bucket has rows yet.
fn summarize(
    total: i64,
    overdue_pending: i64,
    by_status: &[(String, i64)],
    by_type: &[(String, i64, i64)],
    generated_at: String,
) -> ApprovalRequestSummary {
    ApprovalRequestSummary {
        total,
        overdue_pending,
        by_status: STATUSES
            .iter()
            .map(|status| ApprovalStatusCount {
                status: (*status).to_string(),
                count: by_status
                    .iter()
                    .find(|(name, _)| name == status)
                    .map_or(0, |(_, count)| *count),
            })
            .collect(),
        by_type: REQUEST_TYPES
            .iter()
            .map(|request_type| {
                let (count, pending) = by_type
                    .iter()
                    .find(|(name, _, _)| name == request_type)
                    .map_or((0, 0), |(_, count, pending)| (*count, *pending));
                ApprovalTypeCount {
                    request_type: (*request_type).to_string(),
                    count,
                    pending,
                }
            })
            .collect(),
        generated_at,
    }
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn request_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "APPROVAL_REQUEST_NOT_FOUND",
        "Approval request not found.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "APPROVAL_REQUEST_INVALID_TRANSITION",
        "Only a pending approval request can be decided or cancelled.",
    )
}

fn self_decision() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "APPROVAL_SELF_DECISION",
        "The requester cannot decide their own approval request.",
    )
}

struct Caller {
    authorized: Authorized,
    center_id: String,
    is_decider: bool,
    is_super_admin: bool,
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<Caller, ApiError> {
    let authorized = rbac::require_permission(state, headers, permission).await?;
    let center_id = authorized
        .center_id()
        .map(str::to_string)
        .ok_or_else(permission_denied)?;
    let roles = sqlx::query_scalar::<_, String>(
        "SELECT r.code FROM user_roles ur \
         JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1::uuid",
    )
    .bind(authorized.user_id())
    .fetch_all(&state.pool)
    .await?;
    if !roles
        .iter()
        .any(|role| allowed_roles.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    let has = |role: &str| roles.iter().any(|held| held == role);
    Ok(Caller {
        authorized,
        center_id,
        is_decider: DECIDER_ROLES.iter().any(|role| has(role)),
        is_super_admin: has("SUPER_ADMIN"),
    })
}

/// Audit row inside the caller's transaction, so a
/// request change and its audit entry commit or roll
/// back together. Metadata carries ids, the request
/// type and the status only -- never the title,
/// description, amount or decision note.
struct AuditEntry<'a> {
    action: &'a str,
    request_type: &'a str,
    status: &'a str,
    requested_by: &'a str,
    subject_id: Option<&'a str>,
}

async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    request_id: &str,
    entry: AuditEntry<'_>,
) -> Result<(), ApiError> {
    let metadata = serde_json::json!({
        "requestType": entry.request_type,
        "status": entry.status,
        "requestedById": entry.requested_by,
        "subjectId": entry.subject_id,
    })
    .to_string();
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, 'approval_request', $4, $5::jsonb)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(entry.action)
    .bind(request_id)
    .bind(metadata)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

const REQUEST_SELECT: &str = "SELECT ar.id::text AS id, \
    ar.request_type, ar.subject_id::text AS subject_id, \
    ar.title, ar.description, ar.amount_minor, \
    ar.requested_by::text AS requested_by, \
    requester.full_name AS requested_by_name, ar.status, \
    ar.decided_by::text AS decided_by, \
    decider.full_name AS decided_by_name, \
    ar.decided_at::text AS decided_at, ar.decision_note, \
    ar.due_at::text AS due_at, \
    (ar.status = 'pending' AND ar.due_at IS NOT NULL \
        AND ar.due_at < now()) AS is_overdue, \
    ar.created_at::text AS created_at, \
    ar.updated_at::text AS updated_at \
    FROM approval_requests ar \
    JOIN users requester ON requester.id = ar.requested_by \
    LEFT JOIN users decider ON decider.id = ar.decided_by";

/// Maps one database row; manual because sqlx is built
/// without the derive feature and the column count
/// exceeds tuple `FromRow`.
fn request_from_row(row: &sqlx::postgres::PgRow) -> Result<ApprovalRequest, ApiError> {
    use sqlx::Row;
    Ok(ApprovalRequest {
        id: row.try_get("id")?,
        request_type: row.try_get("request_type")?,
        subject_id: row.try_get("subject_id")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        amount_minor: row.try_get("amount_minor")?,
        requested_by: row.try_get("requested_by")?,
        requested_by_name: row.try_get("requested_by_name")?,
        status: row.try_get("status")?,
        decided_by: row.try_get("decided_by")?,
        decided_by_name: row.try_get("decided_by_name")?,
        decided_at: row.try_get("decided_at")?,
        decision_note: row.try_get("decision_note")?,
        due_at: row.try_get("due_at")?,
        is_overdue: row.try_get("is_overdue")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// One request of the caller's center; the caller still
/// applies the own-rows scope before returning it, so an
/// out-of-scope row answers the same not-found as a
/// missing or other-center one.
async fn fetch_request(
    pool: &sqlx::PgPool,
    center_id: &str,
    request_id: &str,
) -> Result<ApprovalRequest, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{REQUEST_SELECT} WHERE ar.id = $1::uuid \
           AND ar.center_id = $2::uuid AND ar.deleted_at IS NULL"
    )))
    .bind(request_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => request_from_row(&row),
        None => Err(request_not_found()),
    }
}

fn require_visible(caller: &Caller, request: &ApprovalRequest) -> Result<(), ApiError> {
    if can_view(
        caller.is_decider,
        request.requested_by == caller.authorized.user_id(),
    ) {
        Ok(())
    } else {
        Err(request_not_found())
    }
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/approvals/requests` — creates one
/// pending generic approval request.
#[utoipa::path(
    post,
    path = "/api/v1/approvals/requests",
    tag = "approvals",
    description = "Create one generic approval request (phase 1, feature 52): requestType one of class_transfer/enrollment_deferral/tuition_refund/discount/payroll_adjustment/leave_request/other, optional subjectId (generic id of the record the request is about, stored as-is and never resolved against another module), title 1-200 characters, optional description up to 2000 characters, optional amountMinor (non-negative integer minor units), optional dueAt ISO-8601 with offset (a pending request past it counts as overdue). The request starts pending; recording it executes nothing. Requires permission approvals:request (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER).",
    request_body = CreateApprovalRequestRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created pending approval request", body = Envelope<ApprovalRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_approval_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateApprovalRequestRequest>,
) -> Result<(StatusCode, Json<Envelope<ApprovalRequest>>), ApiError> {
    let caller = authorize(&state, &headers, "approvals:request", &REQUESTER_ROLES).await?;
    let create = validate_create(request)?;

    let mut tx = state.pool.begin().await?;
    let request_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO approval_requests \
             (center_id, request_type, subject_id, title, \
              description, amount_minor, requested_by, due_at, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3::uuid, $4, $5, $6, $7::uuid, \
              $8::timestamptz, $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&create.request_type)
    .bind(create.subject_id.as_deref())
    .bind(&create.title)
    .bind(create.description.as_deref())
    .bind(create.amount_minor)
    .bind(caller.authorized.user_id())
    .bind(create.due_at.as_deref())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &request_id,
        AuditEntry {
            action: "approvals.request_created",
            request_type: &create.request_type,
            status: "pending",
            requested_by: caller.authorized.user_id(),
            subject_id: create.subject_id.as_deref(),
        },
    )
    .await?;
    tx.commit().await?;

    let created = fetch_request(&state.pool, &caller.center_id, &request_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/approvals/requests` — approval requests
/// in the caller's scope, overdue pending first.
#[utoipa::path(
    get,
    path = "/api/v1/approvals/requests",
    tag = "approvals",
    description = "List generic approval requests (phase 1, feature 52), overdue pending first, then soonest due, then newest, paginated (page/perPage, default 20, max 100), optionally filtered by status (pending/approved/rejected/cancelled), requestType and requesterId. Scope is narrowed in the query: deciders (SUPER_ADMIN/ACADEMIC_MANAGER) see the whole center, other requesters (CLASS_COORDINATOR/TEACHER) only their own requests. Requires permission approvals:read.",
    params(ListApprovalRequestsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of approval requests with meta", body = Envelope<Vec<ApprovalRequest>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_approval_requests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListApprovalRequestsQuery>,
) -> Result<Json<Envelope<Vec<ApprovalRequest>>>, ApiError> {
    let caller = authorize(&state, &headers, "approvals:read", &REQUESTER_ROLES).await?;
    let status = query
        .status
        .map(|value| {
            validate_choice(
                "status must be one of pending, approved, rejected, cancelled.",
                Some(value),
                &STATUSES,
                "pending",
            )
        })
        .transpose()?;
    let request_type = query
        .request_type
        .map(|value| {
            validate_choice(
                "requestType must be one of class_transfer, enrollment_deferral, \
                 tuition_refund, discount, payroll_adjustment, leave_request, other.",
                Some(value),
                &REQUEST_TYPES,
                "other",
            )
        })
        .transpose()?;
    let requester_id = query
        .requester_id
        .as_deref()
        .map(|value| validate_uuid("requesterId must be a user id.", value))
        .transpose()?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    // Scope inside the query: deciders center-wide,
    // everyone else their own rows only.
    let filters = "ar.center_id = $1::uuid AND ar.deleted_at IS NULL \
        AND ($2::text IS NULL OR ar.status = $2) \
        AND ($3::text IS NULL OR ar.request_type = $3) \
        AND ($4::uuid IS NULL OR ar.requested_by = $4::uuid) \
        AND ($5 OR ar.requested_by = $6::uuid)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM approval_requests ar WHERE {filters}"
    )))
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(request_type.as_deref())
    .bind(requester_id.as_deref())
    .bind(caller.is_decider)
    .bind(caller.authorized.user_id())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{REQUEST_SELECT} WHERE {filters} \
         ORDER BY (ar.status = 'pending' AND ar.due_at IS NOT NULL \
             AND ar.due_at < now()) DESC, \
           ar.due_at ASC NULLS LAST, ar.created_at DESC \
         LIMIT $7 OFFSET $8"
    )))
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(request_type.as_deref())
    .bind(requester_id.as_deref())
    .bind(caller.is_decider)
    .bind(caller.authorized.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.iter()
            .map(request_from_row)
            .collect::<Result<Vec<_>, _>>()?,
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/approvals/requests/summary` — approval
/// board counts in the caller's scope.
#[utoipa::path(
    get,
    path = "/api/v1/approvals/requests/summary",
    tag = "approvals",
    description = "Generic approval board counts (phase 1, feature 52): total, overduePending (pending past dueAt), zero-filled counts by status (pending/approved/rejected/cancelled) and by request type (all seven types, each with its pending part). Same scope as the list: deciders count the whole center, other requesters only their own requests. Requires permission approvals:read.",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The approval board summary", body = Envelope<ApprovalRequestSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn approval_request_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<ApprovalRequestSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "approvals:read", &REQUESTER_ROLES).await?;

    let scope = "center_id = $1::uuid AND deleted_at IS NULL \
        AND ($2 OR requested_by = $3::uuid)";
    let (total, overdue_pending) = sqlx::query_as::<_, (i64, i64)>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*), \
           count(*) FILTER (WHERE status = 'pending' \
             AND due_at IS NOT NULL AND due_at < now()) \
         FROM approval_requests WHERE {scope}"
    )))
    .bind(&caller.center_id)
    .bind(caller.is_decider)
    .bind(caller.authorized.user_id())
    .fetch_one(&state.pool)
    .await?;
    let by_status = sqlx::query_as::<_, (String, i64)>(sqlx::AssertSqlSafe(format!(
        "SELECT status, count(*) FROM approval_requests \
         WHERE {scope} GROUP BY status"
    )))
    .bind(&caller.center_id)
    .bind(caller.is_decider)
    .bind(caller.authorized.user_id())
    .fetch_all(&state.pool)
    .await?;
    let by_type = sqlx::query_as::<_, (String, i64, i64)>(sqlx::AssertSqlSafe(format!(
        "SELECT request_type, count(*), \
           count(*) FILTER (WHERE status = 'pending') \
         FROM approval_requests WHERE {scope} GROUP BY request_type"
    )))
    .bind(&caller.center_id)
    .bind(caller.is_decider)
    .bind(caller.authorized.user_id())
    .fetch_all(&state.pool)
    .await?;
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(summarize(
        total,
        overdue_pending,
        &by_status,
        &by_type,
        generated_at,
    )))
}

/// `GET /api/v1/approvals/requests/{id}` — one approval
/// request in the caller's scope.
#[utoipa::path(
    get,
    path = "/api/v1/approvals/requests/{id}",
    tag = "approvals",
    description = "One generic approval request (phase 1, feature 52) with its decision fields and computed isOverdue. Deciders (SUPER_ADMIN/ACADEMIC_MANAGER) may read any request of the center, other requesters only their own; a missing, other-center or out-of-scope request answers APPROVAL_REQUEST_NOT_FOUND. Requires permission approvals:read.",
    params(("id" = String, Path, description = "Approval request id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The approval request", body = Envelope<ApprovalRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_approval_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Json<Envelope<ApprovalRequest>>, ApiError> {
    let caller = authorize(&state, &headers, "approvals:read", &REQUESTER_ROLES).await?;
    let request_id = validate_uuid("id must be an approval request id.", &request_id)
        .map_err(|_| request_not_found())?;
    let request = fetch_request(&state.pool, &caller.center_id, &request_id).await?;
    require_visible(&caller, &request)?;
    Ok(Envelope::ok(request))
}

/// Locks one request row of the caller's center inside
/// the transaction, returning its status, type,
/// requester and subject for the transition rules.
async fn lock_request(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    request_id: &str,
) -> Result<(String, String, String, Option<String>), ApiError> {
    let current = sqlx::query_as::<_, (String, String, String, Option<String>)>(
        "SELECT status, request_type, requested_by::text, \
             subject_id::text \
         FROM approval_requests \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(request_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    current.ok_or_else(request_not_found)
}

/// `POST /api/v1/approvals/requests/{id}/decide` —
/// approves or rejects one pending request.
#[utoipa::path(
    post,
    path = "/api/v1/approvals/requests/{id}/decide",
    tag = "approvals",
    description = "Approve or reject one pending generic approval request (phase 1, feature 52): decision approve/reject, decisionNote up to 1000 characters and required when rejecting. Separation of duties: the requester deciding their own request answers 403 APPROVAL_SELF_DECISION; a request that is no longer pending answers 422 APPROVAL_REQUEST_INVALID_TRANSITION; a missing or other-center request answers APPROVAL_REQUEST_NOT_FOUND. Approving records the decision only -- it does not execute the underlying transfer/refund/payroll/discount/leave and sends no notification. Requires permission approvals:decide (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Approval request id")),
    request_body = DecideApprovalRequestRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The approval request after the decision", body = Envelope<ApprovalRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn decide_approval_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
    Json(request): Json<DecideApprovalRequestRequest>,
) -> Result<Json<Envelope<ApprovalRequest>>, ApiError> {
    let caller = authorize(&state, &headers, "approvals:decide", &DECIDER_ROLES).await?;
    let request_id = validate_uuid("id must be an approval request id.", &request_id)
        .map_err(|_| request_not_found())?;
    let (target_status, note) = validate_decide(request)?;

    let mut tx = state.pool.begin().await?;
    let (status, request_type, requested_by, subject_id) =
        lock_request(&mut tx, &caller.center_id, &request_id).await?;
    if requested_by == caller.authorized.user_id() {
        return Err(self_decision());
    }
    if !transition_allowed(&status) {
        return Err(invalid_transition());
    }
    sqlx::query(
        "UPDATE approval_requests \
         SET status = $3, decided_by = $4::uuid, \
             decided_at = now(), decision_note = $5, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&request_id)
    .bind(&caller.center_id)
    .bind(target_status)
    .bind(caller.authorized.user_id())
    .bind(note.as_deref())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &request_id,
        AuditEntry {
            action: if target_status == "approved" {
                "approvals.request_approved"
            } else {
                "approvals.request_rejected"
            },
            request_type: &request_type,
            status: target_status,
            requested_by: &requested_by,
            subject_id: subject_id.as_deref(),
        },
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_request(&state.pool, &caller.center_id, &request_id).await?;
    Ok(Envelope::ok(updated))
}

/// `POST /api/v1/approvals/requests/{id}/cancel` —
/// cancels one pending request.
#[utoipa::path(
    post,
    path = "/api/v1/approvals/requests/{id}/cancel",
    tag = "approvals",
    description = "Cancel one pending generic approval request (phase 1, feature 52): the requester may cancel their own pending request, a SUPER_ADMIN may cancel any pending request of the center; a decider who is neither answers PERMISSION_DENIED and a request outside the caller's scope APPROVAL_REQUEST_NOT_FOUND. A request that is no longer pending answers 422 APPROVAL_REQUEST_INVALID_TRANSITION. Requires permission approvals:request (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER).",
    params(("id" = String, Path, description = "Approval request id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The approval request after the cancel", body = Envelope<ApprovalRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_approval_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Json<Envelope<ApprovalRequest>>, ApiError> {
    let caller = authorize(&state, &headers, "approvals:request", &REQUESTER_ROLES).await?;
    let request_id = validate_uuid("id must be an approval request id.", &request_id)
        .map_err(|_| request_not_found())?;

    let mut tx = state.pool.begin().await?;
    let (status, request_type, requested_by, subject_id) =
        lock_request(&mut tx, &caller.center_id, &request_id).await?;
    let is_own = requested_by == caller.authorized.user_id();
    if !can_view(caller.is_decider, is_own) {
        return Err(request_not_found());
    }
    if !can_cancel(caller.is_super_admin, is_own) {
        return Err(permission_denied());
    }
    if !transition_allowed(&status) {
        return Err(invalid_transition());
    }
    sqlx::query(
        "UPDATE approval_requests \
         SET status = 'cancelled', updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&request_id)
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &request_id,
        AuditEntry {
            action: "approvals.request_cancelled",
            request_type: &request_type,
            status: "cancelled",
            requested_by: &requested_by,
            subject_id: subject_id.as_deref(),
        },
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_request(&state.pool, &caller.center_id, &request_id).await?;
    Ok(Envelope::ok(updated))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_request() -> CreateApprovalRequestRequest {
        CreateApprovalRequestRequest {
            request_type: "tuition_refund".to_string(),
            subject_id: None,
            title: "Hoàn học phí khoá K12".to_string(),
            description: None,
            amount_minor: Some(1_500_000),
            due_at: None,
        }
    }

    #[test]
    fn create_validation_trims_and_accepts_subject_and_due() {
        let mut request = create_request();
        request.subject_id = Some("11111111-1111-4111-8111-111111111111".to_string());
        request.title = "  Hoàn học phí  ".to_string();
        request.description = Some("  Học viên rút khoá  ".to_string());
        request.due_at = Some("2026-12-25T17:00:00+07:00".to_string());
        let validated = validate_create(request).expect("valid create");
        assert_eq!(validated.request_type, "tuition_refund");
        assert_eq!(validated.title, "Hoàn học phí");
        assert_eq!(validated.description.as_deref(), Some("Học viên rút khoá"));
        assert_eq!(validated.amount_minor, Some(1_500_000));
        assert!(validated.subject_id.is_some());
        assert!(validated.due_at.is_some());
    }

    #[test]
    fn create_validation_accepts_every_request_type() {
        for request_type in REQUEST_TYPES {
            let mut request = create_request();
            request.request_type = request_type.to_string();
            assert!(validate_create(request).is_ok(), "{request_type}");
        }
        // Amount and due time stay optional, zero is a
        // legitimate amount.
        let mut request = create_request();
        request.amount_minor = Some(0);
        assert!(validate_create(request).is_ok());
    }

    #[test]
    fn create_validation_rejects_bad_input() {
        let mut bad_type = create_request();
        bad_type.request_type = "salary".to_string();
        assert!(validate_create(bad_type).is_err());

        let mut bad_subject = create_request();
        bad_subject.subject_id = Some("not-a-uuid".to_string());
        assert!(validate_create(bad_subject).is_err());

        let mut blank_title = create_request();
        blank_title.title = "   ".to_string();
        assert!(validate_create(blank_title).is_err());

        let mut long_title = create_request();
        long_title.title = "a".repeat(201);
        assert!(validate_create(long_title).is_err());

        let mut long_description = create_request();
        long_description.description = Some("a".repeat(2001));
        assert!(validate_create(long_description).is_err());

        let mut negative_amount = create_request();
        negative_amount.amount_minor = Some(-1);
        assert!(validate_create(negative_amount).is_err());

        let mut no_offset = create_request();
        no_offset.due_at = Some("2026-12-25T17:00:00".to_string());
        assert!(validate_create(no_offset).is_err());
    }

    #[test]
    fn decide_validation_maps_decision_and_requires_reject_note() {
        let (status, note) = validate_decide(DecideApprovalRequestRequest {
            decision: "approve".to_string(),
            decision_note: None,
        })
        .expect("approve without note");
        assert_eq!(status, "approved");
        assert_eq!(note, None);

        let (status, note) = validate_decide(DecideApprovalRequestRequest {
            decision: "reject".to_string(),
            decision_note: Some("  Thiếu chứng từ  ".to_string()),
        })
        .expect("reject with note");
        assert_eq!(status, "rejected");
        assert_eq!(note.as_deref(), Some("Thiếu chứng từ"));

        // Rejecting silently is refused.
        assert!(validate_decide(DecideApprovalRequestRequest {
            decision: "reject".to_string(),
            decision_note: Some("   ".to_string()),
        })
        .is_err());
        assert!(validate_decide(DecideApprovalRequestRequest {
            decision: "maybe".to_string(),
            decision_note: None,
        })
        .is_err());
        assert!(validate_decide(DecideApprovalRequestRequest {
            decision: "approve".to_string(),
            decision_note: Some("a".repeat(1001)),
        })
        .is_err());
    }

    #[test]
    fn only_a_pending_request_can_move() {
        assert!(transition_allowed("pending"));
        assert!(!transition_allowed("approved"));
        assert!(!transition_allowed("rejected"));
        assert!(!transition_allowed("cancelled"));
    }

    #[test]
    fn scope_and_cancel_rules_follow_decider_and_owner() {
        // Deciders see the center, others only their own.
        assert!(can_view(true, false));
        assert!(can_view(false, true));
        assert!(!can_view(false, false));
        // Cancel: the requester, or a SUPER_ADMIN for any
        // pending request; a plain decider cannot cancel
        // somebody else's request.
        assert!(can_cancel(false, true));
        assert!(can_cancel(true, false));
        assert!(!can_cancel(false, false));
    }

    #[test]
    fn summary_zero_fills_statuses_and_types() {
        let summary = summarize(
            5,
            2,
            &[("pending".to_string(), 3), ("approved".to_string(), 2)],
            &[
                ("tuition_refund".to_string(), 3, 2),
                ("leave_request".to_string(), 2, 1),
            ],
            "2026-12-19T00:00:00Z".to_string(),
        );
        assert_eq!(summary.total, 5);
        assert_eq!(summary.overdue_pending, 2);
        assert_eq!(summary.by_status.len(), 4);
        assert_eq!(summary.by_status[0].status, "pending");
        assert_eq!(summary.by_status[0].count, 3);
        assert_eq!(summary.by_status[2].status, "rejected");
        assert_eq!(summary.by_status[2].count, 0);
        assert_eq!(summary.by_type.len(), 7);
        assert_eq!(summary.by_type[2].request_type, "tuition_refund");
        assert_eq!(summary.by_type[2].pending, 2);
        // A type with no rows at all is zero-filled.
        assert_eq!(summary.by_type[6].request_type, "other");
        assert_eq!(summary.by_type[6].count, 0);
        assert_eq!(summary.by_type[6].pending, 0);
    }
}
