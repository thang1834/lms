//! HTTP handlers for feature flags, A/B
//! assignment and the status page (phase 9,
//! feature 81): managers roll flags out per center
//! and record status incidents, readers evaluate a
//! flag for a subject and read the overall status.
//! The service layer owns validation, the lifecycle
//! and the bucket assignment; these handlers
//! authenticate, check the permission plus a matrix
//! role and center scope, and map DTOs.
//!
//! RBAC: `feature_flags:read` for `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER` and `CLASS_COORDINATOR`;
//! `feature_flags:manage` for `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER`. Audit rows carry key,
//! status, severity and percentages only -- never
//! flag descriptions, incident text or evaluated
//! subject ids.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::feature_flags::repository::{FlagRow, IncidentRow, SummaryRow};
use crate::modules::feature_flags::service::{
    self, Caller, Evaluation, FlagInput, FlagListQuery, IncidentInput, IncidentListQuery,
};

/// Roles that may read or manage flags and
/// incidents; the service narrows writes to the
/// manager roles.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create or replace one feature flag. The key is
/// required at creation and ignored on update,
/// where it can never change.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FlagRequest {
    /// Immutable lowercase slug, unique among live
    /// flags of the center.
    pub flag_key: Option<String>,
    pub name: String,
    pub description: Option<String>,
    /// Whole percent of subjects enabled once the
    /// flag is active, 0-100 (default 0).
    pub rollout_percent: Option<i32>,
    /// Whole percent of enabled subjects assigned
    /// to treatment, 0-100 (default 50).
    pub treatment_percent: Option<i32>,
}

/// One feature flag.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FeatureFlag {
    pub id: String,
    pub flag_key: String,
    pub name: String,
    pub description: Option<String>,
    /// `draft`, `active`, `paused` or `archived`.
    pub status: String,
    pub rollout_percent: i32,
    pub treatment_percent: i32,
    pub created_by_name: Option<String>,
    pub activated_at: Option<String>,
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<FlagRow> for FeatureFlag {
    fn from(row: FlagRow) -> Self {
        Self {
            id: row.id,
            flag_key: row.flag_key,
            name: row.name,
            description: row.description,
            status: row.status,
            rollout_percent: row.rollout_percent,
            treatment_percent: row.treatment_percent,
            created_by_name: row.created_by_name,
            activated_at: row.activated_at,
            archived_at: row.archived_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListFlagsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub search: Option<String>,
}

/// Evaluate one flag for one subject.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EvaluateFlagRequest {
    pub flag_key: String,
    /// Stable subject identifier used for the
    /// bucket hash only; it is never stored.
    pub subject_id: String,
}

/// The evaluated assignment of one subject.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FlagEvaluation {
    pub flag_key: String,
    pub status: String,
    pub enabled: bool,
    /// `off`, `control` or `treatment`.
    pub variant: String,
    pub rollout_percent: i32,
    pub treatment_percent: i32,
    /// Deterministic rollout bucket, 0-9999 basis
    /// points.
    pub bucket_basis_points: i32,
    /// Independent variant bucket, 0-9999 basis
    /// points.
    pub variant_bucket_basis_points: i32,
}

impl From<(FlagRow, Evaluation)> for FlagEvaluation {
    fn from((flag, evaluation): (FlagRow, Evaluation)) -> Self {
        Self {
            flag_key: flag.flag_key,
            status: flag.status,
            enabled: evaluation.enabled,
            variant: evaluation.variant.to_string(),
            rollout_percent: flag.rollout_percent,
            treatment_percent: flag.treatment_percent,
            bucket_basis_points: evaluation.bucket_basis_points,
            variant_bucket_basis_points: evaluation.variant_bucket_basis_points,
        }
    }
}

/// Flag and incident counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FeatureFlagSummary {
    pub flags_total: i64,
    pub flags_draft: i64,
    pub flags_active: i64,
    pub flags_paused: i64,
    pub flags_archived: i64,
    pub incidents_open: i64,
    pub incidents_open_minor: i64,
    pub incidents_open_major: i64,
    pub incidents_open_critical: i64,
    pub incidents_resolved: i64,
    pub latest_incident_at: Option<String>,
}

