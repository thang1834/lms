//! Paid practice-exam packs (phase 8 supplement, feature
//! 99, issue #171): the center sells packs of practice
//! attempts — a credit count, or unlimited attempts inside
//! a validity period — scoped to one subject or to every
//! subject, through the existing `VietQR` checkout and
//! Casso webhook flow of the course store (`handler`).
//!
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER` configure the catalog
//! (`practice-packs:manage`); a student buys for themself, a
//! parent for a linked child and front-desk staff name the
//! student (`payments:create`, exactly like course
//! checkout). A pack order snapshots price and terms, the
//! webhook activates one entitlement per paid order exactly
//! once, and buying again while an entitlement is live is a
//! top-up grant of its own. A zero-price pack settles
//! immediately without a transfer.
//!
//! Practice scope: a published pack covering a subject
//! turns that subject's `quick` (practice) quizzes into
//! pack-gated attempts; `midterm`/`final_module` class
//! exams are never charged, and with no published pack
//! covering the subject quick quizzes stay free as before.
//! Starting a gated attempt charges one credit with a
//! conditional atomic update in the same transaction that
//! creates the attempt and its usage-ledger row, so the
//! last credit cannot be spent twice. An expired or
//! exhausted pack blocks new attempts only — attempts,
//! papers and results already produced stay readable and
//! an in-progress attempt stays submittable; nothing
//! already done is locked. Consumption spends the
//! subject-specific, earliest-expiring entitlement first.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use super::handler::{
    decide_webhook, fresh_prefixed_order_code, payment_not_configured, read_scope_with,
    require_payments, resolve_student_id, transfer_content, vietqr_payload, OrderFacts,
    PaymentWebhookResult, ProviderTransaction, WebhookDecision, CREATE_ROLES,
    MAX_IDEMPOTENCY_KEY_CHARS, ORDER_STATUSES, READ_ROLES,
};
use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::discounts::handler::{normalize_code, verify_student};
use crate::modules::teacher::handler::{audit_tx, has_role};

/// Roles that configure the pack catalog
/// (`practice-packs:manage`).
const MANAGE_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Roles that read the published catalog and scoped
/// entitlements (`practice-packs:read`).
const CATALOG_READ_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "STUDENT",
    "PARENT",
];
const PACK_STATUSES: [&str; 3] = ["draft", "published", "archived"];
const MAX_PACK_NAME_CHARS: usize = 200;
const MAX_PACK_DESCRIPTION_CHARS: usize = 2000;
const MAX_PRICE_VND: i64 = 1_000_000_000_000;
const MAX_ATTEMPT_CREDITS: i64 = 100_000;
const MAX_VALIDITY_DAYS: i64 = 3650;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One practice pack in the center catalog. `subjectId`
/// null covers every subject; `attemptCredits` null means
/// unlimited attempts inside `validityDays` (a time-based
/// pack), a number means that many attempts, still bounded
/// by the validity period.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PracticePack {
    pub id: String,
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    pub subject_id: Option<String>,
    pub subject_name: Option<String>,
    pub price_vnd: i64,
    pub attempt_credits: Option<i64>,
    pub validity_days: i64,
    /// `draft`, `published` or `archived`. Only a published
    /// pack can be bought and gates practice attempts.
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Create or fully update a pack. `code` is required on
/// create and immutable afterwards (omit it or repeat it
/// on update); amounts are integer VND.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PracticePackRequest {
    pub code: Option<String>,
    pub name: String,
    pub description: Option<String>,
    /// Subject scope; null covers every subject.
    pub subject_id: Option<String>,
    pub price_vnd: i64,
    /// Null means unlimited attempts inside the validity
    /// period.
    pub attempt_credits: Option<i64>,
    pub validity_days: i64,
    /// `draft` (default), `published` or `archived`.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListPracticePacksQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Managers may filter by any status; everyone else
    /// only ever sees published packs.
    pub status: Option<String>,
    pub subject_id: Option<String>,
}

/// Buy a pack. A student omits `studentId` (or names
/// themself), a parent names a linked child, front-desk
/// staff name the student; the server prices the order
/// from the catalog.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutPracticePackRequest {
    pub student_id: Option<String>,
}

/// One pack order with its server-computed snapshot of the
/// pack terms at checkout. While `pending`,
/// `vietqrPayload` is the dynamic `Napas247` payload whose
/// transfer content carries the `PCK` order code.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PracticePackOrder {
    pub id: String,
    /// Unique order code, also inside `transferContent`.
    pub order_code: String,
    pub pack_id: String,
    pub pack_code: String,
    pub pack_name: String,
    pub subject_id: Option<String>,
    pub subject_name: Option<String>,
    pub student_id: String,
    pub student_name: String,
    /// `pending`, `paid`, `expired` or `cancelled`.
    pub status: String,
    pub amount_vnd: i64,
    pub attempt_credits: Option<i64>,
    pub validity_days: i64,
    pub transfer_content: String,
    pub bank_bin: Option<String>,
    pub bank_account_number: Option<String>,
    pub bank_account_name: Option<String>,
    /// Dynamic `VietQR` payload while pending; null once
    /// paid, expired or settled as a zero-price pack.
    pub vietqr_payload: Option<String>,
    pub expires_at: String,
    pub paid_at: Option<String>,
    pub created_at: String,
}

/// One granted entitlement from a paid order. `status` is
/// the effective state: `active`, `expired` (validity
/// passed), `exhausted` (no credits left) or `revoked`.
/// Expiry and exhaustion block new attempts only; results
/// already produced stay readable.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct StudentPracticePack {
    pub id: String,
    pub pack_id: String,
    pub pack_code: String,
    pub pack_name: String,
    pub order_id: String,
    pub student_id: String,
    pub student_name: String,
    pub subject_id: Option<String>,
    pub subject_name: Option<String>,
    /// Null means unlimited attempts inside the validity
    /// period.
    pub total_credits: Option<i64>,
    pub remaining_credits: Option<i64>,
    pub status: String,
    pub starts_at: String,
    pub expires_at: String,
    pub created_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListPracticePackOrdersQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `pending`, `paid`, `expired` or `cancelled`.
    pub status: Option<String>,
    /// Staff only: narrow to one student of the center.
    pub student_id: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListStudentPracticePacksQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Staff only: narrow to one student of the center.
    pub student_id: Option<String>,
}

// ---------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------

struct ValidatedPack {
    code: Option<String>,
    name: String,
    description: Option<String>,
    subject_id: Option<String>,
    price_vnd: i64,
    attempt_credits: Option<i64>,
    validity_days: i64,
    status: String,
}

fn validate_pack(request: &PracticePackRequest) -> Result<ValidatedPack, ApiError> {
    let code = match request
        .code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => Some(normalize_code(raw).ok_or_else(|| {
            ApiError::validation(
                "code must be 3-50 characters of A-Z, 0-9, '-' or '_', starting alphanumeric.",
            )
        })?),
        None => None,
    };
    let name = request.name.trim().to_string();
    if name.is_empty() || name.chars().count() > MAX_PACK_NAME_CHARS {
        return Err(ApiError::validation("name must be 1-200 characters."));
    }
    let description = request
        .description
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if description
        .as_ref()
        .is_some_and(|value| value.chars().count() > MAX_PACK_DESCRIPTION_CHARS)
    {
        return Err(ApiError::validation(
            "description must be at most 2000 characters.",
        ));
    }
    let subject_id = request
        .subject_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if !(0..=MAX_PRICE_VND).contains(&request.price_vnd) {
        return Err(ApiError::validation(
            "priceVnd must be between 0 and 1000000000000.",
        ));
    }
    if let Some(credits) = request.attempt_credits {
        if !(1..=MAX_ATTEMPT_CREDITS).contains(&credits) {
            return Err(ApiError::validation(
                "attemptCredits must be between 1 and 100000, or null for unlimited.",
            ));
        }
    }
    if !(1..=MAX_VALIDITY_DAYS).contains(&request.validity_days) {
        return Err(ApiError::validation(
            "validityDays must be between 1 and 3650.",
        ));
    }
    let status = request
        .status
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("draft")
        .to_string();
    if !PACK_STATUSES.contains(&status.as_str()) {
        return Err(ApiError::validation(
            "status must be draft, published or archived.",
        ));
    }
    Ok(ValidatedPack {
        code,
        name,
        description,
        subject_id,
        price_vnd: request.price_vnd,
        attempt_credits: request.attempt_credits,
        validity_days: request.validity_days,
        status,
    })
}

/// Effective entitlement state from its stored facts.
/// Expiry wins over exhaustion: a pack that is both reads
/// as expired, matching the error a blocked start reports.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "revoked and expired are independent stored facts"
)]
fn effective_status(revoked: bool, expired: bool, remaining_credits: Option<i64>) -> &'static str {
    if revoked {
        "revoked"
    } else if expired {
        "expired"
    } else if remaining_credits == Some(0) {
        "exhausted"
    } else {
        "active"
    }
}

/// Which refusal a gated start reports when no usable
/// entitlement covers the subject: credits spent inside a
/// still-valid grant reads differently from a grant whose
/// validity passed, and both differ from never buying.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "exhausted and expired grants are independent facts"
)]
fn pack_block_error(has_unexpired_exhausted: bool, has_expired: bool) -> ApiError {
    if has_unexpired_exhausted {
        ApiError::new(
            StatusCode::CONFLICT,
            "PRACTICE_PACK_CREDITS_EXHAUSTED",
            "Your practice pack has no attempts left; buy another pack to continue.",
        )
    } else if has_expired {
        ApiError::new(
            StatusCode::CONFLICT,
            "PRACTICE_PACK_EXPIRED",
            "Your practice pack has expired; buy another pack to continue.",
        )
    } else {
        ApiError::new(
            StatusCode::CONFLICT,
            "PRACTICE_PACK_REQUIRED",
            "This practice quiz needs a practice pack; buy one to start.",
        )
    }
}

fn pack_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "PRACTICE_PACK_NOT_FOUND",
        "Practice pack not found.",
    )
}

fn pack_order_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "PRACTICE_PACK_ORDER_NOT_FOUND",
        "Practice pack order not found.",
    )
}

fn subject_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SUBJECT_NOT_FOUND",
        "Subject not found.",
    )
}

const PACK_COLUMNS: &str = "p.id::text AS id, p.code, p.name, p.description, \
     p.subject_id::text AS subject_id, s.name AS subject_name, \
     p.price_vnd, p.attempt_credits::bigint AS attempt_credits, \
     p.validity_days::bigint AS validity_days, p.status, \
     p.created_at::text AS created_at, \
     p.updated_at::text AS updated_at";

fn pack_from_row(row: &sqlx::postgres::PgRow) -> Result<PracticePack, ApiError> {
    Ok(PracticePack {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        subject_id: row.try_get("subject_id")?,
        subject_name: row.try_get("subject_name")?,
        price_vnd: row.try_get("price_vnd")?,
        attempt_credits: row.try_get("attempt_credits")?,
        validity_days: row.try_get("validity_days")?,
        status: row.try_get("status")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "published_only is the single visibility switch"
)]
async fn load_pack(
    state: &AppState,
    center_id: &str,
    pack_id: &str,
    published_only: bool,
) -> Result<PracticePack, ApiError> {
    if uuid::Uuid::parse_str(pack_id).is_err() {
        return Err(pack_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {PACK_COLUMNS} FROM practice_packs p \
         LEFT JOIN subjects s ON s.id = p.subject_id \
         WHERE p.id = $1::uuid AND p.center_id = $2::uuid \
           AND p.deleted_at IS NULL \
           AND (NOT $3 OR p.status = 'published')"
    )))
    .bind(pack_id)
    .bind(center_id)
    .bind(published_only)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => pack_from_row(&row),
        None => Err(pack_not_found()),
    }
}

async fn ensure_subject(
    state: &AppState,
    center_id: &str,
    subject_id: Option<&str>,
) -> Result<(), ApiError> {
    let Some(subject_id) = subject_id else {
        return Ok(());
    };
    if uuid::Uuid::parse_str(subject_id).is_err() {
        return Err(subject_not_found());
    }
    let known: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM subjects \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL)",
    )
    .bind(subject_id)
    .bind(center_id)
    .fetch_one(&state.pool)
    .await?;
    if known {
        Ok(())
    } else {
        Err(subject_not_found())
    }
}

// ---------------------------------------------------------------------
// Endpoints: catalog configuration and reads
// ---------------------------------------------------------------------

/// `GET /api/v1/practice-packs` — catalog list; managers
/// see every status, everyone else only published packs.
#[utoipa::path(
    get,
    path = "/api/v1/practice-packs",
    tag = "billing",
    description = "List practice-exam packs of the caller's center, newest first, paginated page/perPage (default 20, max 100), optionally filtered by subjectId. SUPER_ADMIN/ACADEMIC_MANAGER (practice-packs:manage) see every status and may filter by status (draft/published/archived); CLASS_COORDINATOR/STUDENT/PARENT only ever see published packs. A pack with subjectId null covers every subject, attemptCredits null means unlimited attempts inside validityDays. Requires permission practice-packs:read.",
    params(ListPracticePacksQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of practice packs with meta", body = Envelope<Vec<PracticePack>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_practice_packs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPracticePacksQuery>,
) -> Result<Json<Envelope<Vec<PracticePack>>>, ApiError> {
    let (_caller, center_id, roles) =
        require_payments(&state, &headers, "practice-packs:read", &CATALOG_READ_ROLES).await?;
    let is_manager = has_role(&roles, &MANAGE_ROLES);
    if let Some(status) = query.status.as_deref() {
        if !PACK_STATUSES.contains(&status) {
            return Err(ApiError::validation(
                "status must be draft, published or archived.",
            ));
        }
    }
    let subject_filter = query
        .subject_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(subject_id) = subject_filter {
        if uuid::Uuid::parse_str(subject_id).is_err() {
            return Err(subject_not_found());
        }
    }
    // Non-managers only ever see the published catalog,
    // whatever status filter they pass.
    let status_filter = if is_manager {
        query.status.as_deref()
    } else {
        Some("published")
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "p.center_id = $1::uuid AND p.deleted_at IS NULL \
         AND ($2::text IS NULL OR p.status = $2) \
         AND ($3::uuid IS NULL OR p.subject_id = $3::uuid)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM practice_packs p WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(status_filter)
    .bind(subject_filter)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {PACK_COLUMNS} FROM practice_packs p \
         LEFT JOIN subjects s ON s.id = p.subject_id \
         WHERE {scope} \
         ORDER BY p.created_at DESC, p.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(status_filter)
    .bind(subject_filter)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut packs = Vec::with_capacity(rows.len());
    for row in &rows {
        packs.push(pack_from_row(row)?);
    }
    Ok(Envelope::paged(packs, page_meta(page, per_page, total)))
}

/// `POST /api/v1/practice-packs` — configure a pack.
#[utoipa::path(
    post,
    path = "/api/v1/practice-packs",
    tag = "billing",
    description = "Create a practice-exam pack (feature 99): code unique among live packs of the center (409 PRACTICE_PACK_CODE_EXISTS), optional subjectId scope (null covers every subject, unknown subject SUBJECT_NOT_FOUND), integer-VND priceVnd (0 settles immediately at checkout), attemptCredits null for unlimited attempts inside validityDays or 1-100000 credits still bounded by validityDays 1-3650, status draft (default)/published/archived. Only a published pack can be bought and gates that subject's quick quizzes. Requires permission practice-packs:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = PracticePackRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created practice pack", body = Envelope<PracticePack>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_practice_pack(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PracticePackRequest>,
) -> Result<(StatusCode, Json<Envelope<PracticePack>>), ApiError> {
    let (caller, center_id, _roles) =
        require_payments(&state, &headers, "practice-packs:manage", &MANAGE_ROLES).await?;
    let validated = validate_pack(&body)?;
    let Some(code) = validated.code.clone() else {
        return Err(ApiError::validation("code is required."));
    };
    ensure_subject(&state, &center_id, validated.subject_id.as_deref()).await?;

    let mut tx = state.pool.begin().await?;
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM practice_packs \
         WHERE center_id = $1::uuid AND code = $2 \
           AND deleted_at IS NULL)",
    )
    .bind(&center_id)
    .bind(&code)
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "PRACTICE_PACK_CODE_EXISTS",
            "A live practice pack already uses this code.",
        ));
    }
    let pack_id: String = sqlx::query_scalar(
        "INSERT INTO practice_packs \
             (center_id, code, name, description, subject_id, \
              price_vnd, attempt_credits, validity_days, status, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5::uuid, $6, $7::int, $8::int, $9, \
                 $10::uuid, $10::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&code)
    .bind(&validated.name)
    .bind(validated.description.as_deref())
    .bind(validated.subject_id.as_deref())
    .bind(validated.price_vnd)
    .bind(validated.attempt_credits)
    .bind(validated.validity_days)
    .bind(&validated.status)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "practice_pack.created",
        "practice_pack",
        &pack_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_pack(&state, &center_id, &pack_id, false).await?),
    ))
}

/// `GET /api/v1/practice-packs/{id}` — one pack; non-managers
/// only see published packs.
#[utoipa::path(
    get,
    path = "/api/v1/practice-packs/{id}",
    tag = "billing",
    description = "Read one practice pack of the caller's center. Managers see every status; CLASS_COORDINATOR/STUDENT/PARENT only published packs, anything else answers PRACTICE_PACK_NOT_FOUND like a missing pack. Requires permission practice-packs:read.",
    params(("id" = String, Path, description = "Practice pack id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Practice pack", body = Envelope<PracticePack>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_practice_pack(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(pack_id): Path<String>,
) -> Result<Json<Envelope<PracticePack>>, ApiError> {
    let (_caller, center_id, roles) =
        require_payments(&state, &headers, "practice-packs:read", &CATALOG_READ_ROLES).await?;
    let published_only = !has_role(&roles, &MANAGE_ROLES);
    Ok(Envelope::ok(
        load_pack(&state, &center_id, &pack_id, published_only).await?,
    ))
}

/// `PUT /api/v1/practice-packs/{id}` — full update; the code
/// is immutable and live grants keep their snapshot.
#[utoipa::path(
    put,
    path = "/api/v1/practice-packs/{id}",
    tag = "billing",
    description = "Fully update a practice pack: name, description, subject scope, price, credits, validity and status. The code is immutable (omit it or repeat it; a different code is a validation error). Editing or archiving a pack never changes orders already placed or entitlements already granted, which keep their checkout snapshot. Requires permission practice-packs:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Practice pack id")),
    request_body = PracticePackRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated practice pack", body = Envelope<PracticePack>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_practice_pack(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(pack_id): Path<String>,
    Json(body): Json<PracticePackRequest>,
) -> Result<Json<Envelope<PracticePack>>, ApiError> {
    let (caller, center_id, _roles) =
        require_payments(&state, &headers, "practice-packs:manage", &MANAGE_ROLES).await?;
    let existing = load_pack(&state, &center_id, &pack_id, false).await?;
    let validated = validate_pack(&body)?;
    if let Some(code) = &validated.code {
        if *code != existing.code {
            return Err(ApiError::validation(
                "code is immutable; omit it or repeat the current code.",
            ));
        }
    }
    ensure_subject(&state, &center_id, validated.subject_id.as_deref()).await?;

    let mut tx = state.pool.begin().await?;
    let updated = sqlx::query(
        "UPDATE practice_packs \
         SET name = $3, description = $4, subject_id = $5::uuid, \
             price_vnd = $6, attempt_credits = $7::int, \
             validity_days = $8::int, status = $9, \
             updated_at = now(), updated_by = $10::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&pack_id)
    .bind(&center_id)
    .bind(&validated.name)
    .bind(validated.description.as_deref())
    .bind(validated.subject_id.as_deref())
    .bind(validated.price_vnd)
    .bind(validated.attempt_credits)
    .bind(validated.validity_days)
    .bind(&validated.status)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(pack_not_found());
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "practice_pack.updated",
        "practice_pack",
        &pack_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_pack(&state, &center_id, &pack_id, false).await?,
    ))
}

/// `DELETE /api/v1/practice-packs/{id}` — soft-delete the
/// catalog row; granted entitlements keep working from
/// their snapshot until they expire or run out.
#[utoipa::path(
    delete,
    path = "/api/v1/practice-packs/{id}",
    tag = "billing",
    description = "Soft-delete a practice pack from the catalog: it can no longer be bought and no longer gates practice attempts, while entitlements already granted keep their snapshot and stay usable until expiry or exhaustion, and past attempts/results are untouched. Requires permission practice-packs:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Practice pack id")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Practice pack deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_practice_pack(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(pack_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let (caller, center_id, _roles) =
        require_payments(&state, &headers, "practice-packs:manage", &MANAGE_ROLES).await?;
    if uuid::Uuid::parse_str(&pack_id).is_err() {
        return Err(pack_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let deleted = sqlx::query(
        "UPDATE practice_packs \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&pack_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if deleted.rows_affected() == 0 {
        return Err(pack_not_found());
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "practice_pack.deleted",
        "practice_pack",
        &pack_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------
// Endpoints: checkout, order and entitlement reads
// ---------------------------------------------------------------------

const ORDER_COLUMNS: &str = "o.id::text AS id, o.order_code, \
     o.pack_id::text AS pack_id, o.pack_code, o.pack_name, \
     o.subject_id::text AS subject_id, s.name AS subject_name, \
     o.student_id::text AS student_id, \
     su.full_name AS student_name, o.status, o.amount_vnd, \
     o.attempt_credits::bigint AS attempt_credits, \
     o.validity_days::bigint AS validity_days, \
     o.transfer_content, o.bank_bin, o.bank_account_number, \
     o.bank_account_name, o.expires_at::text AS expires_at, \
     o.paid_at::text AS paid_at, o.created_at::text AS created_at";

fn order_from_row(row: &sqlx::postgres::PgRow) -> Result<PracticePackOrder, ApiError> {
    let status: String = row.try_get("status")?;
    let bank_bin: Option<String> = row.try_get("bank_bin")?;
    let bank_account_number: Option<String> = row.try_get("bank_account_number")?;
    let amount_vnd: i64 = row.try_get("amount_vnd")?;
    let transfer_content: String = row.try_get("transfer_content")?;
    // Regenerated from the snapshot like course orders;
    // only a pending order is payable.
    let vietqr_payload = match (&status, &bank_bin, &bank_account_number) {
        (status, Some(bin), Some(account)) if status == "pending" && amount_vnd > 0 => {
            Some(vietqr_payload(bin, account, amount_vnd, &transfer_content))
        }
        _ => None,
    };
    Ok(PracticePackOrder {
        id: row.try_get("id")?,
        order_code: row.try_get("order_code")?,
        pack_id: row.try_get("pack_id")?,
        pack_code: row.try_get("pack_code")?,
        pack_name: row.try_get("pack_name")?,
        subject_id: row.try_get("subject_id")?,
        subject_name: row.try_get("subject_name")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        status,
        amount_vnd,
        attempt_credits: row.try_get("attempt_credits")?,
        validity_days: row.try_get("validity_days")?,
        transfer_content,
        bank_bin,
        bank_account_number,
        bank_account_name: row.try_get("bank_account_name")?,
        vietqr_payload,
        expires_at: row.try_get("expires_at")?,
        paid_at: row.try_get("paid_at")?,
        created_at: row.try_get("created_at")?,
    })
}

async fn load_order(
    state: &AppState,
    center_id: &str,
    order_id: &str,
) -> Result<PracticePackOrder, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ORDER_COLUMNS} FROM practice_pack_orders o \
         LEFT JOIN subjects s ON s.id = o.subject_id \
         JOIN users su ON su.id = o.student_id \
         WHERE o.id = $1::uuid AND o.center_id = $2::uuid \
           AND o.deleted_at IS NULL"
    )))
    .bind(order_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => order_from_row(&row),
        None => Err(pack_order_not_found()),
    }
}

/// Lazily expires pending pack orders past their TTL inside
/// the caller's scope, mirroring course orders: no
/// background job yet, and a stale pending order is never
/// payable.
async fn expire_stale_pack_orders(
    state: &AppState,
    center_id: &str,
    student_filter: Option<&str>,
    parent_id: Option<&str>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE practice_pack_orders o \
         SET status = 'expired', updated_at = now() \
         WHERE o.center_id = $1::uuid AND o.status = 'pending' \
           AND o.expires_at <= now() AND o.deleted_at IS NULL \
           AND ($2::uuid IS NULL OR o.student_id = $2::uuid) \
           AND ($3::uuid IS NULL OR EXISTS(SELECT 1 \
                 FROM parent_student_links l \
                 WHERE l.parent_user_id = $3::uuid \
                   AND l.student_user_id = o.student_id \
                   AND l.center_id = o.center_id \
                   AND l.deleted_at IS NULL))",
    )
    .bind(center_id)
    .bind(student_filter)
    .bind(parent_id)
    .execute(&state.pool)
    .await?;
    Ok(())
}

/// Grants the entitlement of a paid order from its terms
/// snapshot, exactly once per order: the partial unique
/// index on `order_id` makes a replayed activation a
/// no-op. Returns the entitlement id when this call
/// granted it.
#[expect(
    clippy::too_many_arguments,
    reason = "one insert with tenant, pack, order, student, scope, credits, validity and actor"
)]
async fn grant_entitlement_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    pack_id: &str,
    order_id: &str,
    student_id: &str,
    subject_id: Option<&str>,
    attempt_credits: Option<i64>,
    validity_days: i64,
    actor_id: Option<&str>,
) -> Result<Option<String>, ApiError> {
    let entitlement_id: Option<String> = sqlx::query_scalar(
        "INSERT INTO student_practice_packs \
             (center_id, pack_id, order_id, student_id, \
              subject_id, total_credits, remaining_credits, \
              starts_at, expires_at, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, \
                 $5::uuid, $6::int, $6::int, now(), \
                 now() + make_interval(days => $7::int), \
                 $8::uuid, $8::uuid) \
         ON CONFLICT (order_id) WHERE deleted_at IS NULL \
         DO NOTHING \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(pack_id)
    .bind(order_id)
    .bind(student_id)
    .bind(subject_id)
    .bind(attempt_credits)
    .bind(validity_days)
    .bind(actor_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(entitlement_id)
}

/// `POST /api/v1/practice-packs/{id}/checkout` — create a
/// pack order and its dynamic `VietQR` payload, or settle
/// a zero-price pack immediately.
#[utoipa::path(
    post,
    path = "/api/v1/practice-packs/{id}/checkout",
    tag = "billing",
    description = "Buy a published practice pack through the existing VietQR flow (feature 99): the server prices the order from the catalog and snapshots price, subject scope, credits and validity, returning a dynamic VietQR Napas247 payload whose transfer content carries the unique PCK order code; the Casso webhook activates one entitlement per paid order exactly once. A student buys for themself, a parent for a linked child, SUPER_ADMIN/CLASS_COORDINATOR for a named student. One live pending order per student and pack: a repeat checkout (or the same Idempotency-Key) returns the pending order with 200. Buying while an entitlement is live is a top-up grant of its own. A zero-price pack settles as paid and grants immediately. A draft/archived or other-center pack answers PRACTICE_PACK_NOT_FOUND, missing payment configuration 503 PAYMENT_NOT_CONFIGURED. Requires permission payments:create.",
    params(("id" = String, Path, description = "Practice pack id")),
    request_body = CheckoutPracticePackRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Pending order with VietQR payload (or paid for a zero-price pack)", body = Envelope<PracticePackOrder>), (status = 200, description = "Existing pending order returned idempotently", body = Envelope<PracticePackOrder>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn checkout_practice_pack(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(pack_id): Path<String>,
    Json(body): Json<CheckoutPracticePackRequest>,
) -> Result<(StatusCode, Json<Envelope<PracticePackOrder>>), ApiError> {
    let (caller, center_id, roles) =
        require_payments(&state, &headers, "payments:create", &CREATE_ROLES).await?;
    let student_id = resolve_student_id(&roles, caller.user_id(), body.student_id.as_deref())?;
    verify_student(&state, &center_id, &caller, &roles, &student_id).await?;
    let idempotency_key = match headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(key) if key.chars().count() <= MAX_IDEMPOTENCY_KEY_CHARS => Some(key.to_string()),
        Some(_) => {
            return Err(ApiError::validation(
                "Idempotency-Key must be at most 100 characters.",
            ));
        }
        None => None,
    };
    if uuid::Uuid::parse_str(&pack_id).is_err() {
        return Err(pack_not_found());
    }

    let mut tx = state.pool.begin().await?;
    // Serialize checkout for one student and pack so two
    // concurrent checkouts cannot both pass the
    // pending-order check (the partial unique index is
    // the backstop), mirroring course checkout.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!(
            "practice-pack-checkout:{center_id}:{student_id}:{pack_id}"
        ))
        .execute(&mut *tx)
        .await?;
    let pack_row = sqlx::query(
        "SELECT code, name, subject_id::text AS subject_id, \
                price_vnd, attempt_credits::bigint AS attempt_credits, \
                validity_days::bigint AS validity_days \
         FROM practice_packs \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'published' AND deleted_at IS NULL",
    )
    .bind(&pack_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(pack_row) = pack_row else {
        return Err(pack_not_found());
    };
    let pack_code: String = pack_row.try_get("code")?;
    let pack_name: String = pack_row.try_get("name")?;
    let subject_id: Option<String> = pack_row.try_get("subject_id")?;
    let price_vnd: i64 = pack_row.try_get("price_vnd")?;
    let attempt_credits: Option<i64> = pack_row.try_get("attempt_credits")?;
    let validity_days: i64 = pack_row.try_get("validity_days")?;

    sqlx::query(
        "UPDATE practice_pack_orders \
         SET status = 'expired', updated_at = now() \
         WHERE center_id = $1::uuid AND student_id = $2::uuid \
           AND pack_id = $3::uuid AND status = 'pending' \
           AND expires_at <= now() AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .bind(&student_id)
    .bind(&pack_id)
    .execute(&mut *tx)
    .await?;
    if let Some(key) = &idempotency_key {
        let existing = sqlx::query(
            "SELECT id::text AS id, pack_id::text AS pack_id, \
                    student_id::text AS student_id \
             FROM practice_pack_orders \
             WHERE center_id = $1::uuid AND created_by = $2::uuid \
               AND idempotency_key = $3 AND deleted_at IS NULL",
        )
        .bind(&center_id)
        .bind(caller.user_id())
        .bind(key)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(row) = existing {
            let existing_pack: String = row.try_get("pack_id")?;
            let existing_student: String = row.try_get("student_id")?;
            if existing_pack != pack_id || existing_student != student_id {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "IDEMPOTENCY_KEY_CONFLICT",
                    "This Idempotency-Key already belongs to another order.",
                ));
            }
            let order_id: String = row.try_get("id")?;
            tx.commit().await?;
            return Ok((
                StatusCode::OK,
                Envelope::ok(load_order(&state, &center_id, &order_id).await?),
            ));
        }
    }
    let pending_id: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM practice_pack_orders \
         WHERE center_id = $1::uuid AND student_id = $2::uuid \
           AND pack_id = $3::uuid AND status = 'pending' \
           AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .bind(&student_id)
    .bind(&pack_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(order_id) = pending_id {
        tx.commit().await?;
        return Ok((
            StatusCode::OK,
            Envelope::ok(load_order(&state, &center_id, &order_id).await?),
        ));
    }

    let payment = if price_vnd > 0 {
        Some(
            state
                .config
                .payment
                .as_ref()
                .ok_or_else(payment_not_configured)?,
        )
    } else {
        state.config.payment.as_ref()
    };
    let order_ttl_minutes = payment.map_or(30, |config| config.order_ttl_minutes);
    let settled = price_vnd == 0;

    let mut order_id: Option<String> = None;
    for _ in 0..5 {
        let code = fresh_prefixed_order_code("PCK");
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM practice_pack_orders \
             WHERE order_code = $1)",
        )
        .bind(&code)
        .fetch_one(&mut *tx)
        .await?;
        if taken {
            continue;
        }
        let inserted: String = sqlx::query_scalar(
            "INSERT INTO practice_pack_orders \
                 (center_id, order_code, pack_id, student_id, \
                  pack_code, pack_name, subject_id, \
                  attempt_credits, validity_days, amount_vnd, \
                  status, transfer_content, bank_bin, \
                  bank_account_number, bank_account_name, \
                  idempotency_key, expires_at, paid_at, \
                  created_by, updated_by) \
             VALUES ($1::uuid, $2, $3::uuid, $4::uuid, $5, $6, \
                     $7::uuid, $8::int, $9::int, $10, $11, $12, $13, $14, \
                     $15, $16, now() + make_interval(mins => $17), \
                     CASE WHEN $11 = 'paid' THEN now() END, \
                     $18::uuid, $18::uuid) \
             RETURNING id::text",
        )
        .bind(&center_id)
        .bind(&code)
        .bind(&pack_id)
        .bind(&student_id)
        .bind(&pack_code)
        .bind(&pack_name)
        .bind(subject_id.as_deref())
        .bind(attempt_credits)
        .bind(validity_days)
        .bind(price_vnd)
        .bind(if settled { "paid" } else { "pending" })
        .bind(transfer_content(&code))
        .bind(payment.map(|config| config.bank_bin.as_str()))
        .bind(payment.map(|config| config.account_number.as_str()))
        .bind(payment.map(|config| config.account_name.as_str()))
        .bind(idempotency_key.as_deref())
        .bind(order_ttl_minutes)
        .bind(caller.user_id())
        .fetch_one(&mut *tx)
        .await?;
        order_id = Some(inserted);
        break;
    }
    let Some(order_id) = order_id else {
        return Err(ApiError::internal());
    };

    if settled {
        let entitlement_id = grant_entitlement_tx(
            &mut tx,
            &center_id,
            &pack_id,
            &order_id,
            &student_id,
            subject_id.as_deref(),
            attempt_credits,
            validity_days,
            Some(caller.user_id()),
        )
        .await?;
        if let Some(entitlement_id) = entitlement_id {
            audit_tx(
                &mut tx,
                &center_id,
                caller.user_id(),
                "student_practice_pack.granted",
                "student_practice_pack",
                &entitlement_id,
            )
            .await?;
        }
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "practice_pack_order.created",
        "practice_pack_order",
        &order_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_order(&state, &center_id, &order_id).await?),
    ))
}

/// `GET /api/v1/practice-pack-orders` — scoped order list,
/// newest first.
#[utoipa::path(
    get,
    path = "/api/v1/practice-pack-orders",
    tag = "billing",
    description = "List practice pack orders newest first, paginated page/perPage (default 20, max 100), filtered by status (pending/paid/expired/cancelled). Staff read the whole center and may narrow by studentId; a student reads only their own orders, a parent only linked children's. Stale pending orders are expired lazily before the list is built, so a listed pending order is still payable and carries its VietQR payload. Requires permission payments:read.",
    params(ListPracticePackOrdersQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of practice pack orders with meta", body = Envelope<Vec<PracticePackOrder>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_practice_pack_orders(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPracticePackOrdersQuery>,
) -> Result<Json<Envelope<Vec<PracticePackOrder>>>, ApiError> {
    let (caller, center_id, roles) =
        require_payments(&state, &headers, "payments:read", &READ_ROLES).await?;
    if let Some(status) = query.status.as_deref() {
        if !ORDER_STATUSES.contains(&status) {
            return Err(ApiError::validation(
                "status must be pending, paid, expired or cancelled.",
            ));
        }
    }
    let (student_filter, parent_scope) = read_scope_with(
        &roles,
        caller.user_id(),
        query.student_id.as_deref(),
        pack_order_not_found,
    )?;
    let parent_id = if parent_scope {
        Some(caller.user_id())
    } else {
        None
    };
    expire_stale_pack_orders(&state, &center_id, student_filter.as_deref(), parent_id).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "o.center_id = $1::uuid AND o.deleted_at IS NULL \
         AND ($2::text IS NULL OR o.status = $2) \
         AND ($3::uuid IS NULL OR o.student_id = $3::uuid) \
         AND ($4::uuid IS NULL OR EXISTS(SELECT 1 \
               FROM parent_student_links l \
               WHERE l.parent_user_id = $4::uuid \
                 AND l.student_user_id = o.student_id \
                 AND l.center_id = o.center_id \
                 AND l.deleted_at IS NULL))";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM practice_pack_orders o WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(student_filter.as_deref())
    .bind(parent_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ORDER_COLUMNS} FROM practice_pack_orders o \
         LEFT JOIN subjects s ON s.id = o.subject_id \
         JOIN users su ON su.id = o.student_id \
         WHERE {scope} \
         ORDER BY o.created_at DESC, o.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(student_filter.as_deref())
    .bind(parent_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut orders = Vec::with_capacity(rows.len());
    for row in &rows {
        orders.push(order_from_row(row)?);
    }
    Ok(Envelope::paged(orders, page_meta(page, per_page, total)))
}

/// `GET /api/v1/practice-pack-orders/{id}` — one scoped
/// order; the pack page polls this while the payer
/// transfers.
#[utoipa::path(
    get,
    path = "/api/v1/practice-pack-orders/{id}",
    tag = "billing",
    description = "Read one practice pack order inside the caller's scope (staff whole center, student own, parent linked child); outside the scope answers PRACTICE_PACK_ORDER_NOT_FOUND. A pending order past its TTL is expired lazily and returned as expired without a VietQR payload. Requires permission payments:read.",
    params(("id" = String, Path, description = "Practice pack order id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Practice pack order", body = Envelope<PracticePackOrder>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_practice_pack_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(order_id): Path<String>,
) -> Result<Json<Envelope<PracticePackOrder>>, ApiError> {
    let (caller, center_id, roles) =
        require_payments(&state, &headers, "payments:read", &READ_ROLES).await?;
    if uuid::Uuid::parse_str(&order_id).is_err() {
        return Err(pack_order_not_found());
    }
    let (student_filter, parent_scope) =
        read_scope_with(&roles, caller.user_id(), None, pack_order_not_found)?;
    let parent_id = if parent_scope {
        Some(caller.user_id())
    } else {
        None
    };
    expire_stale_pack_orders(&state, &center_id, student_filter.as_deref(), parent_id).await?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ORDER_COLUMNS} FROM practice_pack_orders o \
         LEFT JOIN subjects s ON s.id = o.subject_id \
         JOIN users su ON su.id = o.student_id \
         WHERE o.id = $1::uuid AND o.center_id = $2::uuid \
           AND o.deleted_at IS NULL \
           AND ($3::uuid IS NULL OR o.student_id = $3::uuid) \
           AND ($4::uuid IS NULL OR EXISTS(SELECT 1 \
                 FROM parent_student_links l \
                 WHERE l.parent_user_id = $4::uuid \
                   AND l.student_user_id = o.student_id \
                   AND l.center_id = o.center_id \
                   AND l.deleted_at IS NULL))"
    )))
    .bind(&order_id)
    .bind(&center_id)
    .bind(student_filter.as_deref())
    .bind(parent_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => Ok(Envelope::ok(order_from_row(&row)?)),
        None => Err(pack_order_not_found()),
    }
}

const ENTITLEMENT_COLUMNS: &str = "e.id::text AS id, \
     e.pack_id::text AS pack_id, p.code AS pack_code, \
     p.name AS pack_name, e.order_id::text AS order_id, \
     e.student_id::text AS student_id, \
     su.full_name AS student_name, \
     e.subject_id::text AS subject_id, s.name AS subject_name, \
     e.total_credits::bigint AS total_credits, \
     e.remaining_credits::bigint AS remaining_credits, \
     (e.status = 'revoked') AS revoked, \
     (e.expires_at <= now()) AS expired, \
     e.starts_at::text AS starts_at, \
     e.expires_at::text AS expires_at, \
     e.created_at::text AS created_at";

fn entitlement_from_row(row: &sqlx::postgres::PgRow) -> Result<StudentPracticePack, ApiError> {
    let remaining_credits: Option<i64> = row.try_get("remaining_credits")?;
    Ok(StudentPracticePack {
        id: row.try_get("id")?,
        pack_id: row.try_get("pack_id")?,
        pack_code: row.try_get("pack_code")?,
        pack_name: row.try_get("pack_name")?,
        order_id: row.try_get("order_id")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        subject_id: row.try_get("subject_id")?,
        subject_name: row.try_get("subject_name")?,
        total_credits: row.try_get("total_credits")?,
        remaining_credits,
        status: effective_status(
            row.try_get("revoked")?,
            row.try_get("expired")?,
            remaining_credits,
        )
        .to_string(),
        starts_at: row.try_get("starts_at")?,
        expires_at: row.try_get("expires_at")?,
        created_at: row.try_get("created_at")?,
    })
}

/// `GET /api/v1/student-practice-packs` — scoped
/// entitlement list with remaining credits and effective
/// status, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/student-practice-packs",
    tag = "billing",
    description = "List granted practice pack entitlements newest first, paginated page/perPage (default 20, max 100), with remainingCredits (null means unlimited inside the validity period) and effective status active/expired/exhausted/revoked. Staff read the whole center and may narrow by studentId; a student reads only their own packs, a parent only linked children's. Requires permission practice-packs:read.",
    params(ListStudentPracticePacksQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of student practice packs with meta", body = Envelope<Vec<StudentPracticePack>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_student_practice_packs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListStudentPracticePacksQuery>,
) -> Result<Json<Envelope<Vec<StudentPracticePack>>>, ApiError> {
    let (caller, center_id, roles) =
        require_payments(&state, &headers, "practice-packs:read", &CATALOG_READ_ROLES).await?;
    let (student_filter, parent_scope) = read_scope_with(
        &roles,
        caller.user_id(),
        query.student_id.as_deref(),
        pack_order_not_found,
    )?;
    let parent_id = if parent_scope {
        Some(caller.user_id())
    } else {
        None
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "e.center_id = $1::uuid AND e.deleted_at IS NULL \
         AND ($2::uuid IS NULL OR e.student_id = $2::uuid) \
         AND ($3::uuid IS NULL OR EXISTS(SELECT 1 \
               FROM parent_student_links l \
               WHERE l.parent_user_id = $3::uuid \
                 AND l.student_user_id = e.student_id \
                 AND l.center_id = e.center_id \
                 AND l.deleted_at IS NULL))";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM student_practice_packs e WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(student_filter.as_deref())
    .bind(parent_id)
    .fetch_one(&state.pool)
    .await?;
    // The pack join deliberately ignores the catalog soft
    // delete: a granted entitlement keeps naming its pack.
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ENTITLEMENT_COLUMNS} FROM student_practice_packs e \
         JOIN practice_packs p ON p.id = e.pack_id \
         LEFT JOIN subjects s ON s.id = e.subject_id \
         JOIN users su ON su.id = e.student_id \
         WHERE {scope} \
         ORDER BY e.created_at DESC, e.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(student_filter.as_deref())
    .bind(parent_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut entitlements = Vec::with_capacity(rows.len());
    for row in &rows {
        entitlements.push(entitlement_from_row(row)?);
    }
    Ok(Envelope::paged(
        entitlements,
        page_meta(page, per_page, total),
    ))
}

// ---------------------------------------------------------------------
// Webhook activation and attempt charging
// ---------------------------------------------------------------------

/// Records and applies one provider transaction naming a
/// pack order, in a single database transaction mirroring
/// the course-order path: the immutable event row, the
/// conditional `pending -> paid` transition, the
/// entitlement grant and the audit entry commit or roll
/// back together, so a replay activates nothing twice.
pub(crate) async fn process_pack_webhook_transaction(
    state: &AppState,
    transaction: &ProviderTransaction,
    order_code: &str,
) -> Result<PaymentWebhookResult, ApiError> {
    let mut tx = state.pool.begin().await?;
    let order_row = sqlx::query(
        "SELECT id::text AS id, center_id::text AS center_id, \
                pack_id::text AS pack_id, \
                student_id::text AS student_id, \
                subject_id::text AS subject_id, \
                attempt_credits::bigint AS attempt_credits, \
                validity_days::bigint AS validity_days, \
                status, amount_vnd, bank_account_number, \
                (status = 'pending' AND expires_at > now()) AS payable \
         FROM practice_pack_orders \
         WHERE order_code = $1 AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(order_code)
    .fetch_optional(&mut *tx)
    .await?;
    let facts = match &order_row {
        Some(row) => Some(OrderFacts {
            status: row.try_get("status")?,
            payable: row.try_get("payable")?,
            final_amount_vnd: row.try_get("amount_vnd")?,
            bank_account_number: row.try_get("bank_account_number")?,
        }),
        None => None,
    };
    let decision = decide_webhook(
        transaction.amount_vnd,
        transaction.beneficiary_account.as_deref(),
        facts.as_ref(),
    );
    let order_id: Option<String> = match &order_row {
        Some(row) => Some(row.try_get("id")?),
        None => None,
    };
    let center_id: Option<String> = match &order_row {
        Some(row) => Some(row.try_get("center_id")?),
        None => None,
    };
    let recorded: Option<String> = sqlx::query_scalar(
        "INSERT INTO payment_webhook_events \
             (provider, provider_transaction_id, center_id, \
              practice_pack_order_id, amount_vnd, description, \
              outcome, raw_payload) \
         VALUES ('casso', $1, $2::uuid, $3::uuid, $4, $5, $6, \
                 $7::jsonb) \
         ON CONFLICT (provider, provider_transaction_id) DO NOTHING \
         RETURNING id::text",
    )
    .bind(&transaction.transaction_id)
    .bind(center_id.as_deref())
    .bind(order_id.as_deref())
    .bind(transaction.amount_vnd)
    .bind(&transaction.description)
    .bind(decision.outcome())
    .bind(transaction.raw.to_string())
    .fetch_optional(&mut *tx)
    .await?;
    if recorded.is_none() {
        tx.commit().await?;
        return Ok(PaymentWebhookResult {
            provider_transaction_id: transaction.transaction_id.clone(),
            outcome: "duplicate".to_string(),
            order_code: Some(order_code.to_string()),
        });
    }

    if let Some(row) = &order_row {
        let order_id: String = row.try_get("id")?;
        let center_id: String = row.try_get("center_id")?;
        match decision {
            WebhookDecision::Matched => {
                let paid = sqlx::query(
                    "UPDATE practice_pack_orders \
                     SET status = 'paid', paid_at = now(), \
                         provider_transaction_id = $2, \
                         updated_at = now() \
                     WHERE id = $1::uuid AND status = 'pending' \
                       AND expires_at > now() \
                       AND deleted_at IS NULL",
                )
                .bind(&order_id)
                .bind(&transaction.transaction_id)
                .execute(&mut *tx)
                .await?;
                if paid.rows_affected() == 1 {
                    let pack_id: String = row.try_get("pack_id")?;
                    let student_id: String = row.try_get("student_id")?;
                    let subject_id: Option<String> = row.try_get("subject_id")?;
                    let attempt_credits: Option<i64> = row.try_get("attempt_credits")?;
                    let validity_days: i64 = row.try_get("validity_days")?;
                    let entitlement_id = grant_entitlement_tx(
                        &mut tx,
                        &center_id,
                        &pack_id,
                        &order_id,
                        &student_id,
                        subject_id.as_deref(),
                        attempt_credits,
                        validity_days,
                        None,
                    )
                    .await?;
                    sqlx::query(
                        "INSERT INTO audit_logs \
                             (center_id, actor_user_id, action, entity, \
                              entity_id, metadata) \
                         VALUES ($1::uuid, NULL, \
                                 'practice_pack_order.paid', \
                                 'practice_pack_order', $2, $3::jsonb)",
                    )
                    .bind(&center_id)
                    .bind(&order_id)
                    .bind(
                        serde_json::json!({
                            "provider": "casso",
                            "providerTransactionId":
                                transaction.transaction_id,
                            "amountVnd": transaction.amount_vnd,
                            "studentPracticePackId": entitlement_id,
                        })
                        .to_string(),
                    )
                    .execute(&mut *tx)
                    .await?;
                }
            }
            WebhookDecision::OrderExpired => {
                sqlx::query(
                    "UPDATE practice_pack_orders \
                     SET status = 'expired', updated_at = now() \
                     WHERE id = $1::uuid AND status = 'pending' \
                       AND expires_at <= now() \
                       AND deleted_at IS NULL",
                )
                .bind(&order_id)
                .execute(&mut *tx)
                .await?;
            }
            _ => {}
        }
    }
    tx.commit().await?;
    Ok(PaymentWebhookResult {
        provider_transaction_id: transaction.transaction_id.clone(),
        outcome: decision.outcome().to_string(),
        order_code: Some(order_code.to_string()),
    })
}

/// One charged practice attempt, reserved inside the
/// attempt-start transaction; the usage-ledger row is
/// written once the attempt id exists
/// (`record_attempt_charge_tx`).
pub(crate) struct PackCharge {
    student_pack_id: String,
    credits_charged: i64,
    remaining_after: Option<i64>,
}

/// Charges one practice attempt when the quiz is inside
/// the pack scope, inside the caller's transaction.
///
/// Returns `Ok(None)` when no charge applies: the quiz is
/// not a `quick` practice quiz, or no published pack covers
/// its subject (practice stays free until the center
/// configures a pack). When a published pack covers the
/// subject, the subject-specific, earliest-expiring usable
/// entitlement is charged with a conditional atomic
/// update (`remaining_credits > 0` and unexpired in the
/// `WHERE` clause), so concurrent starts cannot spend the
/// last credit twice even without the caller's student-row
/// lock. No usable entitlement answers
/// `PRACTICE_PACK_REQUIRED` / `PRACTICE_PACK_EXPIRED` /
/// `PRACTICE_PACK_CREDITS_EXHAUSTED`; already-produced
/// attempts and results are never touched.
pub(crate) async fn charge_attempt_credit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    student_id: &str,
    subject_id: &str,
    quiz_kind: &str,
) -> Result<Option<PackCharge>, ApiError> {
    if quiz_kind != "quick" {
        return Ok(None);
    }
    let gated: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM practice_packs \
         WHERE center_id = $1::uuid AND status = 'published' \
           AND deleted_at IS NULL \
           AND (subject_id IS NULL OR subject_id = $2::uuid))",
    )
    .bind(center_id)
    .bind(subject_id)
    .fetch_one(&mut **tx)
    .await?;
    if !gated {
        return Ok(None);
    }
    let candidate = sqlx::query(
        "SELECT id::text AS id, \
                remaining_credits::bigint AS remaining_credits \
         FROM student_practice_packs \
         WHERE center_id = $1::uuid AND student_id = $2::uuid \
           AND status = 'active' AND deleted_at IS NULL \
           AND expires_at > now() \
           AND (remaining_credits IS NULL OR remaining_credits > 0) \
           AND (subject_id IS NULL OR subject_id = $3::uuid) \
         ORDER BY (subject_id IS NULL), expires_at, created_at, id \
         LIMIT 1 \
         FOR UPDATE",
    )
    .bind(center_id)
    .bind(student_id)
    .bind(subject_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(candidate) = candidate else {
        // Classify the refusal from the student's covering
        // grants so the client can say what to buy next.
        let row = sqlx::query(
            "SELECT \
               bool_or(expires_at > now() \
                       AND remaining_credits = 0) \
                   AS has_unexpired_exhausted, \
               bool_or(expires_at <= now()) AS has_expired \
             FROM student_practice_packs \
             WHERE center_id = $1::uuid \
               AND student_id = $2::uuid \
               AND status = 'active' AND deleted_at IS NULL \
               AND (subject_id IS NULL \
                    OR subject_id = $3::uuid)",
        )
        .bind(center_id)
        .bind(student_id)
        .bind(subject_id)
        .fetch_one(&mut **tx)
        .await?;
        let has_unexpired_exhausted: Option<bool> = row.try_get("has_unexpired_exhausted")?;
        let has_expired: Option<bool> = row.try_get("has_expired")?;
        return Err(pack_block_error(
            has_unexpired_exhausted.unwrap_or(false),
            has_expired.unwrap_or(false),
        ));
    };
    let student_pack_id: String = candidate.try_get("id")?;
    let remaining_before: Option<i64> = candidate.try_get("remaining_credits")?;
    // The atomic charge: the conditions are re-checked in
    // the UPDATE itself, so a racing start that spent the
    // last credit (or an expiry passing mid-transaction)
    // makes this affect zero rows instead of overdrawing.
    let charged = sqlx::query(
        "UPDATE student_practice_packs \
         SET remaining_credits = CASE \
                 WHEN remaining_credits IS NULL THEN NULL \
                 ELSE remaining_credits - 1 END, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'active' AND deleted_at IS NULL \
           AND expires_at > now() \
           AND (remaining_credits IS NULL \
                OR remaining_credits > 0) \
         RETURNING remaining_credits::bigint AS remaining_after",
    )
    .bind(&student_pack_id)
    .bind(center_id)
    .bind(student_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(charged) = charged else {
        return Err(pack_block_error(true, false));
    };
    Ok(Some(PackCharge {
        student_pack_id,
        credits_charged: i64::from(remaining_before.is_some()),
        remaining_after: charged.try_get("remaining_after")?,
    }))
}

/// Writes the immutable usage-ledger row for a charged
/// attempt inside the same transaction, unique per
/// attempt so a charge can never be recorded twice.
pub(crate) async fn record_attempt_charge_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    student_id: &str,
    quiz_id: &str,
    attempt_id: &str,
    charge: &PackCharge,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO practice_pack_usages \
             (center_id, student_pack_id, student_id, quiz_id, \
              attempt_id, credits_charged, remaining_after, \
              created_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, \
                 $5::uuid, $6::int, $7::int, $3::uuid)",
    )
    .bind(center_id)
    .bind(&charge.student_pack_id)
    .bind(student_id)
    .bind(quiz_id)
    .bind(attempt_id)
    .bind(charge.credits_charged)
    .bind(charge.remaining_after)
    .execute(&mut **tx)
    .await?;
    audit_tx(
        tx,
        center_id,
        student_id,
        "practice_pack.credit_charged",
        "student_practice_pack",
        &charge.student_pack_id,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::super::handler::extract_prefixed_code;
    use super::*;

    fn request() -> PracticePackRequest {
        PracticePackRequest {
            code: Some("luyen-toan-50".to_string()),
            name: "Luyện Toán 50 lượt".to_string(),
            description: None,
            subject_id: None,
            price_vnd: 199_000,
            attempt_credits: Some(50),
            validity_days: 90,
            status: Some("published".to_string()),
        }
    }

    #[test]
    fn pack_validation_normalizes_and_bounds_terms() {
        let validated = validate_pack(&request()).expect("valid pack");
        assert_eq!(validated.code.as_deref(), Some("LUYEN-TOAN-50"));
        assert_eq!(validated.attempt_credits, Some(50));

        // A time-based pack carries no credit count.
        let mut time_based = request();
        time_based.attempt_credits = None;
        time_based.validity_days = 30;
        assert!(validate_pack(&time_based).is_ok());

        for mutate in [
            |r: &mut PracticePackRequest| r.code = Some("x".to_string()),
            |r: &mut PracticePackRequest| r.name = "  ".to_string(),
            |r: &mut PracticePackRequest| r.price_vnd = -1,
            |r: &mut PracticePackRequest| r.attempt_credits = Some(0),
            |r: &mut PracticePackRequest| r.validity_days = 0,
            |r: &mut PracticePackRequest| r.status = Some("live".to_string()),
        ] {
            let mut bad = request();
            mutate(&mut bad);
            assert!(validate_pack(&bad).is_err());
        }
    }

    #[test]
    fn effective_status_and_block_errors_distinguish_expiry_from_exhaustion() {
        assert_eq!(effective_status(false, false, Some(3)), "active");
        assert_eq!(effective_status(false, false, None), "active");
        assert_eq!(effective_status(false, false, Some(0)), "exhausted");
        // Expiry wins over exhaustion, and revoked wins
        // over both: the state the student must act on.
        assert_eq!(effective_status(false, true, Some(0)), "expired");
        assert_eq!(effective_status(true, true, Some(0)), "revoked");

        assert_eq!(
            pack_block_error(false, false).code,
            "PRACTICE_PACK_REQUIRED"
        );
        assert_eq!(pack_block_error(false, true).code, "PRACTICE_PACK_EXPIRED");
        assert_eq!(
            pack_block_error(true, true).code,
            "PRACTICE_PACK_CREDITS_EXHAUSTED"
        );
    }

    #[test]
    fn pack_order_codes_are_extractable_and_distinct_from_course_codes() {
        let code = fresh_prefixed_order_code("PCK");
        assert!(code.starts_with("PCK"));
        assert_eq!(code.len(), 13);
        assert_eq!(
            extract_prefixed_code(
                &format!("FT123 lms {} thanh toan", code.to_lowercase()),
                "PCK"
            ),
            Some(code.clone())
        );
        // A course order code never reads as a pack code
        // and vice versa, so the shared webhook routes each
        // transfer to exactly one order kind.
        assert_eq!(extract_prefixed_code("LMS CRS0123456789", "PCK"), None);
        assert_eq!(extract_prefixed_code(&format!("LMS {code}"), "CRS"), None);
    }
}
