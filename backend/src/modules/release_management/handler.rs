//! HTTP handlers for release management and
//! rollback (phase 9, feature 87): center managers
//! keep the release ledger, record pre-release gate
//! checks, approve only when the gate is green, and
//! record the release or its rollback. The service
//! layer owns validation, the lifecycle and the
//! approval gate; these handlers authenticate, check
//! the permission plus a matrix role and center
//! scope, and map DTOs.
//!
//! RBAC: `release:read` and `release:manage` for
//! `SUPER_ADMIN` and `ACADEMIC_MANAGER`;
//! `release:approve` (approval, recording the
//! release, recording the rollback) for the same two
//! roles, with four-eyes bans on the creator
//! approving alone and on the releaser recording
//! the rollback alone. Audit rows carry code,
//! environment, status and counts only -- never the
//! title, note, rollback plan, evidence, explanation
//! or minute content.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::release_management::repository::{CheckRow, MinuteRow, ReleaseRow, SummaryRow};
use crate::modules::release_management::service::{
    self, Caller, CheckInput, MinuteInput, ReleaseInput,
};

/// Roles that may read, manage and approve releases.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create or replace one release record.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertReleaseRequest {
    /// Runbook code, unique among live releases.
    pub code: String,
    pub version_label: String,
    pub title: String,
    /// `production`, `staging`, `desktop`, `mobile`
    /// or `other`; defaults to `production`.
    pub environment: Option<String>,
    /// `YYYY-MM-DD`.
    pub planned_release_date: Option<String>,
    pub previous_version_label: Option<String>,
    /// Written rollback plan; required to approve.
    pub rollback_plan: Option<String>,
    pub note: Option<String>,
}

/// One release record with gate-check totals.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseRecord {
    pub id: String,
    pub code: String,
    pub version_label: String,
    pub title: String,
    pub environment: String,
    /// `draft`, `in_review`, `approved`, `released`,
    /// `rolled_back` or `cancelled`.
    pub status: String,
    pub planned_release_date: Option<String>,
    pub previous_version_label: Option<String>,
    pub rollback_plan: Option<String>,
    pub note: Option<String>,
    pub submitted_at: Option<String>,
    pub approved_by_name: Option<String>,
    pub approved_at: Option<String>,
    pub released_by_name: Option<String>,
    pub released_at: Option<String>,
    pub rolled_back_by_name: Option<String>,
    pub rolled_back_at: Option<String>,
    pub rollback_reason: Option<String>,
    pub created_by_name: Option<String>,
    /// Live gate checks recorded.
    pub check_count: i64,
    pub passed_checks: i64,
    /// Pending or failed checks blocking approval.
    pub blocking_checks: i64,
    pub waived_checks: i64,
    pub created_at: String,
    pub updated_at: String,
}

impl From<ReleaseRow> for ReleaseRecord {
    fn from(row: ReleaseRow) -> Self {
        Self {
            id: row.id,
            code: row.code,
            version_label: row.version_label,
            title: row.title,
            environment: row.environment,
            status: row.status,
            planned_release_date: row.planned_release_date,
            previous_version_label: row.previous_version_label,
            rollback_plan: row.rollback_plan,
            note: row.note,
            submitted_at: row.submitted_at,
            approved_by_name: row.approved_by_name,
            approved_at: row.approved_at,
            released_by_name: row.released_by_name,
            released_at: row.released_at,
            rolled_back_by_name: row.rolled_back_by_name,
            rolled_back_at: row.rolled_back_at,
            rollback_reason: row.rollback_reason,
            created_by_name: row.created_by_name,
            check_count: row.check_count,
            passed_checks: row.passed_checks,
            blocking_checks: row.blocking_checks,
            waived_checks: row.waived_checks,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListReleasesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    /// Matches code, version or title.
    pub search: Option<String>,
}

/// Optional note recorded as the transition minute.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseNoteRequest {
    pub note: Option<String>,
}

/// Rollback decision with its mandatory reason.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RollbackReleaseRequest {
    pub reason: String,
}

/// Record one pre-release gate check.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertReleaseCheckRequest {
    /// `tests`, `backup`, `migration`,
    /// `security_review`, `smoke_test`,
    /// `documentation`, `rollback_plan` or `other`.
    pub check_code: String,
    /// `pending`, `passed`, `failed` or `waived`.
    pub status: String,
    /// Required when the check passes.
    pub evidence_note: Option<String>,
    /// Required when the check is waived.
    pub explanation: Option<String>,
}