impl From<SummaryRow> for FeatureFlagSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            flags_total: row.flags_total,
            flags_draft: row.flags_draft,
            flags_active: row.flags_active,
            flags_paused: row.flags_paused,
            flags_archived: row.flags_archived,
            incidents_open: row.incidents_open,
            incidents_open_minor: row.incidents_open_minor,
            incidents_open_major: row.incidents_open_major,
            incidents_open_critical: row.incidents_open_critical,
            incidents_resolved: row.incidents_resolved,
            latest_incident_at: row.latest_incident_at,
        }
    }
}

/// The status page of the caller's center: the
/// overall state plus the counts behind it.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct StatusPage {
    /// `operational`, `degraded` or `outage`.
    pub overall_status: String,
    #[serde(flatten)]
    pub summary: FeatureFlagSummary,
}

/// Open one status incident.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateIncidentRequest {
    pub title: String,
    pub message: Option<String>,
    /// `minor` (default), `major` or `critical`.
    pub severity: Option<String>,
    /// `investigating` (default), `identified` or
    /// `monitoring`.
    pub status: Option<String>,
}

/// Move one status incident to a new status.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct IncidentStatusRequest {
    /// `investigating`, `identified`, `monitoring`
    /// or `resolved`.
    pub status: String,
}

