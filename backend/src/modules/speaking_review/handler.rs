//! HTTP handlers for the speaking grading /
//! AI review registry (feature 63): staff
//! register speaking rubrics with criteria,
//! grade sessions criterion by criterion and
//! move them through submit, review, return
//! and cancel; coordinators read. The service
//! layer owns validation and the lifecycle;
//! these handlers authenticate, check the
//! permission plus a matrix role and center
//! scope, and map DTOs.
//!
//! RBAC: `speaking_review:read` for
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER`,
//! `CLASS_COORDINATOR`, `TEACHER` and
//! `EXAMINER`; `speaking_review:manage` for
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER`,
//! `TEACHER` and `EXAMINER`. The registry
//! performs no speech recognition, calls no
//! external AI provider and stores no audio
//! file; only the recording reference and its
//! SHA-256 hash are registered. Audit rows
//! carry statuses and counts only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::speaking_review::repository::{
    CriterionRow, RubricRow, ScoreRow, SessionRow, SummaryRow,
};
use crate::modules::speaking_review::service::{
    self, Caller, CriterionInput, ReturnInput, ReviewInput, RubricInput, ScoreInput, SessionInput,
};

/// Roles that may read the registry; the
/// service narrows management writes to
/// `SUPER_ADMIN`, `ACADEMIC_MANAGER`,
/// `TEACHER` and `EXAMINER`.
const READER_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "EXAMINER",
];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One speaking rubric with its criterion
/// rollups.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeakingRubric {
    pub id: String,
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    /// `en`, `vi`, `zh`, `ja`, `ko` or `other`.
    pub language_code: String,
    /// `draft`, `active` or `disabled`.
    pub status: String,
    pub criteria_total: i64,
    pub max_total_score: i64,
    pub sessions_total: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<RubricRow> for SpeakingRubric {
    fn from(row: RubricRow) -> Self {
        Self {
            id: row.id,
            code: row.code,
            title: row.title,
            description: row.description,
            language_code: row.language_code,
            status: row.status,
            criteria_total: row.criteria_total,
            max_total_score: row.max_total_score,
            sessions_total: row.sessions_total,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one draft speaking rubric.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeakingRubricRequest {
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    pub language_code: Option<String>,
}

impl From<SpeakingRubricRequest> for RubricInput {
    fn from(request: SpeakingRubricRequest) -> Self {
        Self {
            code: request.code,
            title: request.title,
            description: request.description,
            language_code: request.language_code,
        }
    }
}

/// One criterion of a speaking rubric.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeakingCriterion {
    pub id: String,
    pub rubric_id: String,
    pub rubric_code: Option<String>,
    pub rubric_title: Option<String>,
    pub rubric_status: Option<String>,
    pub name: String,
    pub description: Option<String>,
    /// Maximum integer score, 1-100.
    pub max_score: i32,
    /// Display order inside the rubric, 1-50.
    pub sort_order: i32,
    pub created_at: String,
    pub updated_at: String,
}

impl From<CriterionRow> for SpeakingCriterion {
    fn from(row: CriterionRow) -> Self {
        Self {
            id: row.id,
            rubric_id: row.rubric_id,
            rubric_code: row.rubric_code,
            rubric_title: row.rubric_title,
            rubric_status: row.rubric_status,
            name: row.name,
            description: row.description,
            max_score: row.max_score,
            sort_order: row.sort_order,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Add or replace one criterion of a draft
/// rubric.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeakingCriterionRequest {
    pub name: String,
    pub description: Option<String>,
    pub max_score: i32,
    pub sort_order: Option<i32>,
}

impl From<SpeakingCriterionRequest> for CriterionInput {
    fn from(request: SpeakingCriterionRequest) -> Self {
        Self {
            name: request.name,
            description: request.description,
            max_score: request.max_score,
            sort_order: request.sort_order,
        }
    }
}

/// One speaking grading session. Only the
/// recording reference and its SHA-256 hash are
/// registered, never the recording itself. The
/// total score is computed from the criterion
/// scores.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeakingSession {
    pub id: String,
    pub rubric_id: String,
    pub rubric_code: Option<String>,
    pub rubric_title: Option<String>,
    pub title: String,
    pub prompt_text: Option<String>,
    pub student_id: Option<String>,
    pub student_name: Option<String>,
    pub class_id: Option<String>,
    pub class_name: Option<String>,
    pub recording_reference: Option<String>,
    pub recording_hash_sha256: Option<String>,
    pub duration_seconds: Option<i32>,
    /// `draft`, `submitted`, `reviewed`,
    /// `returned` or `cancelled`.
    pub status: String,
    pub overall_comment: Option<String>,
    pub return_reason: Option<String>,
    pub criteria_total: i64,
    pub scores_total: i64,
    pub total_score: i64,
    pub max_total_score: i64,
    pub submitted_at: Option<String>,
    pub reviewed_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<SessionRow> for SpeakingSession {
    fn from(row: SessionRow) -> Self {
        Self {
            id: row.id,
            rubric_id: row.rubric_id,
            rubric_code: row.rubric_code,
            rubric_title: row.rubric_title,
            title: row.title,
            prompt_text: row.prompt_text,
            student_id: row.student_id,
            student_name: row.student_name,
            class_id: row.class_id,
            class_name: row.class_name,
            recording_reference: row.recording_reference,
            recording_hash_sha256: row.recording_hash_sha256,
            duration_seconds: row.duration_seconds,
            status: row.status,
            overall_comment: row.overall_comment,
            return_reason: row.return_reason,
            criteria_total: row.criteria_total,
            scores_total: row.scores_total,
            total_score: row.total_score,
            max_total_score: row.max_total_score,
            submitted_at: row.submitted_at,
            reviewed_at: row.reviewed_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one draft or returned
/// session. `recordingReference` and
/// `recordingHashSha256` must be stated
/// together; the recording itself is never
/// uploaded here. Student and class are
/// optional references by id. The rubric cannot
/// change after creation.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeakingSessionRequest {
    pub rubric_id: String,
    pub title: String,
    pub prompt_text: Option<String>,
    pub student_id: Option<String>,
    pub student_name: Option<String>,
    pub class_id: Option<String>,
    pub class_name: Option<String>,
    pub recording_reference: Option<String>,
    pub recording_hash_sha256: Option<String>,
    pub duration_seconds: Option<i32>,
}

impl From<SpeakingSessionRequest> for SessionInput {
    fn from(request: SpeakingSessionRequest) -> Self {
        Self {
            rubric_id: request.rubric_id,
            title: request.title,
            prompt_text: request.prompt_text,
            student_id: request.student_id,
            student_name: request.student_name,
            class_id: request.class_id,
            class_name: request.class_name,
            recording_reference: request.recording_reference,
            recording_hash_sha256: request.recording_hash_sha256,
            duration_seconds: request.duration_seconds,
        }
    }
}

/// One staff-recorded criterion score.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeakingScore {
    pub id: String,
    pub session_id: String,
    pub criterion_id: String,
    pub criterion_name: Option<String>,
    pub criterion_max_score: Option<i32>,
    pub criterion_sort_order: Option<i32>,
    pub session_status: Option<String>,
    pub score: i32,
    pub comment: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<ScoreRow> for SpeakingScore {
    fn from(row: ScoreRow) -> Self {
        Self {
            id: row.id,
            session_id: row.session_id,
            criterion_id: row.criterion_id,
            criterion_name: row.criterion_name,
            criterion_max_score: row.criterion_max_score,
            criterion_sort_order: row.criterion_sort_order,
            session_status: row.session_status,
            score: row.score,
            comment: row.comment,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Record or replace one criterion score; the
/// score must fit the criterion maximum.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeakingScoreRequest {
    pub score: i32,
    pub comment: Option<String>,
}

impl From<SpeakingScoreRequest> for ScoreInput {
    fn from(request: SpeakingScoreRequest) -> Self {
        Self {
            score: request.score,
            comment: request.comment,
        }
    }
}

/// Review one submitted session, optionally
/// recording the overall comment.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeakingReviewRequest {
    pub overall_comment: Option<String>,
}

impl From<SpeakingReviewRequest> for ReviewInput {
    fn from(request: SpeakingReviewRequest) -> Self {
        Self {
            overall_comment: request.overall_comment,
        }
    }
}

/// Return one submitted session for rework; the
/// reason is required.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeakingReturnRequest {
    pub return_reason: String,
}

impl From<SpeakingReturnRequest> for ReturnInput {
    fn from(request: SpeakingReturnRequest) -> Self {
        Self {
            return_reason: request.return_reason,
        }
    }
}

/// Registry counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeakingReviewSummary {
    pub rubrics_total: i64,
    pub rubrics_draft: i64,
    pub rubrics_active: i64,
    pub rubrics_disabled: i64,
    pub criteria_total: i64,
    pub sessions_total: i64,
    pub sessions_draft: i64,
    pub sessions_submitted: i64,
    pub sessions_reviewed: i64,
    pub sessions_returned: i64,
    pub sessions_cancelled: i64,
    pub scores_total: i64,
}

impl From<SummaryRow> for SpeakingReviewSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            rubrics_total: row.rubrics_total,
            rubrics_draft: row.rubrics_draft,
            rubrics_active: row.rubrics_active,
            rubrics_disabled: row.rubrics_disabled,
            criteria_total: row.criteria_total,
            sessions_total: row.sessions_total,
            sessions_draft: row.sessions_draft,
            sessions_submitted: row.sessions_submitted,
            sessions_reviewed: row.sessions_reviewed,
            sessions_returned: row.sessions_returned,
            sessions_cancelled: row.sessions_cancelled,
            scores_total: row.scores_total,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct RubricListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct CriterionListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct SessionListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub rubric_id: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ScoreListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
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
// ---------------------------------------------------------------------
// Rubrics
// ---------------------------------------------------------------------

/// `GET /api/v1/speaking-review/rubrics`.
#[utoipa::path(
    get,
    path = "/api/v1/speaking-review/rubrics",
    tag = "speaking-review",
    description = "List speaking rubrics, active first, optionally filtered by status. Requires permission speaking_review:read.",
    params(RubricListQuery),
    responses((status = 200, description = "Rubric page", body = Envelope<Vec<SpeakingRubric>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_rubrics(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<RubricListQuery>,
) -> Result<Json<Envelope<Vec<SpeakingRubric>>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (rubrics, total) = service::list_rubrics(
        &state.pool,
        &caller,
        query.status.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        rubrics.into_iter().map(SpeakingRubric::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/speaking-review/rubrics`.
#[utoipa::path(
    post,
    path = "/api/v1/speaking-review/rubrics",
    tag = "speaking-review",
    description = "Create one draft speaking rubric. A taken code answers 409 SPEAKING_RUBRIC_CODE_ALREADY_EXISTS. Requires permission speaking_review:manage.",
    request_body = SpeakingRubricRequest,
    responses((status = 201, description = "Created rubric", body = Envelope<SpeakingRubric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_rubric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SpeakingRubricRequest>,
) -> Result<(StatusCode, Json<Envelope<SpeakingRubric>>), ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let rubric = service::create_rubric(&state.pool, &caller, RubricInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(SpeakingRubric::from(rubric)),
    ))
}

/// `GET /api/v1/speaking-review/rubrics/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/speaking-review/rubrics/{id}",
    tag = "speaking-review",
    description = "Get one speaking rubric; another center rubric answers SPEAKING_RUBRIC_NOT_FOUND. Requires permission speaking_review:read.",
    params(("id" = String, Path, description = "Rubric id")),
    responses((status = 200, description = "Rubric", body = Envelope<SpeakingRubric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_rubric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(rubric_id): Path<String>,
) -> Result<Json<Envelope<SpeakingRubric>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:read").await?;
    let rubric = service::get_rubric(&state.pool, &caller, &rubric_id).await?;
    Ok(Envelope::ok(SpeakingRubric::from(rubric)))
}

/// `PUT /api/v1/speaking-review/rubrics/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/speaking-review/rubrics/{id}",
    tag = "speaking-review",
    description = "Replace one draft speaking rubric. An activated rubric is frozen and answers 422 SPEAKING_REVIEW_INVALID_TRANSITION. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Rubric id")),
    request_body = SpeakingRubricRequest,
    responses((status = 200, description = "Updated rubric", body = Envelope<SpeakingRubric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_rubric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(rubric_id): Path<String>,
    Json(request): Json<SpeakingRubricRequest>,
) -> Result<Json<Envelope<SpeakingRubric>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let rubric =
        service::update_rubric(&state.pool, &caller, &rubric_id, RubricInput::from(request))
            .await?;
    Ok(Envelope::ok(SpeakingRubric::from(rubric)))
}

/// `POST /api/v1/speaking-review/rubrics/{id}/activate`.
#[utoipa::path(
    post,
    path = "/api/v1/speaking-review/rubrics/{id}/activate",
    tag = "speaking-review",
    description = "Activate one draft or disabled rubric. It needs at least one criterion, otherwise 422 SPEAKING_RUBRIC_NOT_READY. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Rubric id")),
    responses((status = 200, description = "Updated rubric", body = Envelope<SpeakingRubric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn activate_rubric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(rubric_id): Path<String>,
) -> Result<Json<Envelope<SpeakingRubric>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let rubric = service::activate_rubric(&state.pool, &caller, &rubric_id).await?;
    Ok(Envelope::ok(SpeakingRubric::from(rubric)))
}

/// `POST /api/v1/speaking-review/rubrics/{id}/disable`.
#[utoipa::path(
    post,
    path = "/api/v1/speaking-review/rubrics/{id}/disable",
    tag = "speaking-review",
    description = "Disable one active rubric; sessions already graded against it stay as history. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Rubric id")),
    responses((status = 200, description = "Updated rubric", body = Envelope<SpeakingRubric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn disable_rubric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(rubric_id): Path<String>,
) -> Result<Json<Envelope<SpeakingRubric>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let rubric = service::disable_rubric(&state.pool, &caller, &rubric_id).await?;
    Ok(Envelope::ok(SpeakingRubric::from(rubric)))
}

/// `DELETE /api/v1/speaking-review/rubrics/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/speaking-review/rubrics/{id}",
    tag = "speaking-review",
    description = "Soft-delete one draft or disabled rubric; an active rubric stays. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Rubric id")),
    responses((status = 200, description = "Deleted rubric", body = Envelope<SpeakingRubric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_rubric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(rubric_id): Path<String>,
) -> Result<Json<Envelope<SpeakingRubric>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let rubric = service::delete_rubric(&state.pool, &caller, &rubric_id).await?;
    Ok(Envelope::ok(SpeakingRubric::from(rubric)))
}

// ---------------------------------------------------------------------
// Criteria
// ---------------------------------------------------------------------

/// `GET /api/v1/speaking-review/rubrics/{id}/criteria`.
#[utoipa::path(
    get,
    path = "/api/v1/speaking-review/rubrics/{id}/criteria",
    tag = "speaking-review",
    description = "List criteria of one rubric in sort order. Requires permission speaking_review:read.",
    params(("id" = String, Path, description = "Rubric id"), CriterionListQuery),
    responses((status = 200, description = "Criterion page", body = Envelope<Vec<SpeakingCriterion>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_criteria(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(rubric_id): Path<String>,
    Query(query): Query<CriterionListQuery>,
) -> Result<Json<Envelope<Vec<SpeakingCriterion>>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (criteria, total) = service::list_criteria(
        &state.pool,
        &caller,
        &rubric_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        criteria.into_iter().map(SpeakingCriterion::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/speaking-review/rubrics/{id}/criteria`.
#[utoipa::path(
    post,
    path = "/api/v1/speaking-review/rubrics/{id}/criteria",
    tag = "speaking-review",
    description = "Add one criterion to a draft rubric. A taken sort order answers 409 SPEAKING_CRITERION_ORDER_ALREADY_EXISTS. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Rubric id")),
    request_body = SpeakingCriterionRequest,
    responses((status = 201, description = "Created criterion", body = Envelope<SpeakingCriterion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_criterion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(rubric_id): Path<String>,
    Json(request): Json<SpeakingCriterionRequest>,
) -> Result<(StatusCode, Json<Envelope<SpeakingCriterion>>), ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let criterion = service::create_criterion(
        &state.pool,
        &caller,
        &rubric_id,
        CriterionInput::from(request),
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(SpeakingCriterion::from(criterion)),
    ))
}

/// `PUT /api/v1/speaking-review/criteria/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/speaking-review/criteria/{id}",
    tag = "speaking-review",
    description = "Replace one criterion of a draft rubric. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Criterion id")),
    request_body = SpeakingCriterionRequest,
    responses((status = 200, description = "Updated criterion", body = Envelope<SpeakingCriterion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_criterion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(criterion_id): Path<String>,
    Json(request): Json<SpeakingCriterionRequest>,
) -> Result<Json<Envelope<SpeakingCriterion>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let criterion = service::update_criterion(
        &state.pool,
        &caller,
        &criterion_id,
        CriterionInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(SpeakingCriterion::from(criterion)))
}

/// `DELETE /api/v1/speaking-review/criteria/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/speaking-review/criteria/{id}",
    tag = "speaking-review",
    description = "Soft-delete one criterion of a draft rubric. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Criterion id")),
    responses((status = 200, description = "Deleted criterion", body = Envelope<SpeakingCriterion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_criterion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(criterion_id): Path<String>,
) -> Result<Json<Envelope<SpeakingCriterion>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let criterion = service::delete_criterion(&state.pool, &caller, &criterion_id).await?;
    Ok(Envelope::ok(SpeakingCriterion::from(criterion)))
}

// ---------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------

/// `GET /api/v1/speaking-review/sessions`.
#[utoipa::path(
    get,
    path = "/api/v1/speaking-review/sessions",
    tag = "speaking-review",
    description = "List speaking grading sessions, submitted first then returned, optionally filtered by status and rubric. Requires permission speaking_review:read.",
    params(SessionListQuery),
    responses((status = 200, description = "Session page", body = Envelope<Vec<SpeakingSession>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SessionListQuery>,
) -> Result<Json<Envelope<Vec<SpeakingSession>>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (sessions, total) = service::list_sessions(
        &state.pool,
        &caller,
        query.status.as_deref(),
        query.rubric_id.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        sessions.into_iter().map(SpeakingSession::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/speaking-review/sessions`.
#[utoipa::path(
    post,
    path = "/api/v1/speaking-review/sessions",
    tag = "speaking-review",
    description = "Create one draft grading session against an active rubric, otherwise 422 SPEAKING_RUBRIC_NOT_ACTIVE. Only the recording reference and its SHA-256 hash are registered, never the recording itself. Requires permission speaking_review:manage.",
    request_body = SpeakingSessionRequest,
    responses((status = 201, description = "Created session", body = Envelope<SpeakingSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SpeakingSessionRequest>,
) -> Result<(StatusCode, Json<Envelope<SpeakingSession>>), ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let session =
        service::create_session(&state.pool, &caller, SessionInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(SpeakingSession::from(session)),
    ))
}

/// `GET /api/v1/speaking-review/sessions/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/speaking-review/sessions/{id}",
    tag = "speaking-review",
    description = "Get one grading session; another center session answers SPEAKING_SESSION_NOT_FOUND. Requires permission speaking_review:read.",
    params(("id" = String, Path, description = "Session id")),
    responses((status = 200, description = "Session", body = Envelope<SpeakingSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Json<Envelope<SpeakingSession>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:read").await?;
    let session = service::get_session(&state.pool, &caller, &session_id).await?;
    Ok(Envelope::ok(SpeakingSession::from(session)))
}

/// `PUT /api/v1/speaking-review/sessions/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/speaking-review/sessions/{id}",
    tag = "speaking-review",
    description = "Replace one draft or returned session. The rubric cannot change; a submitted or reviewed session is frozen. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Session id")),
    request_body = SpeakingSessionRequest,
    responses((status = 200, description = "Updated session", body = Envelope<SpeakingSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(request): Json<SpeakingSessionRequest>,
) -> Result<Json<Envelope<SpeakingSession>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let session = service::update_session(
        &state.pool,
        &caller,
        &session_id,
        SessionInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(SpeakingSession::from(session)))
}

/// `POST /api/v1/speaking-review/sessions/{id}/submit`.
#[utoipa::path(
    post,
    path = "/api/v1/speaking-review/sessions/{id}/submit",
    tag = "speaking-review",
    description = "Submit one draft or returned session for review. Every criterion must carry a score, otherwise 422 SPEAKING_SESSION_NOT_READY. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Session id")),
    responses((status = 200, description = "Updated session", body = Envelope<SpeakingSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn submit_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Json<Envelope<SpeakingSession>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let session = service::submit_session(&state.pool, &caller, &session_id).await?;
    Ok(Envelope::ok(SpeakingSession::from(session)))
}

/// `POST /api/v1/speaking-review/sessions/{id}/review`.
#[utoipa::path(
    post,
    path = "/api/v1/speaking-review/sessions/{id}/review",
    tag = "speaking-review",
    description = "Review one submitted session, optionally recording the overall comment. No speech recognition or external AI provider is called. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Session id")),
    request_body = SpeakingReviewRequest,
    responses((status = 200, description = "Updated session", body = Envelope<SpeakingSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn review_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(request): Json<SpeakingReviewRequest>,
) -> Result<Json<Envelope<SpeakingSession>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let session = service::review_session(
        &state.pool,
        &caller,
        &session_id,
        ReviewInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(SpeakingSession::from(session)))
}