/// One pre-release gate check.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseGateCheck {
    pub id: String,
    pub release_id: String,
    pub check_code: String,
    /// `pending`, `passed`, `failed` or `waived`.
    pub status: String,
    pub evidence_note: Option<String>,
    pub explanation: Option<String>,
    pub updated_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<CheckRow> for ReleaseGateCheck {
    fn from(row: CheckRow) -> Self {
        Self {
            id: row.id,
            release_id: row.release_id,
            check_code: row.check_code,
            status: row.status,
            evidence_note: row.evidence_note,
            explanation: row.explanation,
            updated_by_name: row.updated_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Record one review or free-note minute.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateReleaseMinuteRequest {
    /// `review` or `note`.
    pub kind: String,
    pub title: String,
    pub content: String,
    /// `passed`, `failed` or `not_applicable`.
    pub outcome: Option<String>,
}

/// One immutable minute of a release.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseMinute {
    pub id: String,
    pub release_id: String,
    /// `review`, `approval`, `release`, `rollback`
    /// or `note`.
    pub kind: String,
    pub title: String,
    pub content: String,
    /// `passed`, `failed` or `not_applicable`.
    pub outcome: String,
    pub created_by_name: Option<String>,
    pub created_at: String,
}

impl From<MinuteRow> for ReleaseMinute {
    fn from(row: MinuteRow) -> Self {
        Self {
            id: row.id,
            release_id: row.release_id,
            kind: row.kind,
            title: row.title,
            content: row.content,
            outcome: row.outcome,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListReleaseMinutesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// Release counts by status plus blocking checks.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseSummary {
    pub total: i64,
    pub draft: i64,
    pub in_review: i64,
    pub approved: i64,
    pub released: i64,
    pub rolled_back: i64,
    pub cancelled: i64,
    pub blocking_checks: i64,
}

impl From<SummaryRow> for ReleaseSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            total: row.total,
            draft: row.draft,
            in_review: row.in_review,
            approved: row.approved,
            released: row.released,
            rolled_back: row.rolled_back,
            cancelled: row.cancelled,
            blocking_checks: row.blocking_checks,
        }
    }
}

// ---------------------------------------------------------------------
// Authorization
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

/// Permission plus matrix role plus center scope:
/// the permission alone (custom role) reaches
/// nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<Caller, ApiError> {
    let authorized: Authorized = rbac::require_permission(state, headers, permission).await?;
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
        .any(|role| MANAGER_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        user_id: authorized.user_id().to_string(),
        center_id,
        roles,
    })
}

fn release_input(request: UpsertReleaseRequest) -> ReleaseInput {
    ReleaseInput {
        code: request.code,
        version_label: request.version_label,
        title: request.title,
        environment: request.environment,
        planned_release_date: request.planned_release_date,
        previous_version_label: request.previous_version_label,
        rollback_plan: request.rollback_plan,
        note: request.note,
    }
}