/// One status incident.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct StatusIncident {
    pub id: String,
    pub title: String,
    pub message: Option<String>,
    /// `minor`, `major` or `critical`.
    pub severity: String,
    /// `investigating`, `identified`, `monitoring`
    /// or `resolved`.
    pub status: String,
    pub created_by_name: Option<String>,
    pub started_at: String,
    pub resolved_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<IncidentRow> for StatusIncident {
    fn from(row: IncidentRow) -> Self {
        Self {
            id: row.id,
            title: row.title,
            message: row.message,
            severity: row.severity,
            status: row.status,
            created_by_name: row.created_by_name,
            started_at: row.started_at,
            resolved_at: row.resolved_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListIncidentsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub severity: Option<String>,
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
        .any(|role| READER_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        user_id: authorized.user_id().to_string(),
        center_id,
        roles,
    })
}

fn flag_input(request: FlagRequest) -> FlagInput {
    FlagInput {
        flag_key: request.flag_key,
        name: request.name,
        description: request.description,
        rollout_percent: request.rollout_percent,
        treatment_percent: request.treatment_percent,
    }
}

// ---------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/feature-flags` — flag list.
#[utoipa::path(
    get,
    path = "/api/v1/feature-flags",
    tag = "feature-flags",
    description = "List feature flags of the caller's center (feature 81), active first then by key, optionally filtered by status and a key/name search. Requires permission feature_flags:read.",
    params(ListFlagsQuery),
    responses((status = 200, description = "Feature flag page", body = Envelope<Vec<FeatureFlag>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_flags(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListFlagsQuery>,
) -> Result<Json<Envelope<Vec<FeatureFlag>>>, ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (flags, total) = service::list_flags(
        &state.pool,
        &caller,
        FlagListQuery {
            status: query.status.as_deref(),
            search: query.search.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        flags.into_iter().map(FeatureFlag::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/feature-flags` — create a draft.
#[utoipa::path(
    post,
    path = "/api/v1/feature-flags",
    tag = "feature-flags",
    description = "Create a draft feature flag with an immutable lowercase key, a rollout percentage and a treatment share for A/B assignment. A live flag with the same key in the center answers 409 FEATURE_FLAG_KEY_ALREADY_EXISTS. Requires permission feature_flags:manage.",
    request_body = FlagRequest,
    responses((status = 201, description = "Created draft feature flag", body = Envelope<FeatureFlag>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_flag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<FlagRequest>,
) -> Result<(StatusCode, Json<Envelope<FeatureFlag>>), ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:manage").await?;
    let flag = service::create_flag(&state.pool, &caller, flag_input(request)).await?;
    Ok((StatusCode::CREATED, Envelope::ok(FeatureFlag::from(flag))))
}

/// `GET /api/v1/feature-flags/summary` — counts.
#[utoipa::path(
    get,
    path = "/api/v1/feature-flags/summary",
    tag = "feature-flags",
    description = "Count feature flags by status and status incidents by open severity for the caller's center. Requires permission feature_flags:read.",
    responses((status = 200, description = "Feature flag and incident summary", body = Envelope<FeatureFlagSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn flag_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<FeatureFlagSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(FeatureFlagSummary::from(summary)))
}

/// `POST /api/v1/feature-flags/evaluate` — assign.
#[utoipa::path(
    post,
    path = "/api/v1/feature-flags/evaluate",
    tag = "feature-flags",
    description = "Evaluate one flag of the caller's center for one subject: deterministic bucket assignment decides enabled and the control/treatment variant, only an active flag can enable anyone, and the subject id is hashed but never stored or audited. An unknown key answers FEATURE_FLAG_NOT_FOUND. Requires permission feature_flags:read.",
    request_body = EvaluateFlagRequest,
    responses((status = 200, description = "Evaluated assignment", body = Envelope<FlagEvaluation>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn evaluate_flag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<EvaluateFlagRequest>,
) -> Result<Json<Envelope<FlagEvaluation>>, ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:read").await?;
    let evaluated =
        service::evaluate_flag(&state.pool, &caller, &request.flag_key, &request.subject_id)
            .await?;
    Ok(Envelope::ok(FlagEvaluation::from(evaluated)))
}

/// `GET /api/v1/feature-flags/{id}` — one flag.
#[utoipa::path(
    get,
    path = "/api/v1/feature-flags/{id}",
    tag = "feature-flags",
    description = "Get one feature flag of the caller's center; another center's flag answers FEATURE_FLAG_NOT_FOUND. Requires permission feature_flags:read.",
    params(("id" = String, Path, description = "Feature flag id")),
    responses((status = 200, description = "Feature flag", body = Envelope<FeatureFlag>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_flag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(flag_id): Path<String>,
) -> Result<Json<Envelope<FeatureFlag>>, ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:read").await?;
    let flag = service::get_flag(&state.pool, &caller, &flag_id).await?;
    Ok(Envelope::ok(FeatureFlag::from(flag)))
}

/// `PUT /api/v1/feature-flags/{id}` — replace.
#[utoipa::path(
    put,
    path = "/api/v1/feature-flags/{id}",
    tag = "feature-flags",
    description = "Replace the editable fields of a feature flag (name, description, rollout and treatment percentages); the key never changes and an archived flag answers 422 FEATURE_FLAG_INVALID_TRANSITION. Requires permission feature_flags:manage.",
    params(("id" = String, Path, description = "Feature flag id")),
    request_body = FlagRequest,
    responses((status = 200, description = "Updated feature flag", body = Envelope<FeatureFlag>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_flag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(flag_id): Path<String>,
    Json(request): Json<FlagRequest>,
) -> Result<Json<Envelope<FeatureFlag>>, ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:manage").await?;
    let flag = service::update_flag(&state.pool, &caller, &flag_id, flag_input(request)).await?;
    Ok(Envelope::ok(FeatureFlag::from(flag)))
}

/// `DELETE /api/v1/feature-flags/{id}` — remove.
#[utoipa::path(
    delete,
    path = "/api/v1/feature-flags/{id}",
    tag = "feature-flags",
    description = "Soft-delete a draft or archived feature flag, freeing its key; an active or paused flag answers 422 FEATURE_FLAG_INVALID_TRANSITION. Requires permission feature_flags:manage.",
    params(("id" = String, Path, description = "Feature flag id")),
    responses((status = 200, description = "Deleted feature flag", body = Envelope<FeatureFlag>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_flag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(flag_id): Path<String>,
) -> Result<Json<Envelope<FeatureFlag>>, ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:manage").await?;
    let flag = service::get_flag(&state.pool, &caller, &flag_id).await?;
    service::delete_flag(&state.pool, &caller, &flag_id).await?;
    Ok(Envelope::ok(FeatureFlag::from(flag)))
}

/// `POST /api/v1/feature-flags/{id}/activate`.
#[utoipa::path(
    post,
    path = "/api/v1/feature-flags/{id}/activate",
    tag = "feature-flags",
    description = "Activate a draft or paused feature flag so its rollout percentage applies to evaluations. Requires permission feature_flags:manage.",
    params(("id" = String, Path, description = "Feature flag id")),
    responses((status = 200, description = "Activated feature flag", body = Envelope<FeatureFlag>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn activate_flag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(flag_id): Path<String>,
) -> Result<Json<Envelope<FeatureFlag>>, ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:manage").await?;
    let flag = service::activate_flag(&state.pool, &caller, &flag_id).await?;
    Ok(Envelope::ok(FeatureFlag::from(flag)))
}

/// `POST /api/v1/feature-flags/{id}/pause`.
#[utoipa::path(
    post,
    path = "/api/v1/feature-flags/{id}/pause",
    tag = "feature-flags",
    description = "Pause an active feature flag; evaluations answer off for everyone until it is activated again. Requires permission feature_flags:manage.",
    params(("id" = String, Path, description = "Feature flag id")),
    responses((status = 200, description = "Paused feature flag", body = Envelope<FeatureFlag>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn pause_flag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(flag_id): Path<String>,
) -> Result<Json<Envelope<FeatureFlag>>, ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:manage").await?;
    let flag = service::pause_flag(&state.pool, &caller, &flag_id).await?;
    Ok(Envelope::ok(FeatureFlag::from(flag)))
}

/// `POST /api/v1/feature-flags/{id}/archive`.
#[utoipa::path(
    post,
    path = "/api/v1/feature-flags/{id}/archive",
    tag = "feature-flags",
    description = "Archive a draft or paused feature flag; archived is final and locked for edits, and an active flag must be paused first. Requires permission feature_flags:manage.",
    params(("id" = String, Path, description = "Feature flag id")),
    responses((status = 200, description = "Archived feature flag", body = Envelope<FeatureFlag>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn archive_flag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(flag_id): Path<String>,
) -> Result<Json<Envelope<FeatureFlag>>, ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:manage").await?;
    let flag = service::archive_flag(&state.pool, &caller, &flag_id).await?;
    Ok(Envelope::ok(FeatureFlag::from(flag)))
}

/// `GET /api/v1/status-incidents` — incident list.
#[utoipa::path(
    get,
    path = "/api/v1/status-incidents",
    tag = "feature-flags",
    description = "List status incidents of the caller's center, open first then newest, optionally filtered by status and severity. Requires permission feature_flags:read.",
    params(ListIncidentsQuery),
    responses((status = 200, description = "Status incident page", body = Envelope<Vec<StatusIncident>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_incidents(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListIncidentsQuery>,
) -> Result<Json<Envelope<Vec<StatusIncident>>>, ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (incidents, total) = service::list_incidents(
        &state.pool,
        &caller,
        IncidentListQuery {
            status: query.status.as_deref(),
            severity: query.severity.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        incidents.into_iter().map(StatusIncident::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/status-incidents` — open one.
#[utoipa::path(
    post,
    path = "/api/v1/status-incidents",
    tag = "feature-flags",
    description = "Open a status incident of the caller's center with a severity and an initial investigating, identified or monitoring status; open incidents drive the overall status-page state. Requires permission feature_flags:manage.",
    request_body = CreateIncidentRequest,
    responses((status = 201, description = "Created status incident", body = Envelope<StatusIncident>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_incident(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateIncidentRequest>,
) -> Result<(StatusCode, Json<Envelope<StatusIncident>>), ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:manage").await?;
    let incident = service::create_incident(
        &state.pool,
        &caller,
        IncidentInput {
            title: request.title,
            message: request.message,
            severity: request.severity,
            status: request.status,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(StatusIncident::from(incident)),
    ))
}

/// `POST /api/v1/status-incidents/{id}/status`.
#[utoipa::path(
    post,
    path = "/api/v1/status-incidents/{id}/status",
    tag = "feature-flags",
    description = "Move an open status incident to investigating, identified, monitoring or resolved; a resolved incident is final and kept as history. Requires permission feature_flags:manage.",
    params(("id" = String, Path, description = "Status incident id")),
    request_body = IncidentStatusRequest,
    responses((status = 200, description = "Updated status incident", body = Envelope<StatusIncident>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn set_incident_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(incident_id): Path<String>,
    Json(request): Json<IncidentStatusRequest>,
) -> Result<Json<Envelope<StatusIncident>>, ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:manage").await?;
    let incident =
        service::set_incident_status(&state.pool, &caller, &incident_id, &request.status).await?;
    Ok(Envelope::ok(StatusIncident::from(incident)))
}

/// `GET /api/v1/status-page` — overall state.
#[utoipa::path(
    get,
    path = "/api/v1/status-page",
    tag = "feature-flags",
    description = "Read the status page of the caller's center: outage with an open critical incident, degraded with any other open incident, operational otherwise, with the flag and incident counts behind it. The status page stays behind the staff permission in this slice. Requires permission feature_flags:read.",
    responses((status = 200, description = "Status page", body = Envelope<StatusPage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn status_page(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<StatusPage>>, ApiError> {
    let caller = authorize(&state, &headers, "feature_flags:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    let overall_status = service::overall_status(&summary).to_string();
    Ok(Envelope::ok(StatusPage {
        overall_status,
        summary: FeatureFlagSummary::from(summary),
    }))
}