/// `POST /api/v1/speaking-review/sessions/{id}/return`.
#[utoipa::path(
    post,
    path = "/api/v1/speaking-review/sessions/{id}/return",
    tag = "speaking-review",
    description = "Return one submitted session for rework with the required reason. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Session id")),
    request_body = SpeakingReturnRequest,
    responses((status = 200, description = "Updated session", body = Envelope<SpeakingSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn return_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(request): Json<SpeakingReturnRequest>,
) -> Result<Json<Envelope<SpeakingSession>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let session = service::return_session(
        &state.pool,
        &caller,
        &session_id,
        ReturnInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(SpeakingSession::from(session)))
}

/// `POST /api/v1/speaking-review/sessions/{id}/cancel`.
#[utoipa::path(
    post,
    path = "/api/v1/speaking-review/sessions/{id}/cancel",
    tag = "speaking-review",
    description = "Cancel one draft, submitted or returned session; a reviewed session is history. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Session id")),
    responses((status = 200, description = "Updated session", body = Envelope<SpeakingSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Json<Envelope<SpeakingSession>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let session = service::cancel_session(&state.pool, &caller, &session_id).await?;
    Ok(Envelope::ok(SpeakingSession::from(session)))
}

/// `DELETE /api/v1/speaking-review/sessions/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/speaking-review/sessions/{id}",
    tag = "speaking-review",
    description = "Soft-delete one draft or cancelled session. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Session id")),
    responses((status = 200, description = "Deleted session", body = Envelope<SpeakingSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Json<Envelope<SpeakingSession>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let session = service::delete_session(&state.pool, &caller, &session_id).await?;
    Ok(Envelope::ok(SpeakingSession::from(session)))
}

// ---------------------------------------------------------------------
// Scores
// ---------------------------------------------------------------------

/// `GET /api/v1/speaking-review/sessions/{id}/scores`.
#[utoipa::path(
    get,
    path = "/api/v1/speaking-review/sessions/{id}/scores",
    tag = "speaking-review",
    description = "List criterion scores of one session in criterion order. Requires permission speaking_review:read.",
    params(("id" = String, Path, description = "Session id"), ScoreListQuery),
    responses((status = 200, description = "Score page", body = Envelope<Vec<SpeakingScore>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_scores(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Query(query): Query<ScoreListQuery>,
) -> Result<Json<Envelope<Vec<SpeakingScore>>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (scores, total) = service::list_scores(
        &state.pool,
        &caller,
        &session_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        scores.into_iter().map(SpeakingScore::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `PUT /api/v1/speaking-review/sessions/{id}/scores/{criterionId}`.
#[utoipa::path(
    put,
    path = "/api/v1/speaking-review/sessions/{id}/scores/{criterionId}",
    tag = "speaking-review",
    description = "Record or replace the score of one criterion of a draft or returned session. A score above the criterion maximum answers 422 SPEAKING_SCORE_OUT_OF_RANGE. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Session id"), ("criterionId" = String, Path, description = "Criterion id")),
    request_body = SpeakingScoreRequest,
    responses((status = 200, description = "Recorded score", body = Envelope<SpeakingScore>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn upsert_score(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((session_id, criterion_id)): Path<(String, String)>,
    Json(request): Json<SpeakingScoreRequest>,
) -> Result<Json<Envelope<SpeakingScore>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let score = service::upsert_score(
        &state.pool,
        &caller,
        &session_id,
        &criterion_id,
        ScoreInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(SpeakingScore::from(score)))
}

/// `DELETE /api/v1/speaking-review/scores/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/speaking-review/scores/{id}",
    tag = "speaking-review",
    description = "Soft-delete one criterion score of a draft or returned session. Requires permission speaking_review:manage.",
    params(("id" = String, Path, description = "Score id")),
    responses((status = 200, description = "Deleted score", body = Envelope<SpeakingScore>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_score(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(score_id): Path<String>,
) -> Result<Json<Envelope<SpeakingScore>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:manage").await?;
    let score = service::delete_score(&state.pool, &caller, &score_id).await?;
    Ok(Envelope::ok(SpeakingScore::from(score)))
}

/// `GET /api/v1/speaking-review/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/speaking-review/summary",
    tag = "speaking-review",
    description = "Registry counts for the summary cards. Requires permission speaking_review:read.",
    responses((status = 200, description = "Speaking review summary", body = Envelope<SpeakingReviewSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn speaking_review_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<SpeakingReviewSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "speaking_review:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(SpeakingReviewSummary::from(summary)))
}