// ---------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/releases` — releases of the center.
#[utoipa::path(
    get,
    path = "/api/v1/releases",
    tag = "release",
    description = "List release records of the caller's center (feature 87), newest first, optionally filtered by status and searched by code, version or title; each row carries gate-check totals. Requires permission release:read.",
    params(ListReleasesQuery),
    responses((status = 200, description = "Release page", body = Envelope<Vec<ReleaseRecord>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_releases(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListReleasesQuery>,
) -> Result<Json<Envelope<Vec<ReleaseRecord>>>, ApiError> {
    let caller = authorize(&state, &headers, "release:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (releases, total) = service::list_releases(
        &state.pool,
        &caller,
        query.status.as_deref(),
        query.search.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        releases.into_iter().map(ReleaseRecord::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/releases` — open one release.
#[utoipa::path(
    post,
    path = "/api/v1/releases",
    tag = "release",
    description = "Create a draft release record with a code unique among live releases of the center, its version, environment and optional planned date, previous version and rollback plan. A duplicate code answers 409 RELEASE_CODE_ALREADY_EXISTS. Audit-logged with code and status. Requires permission release:manage.",
    request_body = UpsertReleaseRequest,
    responses((status = 201, description = "Created release", body = Envelope<ReleaseRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_release(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpsertReleaseRequest>,
) -> Result<(StatusCode, Json<Envelope<ReleaseRecord>>), ApiError> {
    let caller = authorize(&state, &headers, "release:manage").await?;
    let release = service::create_release(&state.pool, &caller, release_input(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(ReleaseRecord::from(release)),
    ))
}

/// `GET /api/v1/releases/summary` — status counts.
#[utoipa::path(
    get,
    path = "/api/v1/releases/summary",
    tag = "release",
    description = "Count release records of the caller's center by status plus blocking gate checks on releases still being prepared. Requires permission release:read.",
    responses((status = 200, description = "Release summary", body = Envelope<ReleaseSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn release_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<ReleaseSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "release:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(ReleaseSummary::from(summary)))
}

/// `GET /api/v1/releases/{id}` — one release.
#[utoipa::path(
    get,
    path = "/api/v1/releases/{id}",
    tag = "release",
    description = "Get one release record of the caller's center with gate-check totals; another center's release answers RELEASE_NOT_FOUND. Requires permission release:read.",
    params(("id" = String, Path, description = "Release id")),
    responses((status = 200, description = "Release", body = Envelope<ReleaseRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_release(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(release_id): Path<String>,
) -> Result<Json<Envelope<ReleaseRecord>>, ApiError> {
    let caller = authorize(&state, &headers, "release:read").await?;
    let release = service::get_release(&state.pool, &caller, &release_id).await?;
    Ok(Envelope::ok(ReleaseRecord::from(release)))
}

/// `PUT /api/v1/releases/{id}` — edit an open release.
#[utoipa::path(
    put,
    path = "/api/v1/releases/{id}",
    tag = "release",
    description = "Replace the code, version, title, environment, planned date, previous version, rollback plan and note of a draft or in-review release; an approved or closed release answers 422 RELEASE_LOCKED and a duplicate code 409 RELEASE_CODE_ALREADY_EXISTS. Requires permission release:manage.",
    params(("id" = String, Path, description = "Release id")),
    request_body = UpsertReleaseRequest,
    responses((status = 200, description = "Updated release", body = Envelope<ReleaseRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_release(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(release_id): Path<String>,
    Json(request): Json<UpsertReleaseRequest>,
) -> Result<Json<Envelope<ReleaseRecord>>, ApiError> {
    let caller = authorize(&state, &headers, "release:manage").await?;
    let release =
        service::update_release(&state.pool, &caller, &release_id, release_input(request)).await?;
    Ok(Envelope::ok(ReleaseRecord::from(release)))
}

/// `DELETE /api/v1/releases/{id}` — remove a draft.
#[utoipa::path(
    delete,
    path = "/api/v1/releases/{id}",
    tag = "release",
    description = "Soft-delete a draft release record; a release already in review answers 422 RELEASE_INVALID_TRANSITION (cancel it instead so the ledger keeps it). Requires permission release:manage.",
    params(("id" = String, Path, description = "Release id")),
    responses((status = 200, description = "Deleted release", body = Envelope<ReleaseRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_release(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(release_id): Path<String>,
) -> Result<Json<Envelope<ReleaseRecord>>, ApiError> {
    let caller = authorize(&state, &headers, "release:manage").await?;
    let release = service::get_release(&state.pool, &caller, &release_id).await?;
    service::delete_release(&state.pool, &caller, &release_id).await?;
    Ok(Envelope::ok(ReleaseRecord::from(release)))
}

/// `POST /api/v1/releases/{id}/submit`.
#[utoipa::path(
    post,
    path = "/api/v1/releases/{id}/submit",
    tag = "release",
    description = "Submit a draft release for review and record the opening review minute (optional note) in the same transaction. Requires permission release:manage.",
    params(("id" = String, Path, description = "Release id")),
    request_body = ReleaseNoteRequest,
    responses((status = 200, description = "Release in review", body = Envelope<ReleaseRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn submit_release(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(release_id): Path<String>,
    Json(request): Json<ReleaseNoteRequest>,
) -> Result<Json<Envelope<ReleaseRecord>>, ApiError> {
    let caller = authorize(&state, &headers, "release:manage").await?;
    let release = service::submit_release(&state.pool, &caller, &release_id, request.note).await?;
    Ok(Envelope::ok(ReleaseRecord::from(release)))
}

/// `POST /api/v1/releases/{id}/approve`.
#[utoipa::path(
    post,
    path = "/api/v1/releases/{id}/approve",
    tag = "release",
    description = "Approve an in-review release and record the approval minute. Blocked with 422 RELEASE_NO_GATE_CHECKS when no check is recorded, 422 RELEASE_GATE_CHECKS_BLOCKING while a check is pending or failed, 422 RELEASE_ROLLBACK_PLAN_REQUIRED without a written rollback plan, and 403 RELEASE_SELF_APPROVAL for the release creator (four eyes). Requires permission release:approve.",
    params(("id" = String, Path, description = "Release id")),
    request_body = ReleaseNoteRequest,
    responses((status = 200, description = "Approved release", body = Envelope<ReleaseRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn approve_release(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(release_id): Path<String>,
    Json(request): Json<ReleaseNoteRequest>,
) -> Result<Json<Envelope<ReleaseRecord>>, ApiError> {
    let caller = authorize(&state, &headers, "release:approve").await?;
    let release = service::approve_release(&state.pool, &caller, &release_id, request.note).await?;
    Ok(Envelope::ok(ReleaseRecord::from(release)))
}

/// `POST /api/v1/releases/{id}/return`.
#[utoipa::path(
    post,
    path = "/api/v1/releases/{id}/return",
    tag = "release",
    description = "Return an in-review release to draft for changes and record the review minute (optional note). Requires permission release:manage.",
    params(("id" = String, Path, description = "Release id")),
    request_body = ReleaseNoteRequest,
    responses((status = 200, description = "Returned release", body = Envelope<ReleaseRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn return_release(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(release_id): Path<String>,
    Json(request): Json<ReleaseNoteRequest>,
) -> Result<Json<Envelope<ReleaseRecord>>, ApiError> {
    let caller = authorize(&state, &headers, "release:manage").await?;
    let release = service::return_release(&state.pool, &caller, &release_id, request.note).await?;
    Ok(Envelope::ok(ReleaseRecord::from(release)))
}

/// `POST /api/v1/releases/{id}/record-release`.
#[utoipa::path(
    post,
    path = "/api/v1/releases/{id}/record-release",
    tag = "release",
    description = "Record that an approved release went out, with its release minute; deploying itself stays with operator tooling. Requires permission release:approve.",
    params(("id" = String, Path, description = "Release id")),
    request_body = ReleaseNoteRequest,
    responses((status = 200, description = "Released release", body = Envelope<ReleaseRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn record_release(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(release_id): Path<String>,
    Json(request): Json<ReleaseNoteRequest>,
) -> Result<Json<Envelope<ReleaseRecord>>, ApiError> {
    let caller = authorize(&state, &headers, "release:approve").await?;
    let release = service::record_release(&state.pool, &caller, &release_id, request.note).await?;
    Ok(Envelope::ok(ReleaseRecord::from(release)))
}

/// `POST /api/v1/releases/{id}/cancel`.
#[utoipa::path(
    post,
    path = "/api/v1/releases/{id}/cancel",
    tag = "release",
    description = "Cancel a draft, in-review or approved release, keeping it in the ledger; an optional note is recorded as a minute. Requires permission release:manage.",
    params(("id" = String, Path, description = "Release id")),
    request_body = ReleaseNoteRequest,
    responses((status = 200, description = "Cancelled release", body = Envelope<ReleaseRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_release(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(release_id): Path<String>,
    Json(request): Json<ReleaseNoteRequest>,
) -> Result<Json<Envelope<ReleaseRecord>>, ApiError> {
    let caller = authorize(&state, &headers, "release:manage").await?;
    let release = service::cancel_release(&state.pool, &caller, &release_id, request.note).await?;
    Ok(Envelope::ok(ReleaseRecord::from(release)))
}

/// `POST /api/v1/releases/{id}/rollback`.
#[utoipa::path(
    post,
    path = "/api/v1/releases/{id}/rollback",
    tag = "release",
    description = "Record the rollback decision of a released release with its mandatory reason as a rollback minute; executing the rollback itself stays with operator tooling, and whoever recorded the release answers 403 RELEASE_SELF_ROLLBACK (four eyes). Requires permission release:approve.",
    params(("id" = String, Path, description = "Release id")),
    request_body = RollbackReleaseRequest,
    responses((status = 200, description = "Rolled-back release", body = Envelope<ReleaseRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn rollback_release(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(release_id): Path<String>,
    Json(request): Json<RollbackReleaseRequest>,
) -> Result<Json<Envelope<ReleaseRecord>>, ApiError> {
    let caller = authorize(&state, &headers, "release:approve").await?;
    let release =
        service::rollback_release(&state.pool, &caller, &release_id, &request.reason).await?;
    Ok(Envelope::ok(ReleaseRecord::from(release)))
}

/// `GET /api/v1/releases/{id}/checks`.
#[utoipa::path(
    get,
    path = "/api/v1/releases/{id}/checks",
    tag = "release",
    description = "List the pre-release gate checks of one release ordered by check code, each with its pending/passed/failed/waived status. Requires permission release:read.",
    params(("id" = String, Path, description = "Release id")),
    responses((status = 200, description = "Gate checks", body = Envelope<Vec<ReleaseGateCheck>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_release_checks(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(release_id): Path<String>,
) -> Result<Json<Envelope<Vec<ReleaseGateCheck>>>, ApiError> {
    let caller = authorize(&state, &headers, "release:read").await?;
    let checks = service::list_checks(&state.pool, &caller, &release_id).await?;
    Ok(Envelope::ok(
        checks.into_iter().map(ReleaseGateCheck::from).collect(),
    ))
}

/// `POST /api/v1/releases/{id}/checks`.
#[utoipa::path(
    post,
    path = "/api/v1/releases/{id}/checks",
    tag = "release",
    description = "Record or replace one gate check on a draft or in-review release; a passed check requires evidence, a waived check requires an explanation, and an approved or closed release answers 422 RELEASE_LOCKED. Audit-logged with check code and status. Requires permission release:manage.",
    params(("id" = String, Path, description = "Release id")),
    request_body = UpsertReleaseCheckRequest,
    responses((status = 201, description = "Recorded gate check", body = Envelope<ReleaseGateCheck>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn upsert_release_check(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(release_id): Path<String>,
    Json(request): Json<UpsertReleaseCheckRequest>,
) -> Result<(StatusCode, Json<Envelope<ReleaseGateCheck>>), ApiError> {
    let caller = authorize(&state, &headers, "release:manage").await?;
    let check = service::upsert_check(
        &state.pool,
        &caller,
        &release_id,
        CheckInput {
            check_code: request.check_code,
            status: request.status,
            evidence_note: request.evidence_note,
            explanation: request.explanation,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(ReleaseGateCheck::from(check)),
    ))
}

/// `DELETE /api/v1/releases/{id}/checks/{checkId}`.
#[utoipa::path(
    delete,
    path = "/api/v1/releases/{id}/checks/{checkId}",
    tag = "release",
    description = "Soft-delete one gate check of a draft or in-review release; a missing or foreign check answers RELEASE_CHECK_NOT_FOUND and an approved or closed release 422 RELEASE_LOCKED. Requires permission release:manage.",
    params(("id" = String, Path, description = "Release id"), ("checkId" = String, Path, description = "Gate check id")),
    responses((status = 200, description = "Deleted gate check", body = Envelope<ReleaseGateCheck>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_release_check(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((release_id, check_id)): Path<(String, String)>,
) -> Result<Json<Envelope<ReleaseGateCheck>>, ApiError> {
    let caller = authorize(&state, &headers, "release:manage").await?;
    let checks = service::list_checks(&state.pool, &caller, &release_id).await?;
    let check = checks
        .into_iter()
        .find(|check| check.id == check_id)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "RELEASE_CHECK_NOT_FOUND",
                "The requested gate check does not exist.",
            )
        })?;
    service::delete_check(&state.pool, &caller, &release_id, &check_id).await?;
    Ok(Envelope::ok(ReleaseGateCheck::from(check)))
}

/// `GET /api/v1/releases/{id}/minutes`.
#[utoipa::path(
    get,
    path = "/api/v1/releases/{id}/minutes",
    tag = "release",
    description = "List the immutable minutes of one release (review, approval, release, rollback, notes), newest first. Requires permission release:read.",
    params(("id" = String, Path, description = "Release id"), ListReleaseMinutesQuery),
    responses((status = 200, description = "Minute page", body = Envelope<Vec<ReleaseMinute>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_release_minutes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(release_id): Path<String>,
    Query(query): Query<ListReleaseMinutesQuery>,
) -> Result<Json<Envelope<Vec<ReleaseMinute>>>, ApiError> {
    let caller = authorize(&state, &headers, "release:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (minutes, total) = service::list_minutes(
        &state.pool,
        &caller,
        &release_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        minutes.into_iter().map(ReleaseMinute::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/releases/{id}/minutes`.
#[utoipa::path(
    post,
    path = "/api/v1/releases/{id}/minutes",
    tag = "release",
    description = "Record one immutable review or note minute with its outcome on a draft or in-review release; approval, release and rollback minutes are written by those actions. Requires permission release:manage.",
    params(("id" = String, Path, description = "Release id")),
    request_body = CreateReleaseMinuteRequest,
    responses((status = 201, description = "Recorded minute", body = Envelope<ReleaseMinute>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_release_minute(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(release_id): Path<String>,
    Json(request): Json<CreateReleaseMinuteRequest>,
) -> Result<(StatusCode, Json<Envelope<ReleaseMinute>>), ApiError> {
    let caller = authorize(&state, &headers, "release:manage").await?;
    let minute = service::create_minute(
        &state.pool,
        &caller,
        &release_id,
        MinuteInput {
            kind: request.kind,
            title: request.title,
            content: request.content,
            outcome: request.outcome,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(ReleaseMinute::from(minute)),
    ))
}
