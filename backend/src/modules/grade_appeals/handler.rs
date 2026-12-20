//! HTTP handlers for grade appeals (phase 7,
//! feature 44): a student appeals one published
//! assignment grade or submitted quiz attempt score, and
//! the class teacher, an examiner assigned to the
//! assignment, or a center manager decides by adjusting
//! the real score or upholding it. The service layer
//! owns the window, scope and transaction rules; these
//! handlers authenticate, check the permission plus a
//! matrix role and center scope, and map DTOs.
//!
//! RBAC: `grade-appeals:create` STUDENT (own grades,
//! withdraw own pending); `grade-appeals:read`
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER`/`CLASS_COORDINATOR`
//! center-wide, TEACHER class appeals, EXAMINER assigned
//! assignment appeals, STUDENT own, PARENT linked
//! children; `grade-appeals:decide`
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER`/`TEACHER`/`EXAMINER` with
//! the same narrowing and a self-review ban. Audit rows
//! carry target type and status only -- never the appeal
//! or decision reason.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::grade_appeals::repository::{AppealRow, EligibleTargetRow};
use crate::modules::grade_appeals::service::{self, Caller};

/// Roles that may file and withdraw appeals.
const CREATOR_ROLES: [&str; 1] = ["STUDENT"];
/// Roles that may read appeals in their scope.
const READER_ROLES: [&str; 7] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "EXAMINER",
    "STUDENT",
    "PARENT",
];
/// Roles that may decide appeals in their scope.
const DECIDER_ROLES: [&str; 4] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "TEACHER", "EXAMINER"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// File one grade appeal for a published grade.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateGradeAppealRequest {
    /// `assignment_submission` or `quiz_attempt`.
    pub target_type: String,
    /// Submission or attempt id of the caller's own grade.
    pub target_id: String,
    /// Why the grade should be reviewed, 1-2000 characters.
    pub reason: String,
}

/// Decide one pending grade appeal.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecideGradeAppealRequest {
    /// `adjusted` (new score) or `upheld` (keep score).
    pub decision: String,
    /// Required for `adjusted`, inside the grade scale
    /// and different from the current score.
    pub new_score: Option<f64>,
    /// Why the decision was made, 1-2000 characters.
    pub decision_reason: String,
}

/// One grade appeal with target and decision context.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GradeAppeal {
    pub id: String,
    /// `assignment_submission` or `quiz_attempt`.
    pub target_type: String,
    pub target_id: String,
    pub target_title: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub student_id: String,
    pub student_name: String,
    pub reason: String,
    /// `pending`, `adjusted`, `upheld` or `withdrawn`.
    pub status: String,
    /// Score at filing time.
    pub original_score: f64,
    pub max_score: f64,
    /// Live score of the target right now.
    pub current_score: Option<f64>,
    /// Score set by an `adjusted` decision.
    pub decided_score: Option<f64>,
    pub decision_reason: Option<String>,
    pub decided_by_name: Option<String>,
    pub decided_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListGradeAppealsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `pending`, `adjusted`, `upheld` or `withdrawn`.
    pub status: Option<String>,
    /// `assignment_submission` or `quiz_attempt`.
    pub target_type: Option<String>,
}

/// One of the caller's grades still inside the appeal
/// window, for the filing form.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EligibleGradeAppealTarget {
    /// `assignment_submission` or `quiz_attempt`.
    pub target_type: String,
    pub target_id: String,
    pub target_title: String,
    pub class_code: String,
    pub class_name: String,
    pub score: f64,
    pub max_score: f64,
    /// When the grade became visible to the student.
    pub published_at: String,
    /// Last instant an appeal may be filed.
    pub appeal_deadline_at: String,
    /// An open appeal already exists for this grade.
    pub has_pending_appeal: bool,
}

impl From<AppealRow> for GradeAppeal {
    fn from(row: AppealRow) -> Self {
        Self {
            id: row.id,
            target_type: row.target_type,
            target_id: row.target_id,
            target_title: row.target_title,
            class_id: row.class_id,
            class_code: row.class_code,
            class_name: row.class_name,
            student_id: row.student_id,
            student_name: row.student_name,
            reason: row.reason,
            status: row.status,
            original_score: row.original_score,
            max_score: row.max_score,
            current_score: row.current_score,
            decided_score: row.decided_score,
            decision_reason: row.decision_reason,
            decided_by_name: row.decided_by_name,
            decided_at: row.decided_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

impl From<EligibleTargetRow> for EligibleGradeAppealTarget {
    fn from(row: EligibleTargetRow) -> Self {
        Self {
            target_type: row.target_type,
            target_id: row.target_id,
            target_title: row.target_title,
            class_code: row.class_code,
            class_name: row.class_name,
            score: row.score,
            max_score: row.max_score,
            published_at: row.published_at,
            appeal_deadline_at: row.appeal_deadline_at,
            has_pending_appeal: row.has_pending_appeal,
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

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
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
        .any(|role| allowed_roles.contains(&role.as_str()))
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
// Handlers
// ---------------------------------------------------------------------

/// `POST /api/v1/grade-appeals` — file one appeal.
#[utoipa::path(
    post,
    path = "/api/v1/grade-appeals",
    tag = "grade-appeals",
    description = "File a grade appeal for the caller's own published assignment grade or submitted quiz attempt score (feature 44) with a mandatory reason, within 14 days of publication and with no other open appeal on the same grade. An unpublished grade answers 422 GRADE_APPEAL_NOT_PUBLISHED, a closed window 422 GRADE_APPEAL_WINDOW_CLOSED, a duplicate open appeal 409 GRADE_APPEAL_ALREADY_OPEN, and another student's or center's grade 404 GRADE_APPEAL_TARGET_NOT_FOUND. Audit-logged with target type and status. Requires permission grade-appeals:create.",
    request_body = CreateGradeAppealRequest,
    responses((status = 201, description = "Created grade appeal", body = Envelope<GradeAppeal>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_grade_appeal(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateGradeAppealRequest>,
) -> Result<(StatusCode, Json<Envelope<GradeAppeal>>), ApiError> {
    let caller = authorize(&state, &headers, "grade-appeals:create", &CREATOR_ROLES).await?;
    let appeal = service::create_appeal(
        &state.pool,
        &caller,
        &request.target_type,
        &request.target_id,
        &request.reason,
    )
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(GradeAppeal::from(appeal))))
}

/// `GET /api/v1/grade-appeals` — appeals in scope.
#[utoipa::path(
    get,
    path = "/api/v1/grade-appeals",
    tag = "grade-appeals",
    description = "List grade appeals visible to the caller, newest first: center staff see the whole center, a TEACHER appeals of classes they teach, an EXAMINER assigned assignment appeals, a STUDENT their own and a PARENT linked children's. Optionally filtered by status and target type. Requires permission grade-appeals:read.",
    params(ListGradeAppealsQuery),
    responses((status = 200, description = "Grade appeal page", body = Envelope<Vec<GradeAppeal>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_grade_appeals(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListGradeAppealsQuery>,
) -> Result<Json<Envelope<Vec<GradeAppeal>>>, ApiError> {
    let caller = authorize(&state, &headers, "grade-appeals:read", &READER_ROLES).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (appeals, total) = service::list_appeals(
        &state.pool,
        &caller,
        query.status.as_deref(),
        query.target_type.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        appeals.into_iter().map(GradeAppeal::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/grade-appeals/eligible` — own grades in
/// the appeal window.
#[utoipa::path(
    get,
    path = "/api/v1/grade-appeals/eligible",
    tag = "grade-appeals",
    description = "List the caller's own published assignment grades and submitted quiz attempt scores still inside the 14-day appeal window, newest first (capped at 100), each flagged when an open appeal already exists. Requires permission grade-appeals:create.",
    responses((status = 200, description = "Eligible appeal targets", body = Envelope<Vec<EligibleGradeAppealTarget>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_eligible_grade_appeal_targets(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<Vec<EligibleGradeAppealTarget>>>, ApiError> {
    let caller = authorize(&state, &headers, "grade-appeals:create", &CREATOR_ROLES).await?;
    let targets = service::list_eligible_targets(&state.pool, &caller).await?;
    Ok(Envelope::ok(
        targets
            .into_iter()
            .map(EligibleGradeAppealTarget::from)
            .collect(),
    ))
}

/// `GET /api/v1/grade-appeals/{id}` — one appeal.
#[utoipa::path(
    get,
    path = "/api/v1/grade-appeals/{id}",
    tag = "grade-appeals",
    description = "Get one grade appeal inside the caller's read scope; appeals of another center or outside the scope answer GRADE_APPEAL_NOT_FOUND. Requires permission grade-appeals:read.",
    params(("id" = String, Path, description = "Grade appeal id")),
    responses((status = 200, description = "Grade appeal", body = Envelope<GradeAppeal>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_grade_appeal(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(appeal_id): Path<String>,
) -> Result<Json<Envelope<GradeAppeal>>, ApiError> {
    let caller = authorize(&state, &headers, "grade-appeals:read", &READER_ROLES).await?;
    let appeal = service::get_appeal(&state.pool, &caller, &appeal_id).await?;
    Ok(Envelope::ok(GradeAppeal::from(appeal)))
}

/// `POST /api/v1/grade-appeals/{id}/decide` — adjust or
/// uphold the appealed score.
#[utoipa::path(
    post,
    path = "/api/v1/grade-appeals/{id}/decide",
    tag = "grade-appeals",
    description = "Decide one pending grade appeal: adjusted writes newScore to the real submission/attempt score in the same transaction (clearing any rubric split), upheld keeps it; both need a decisionReason. Reviewers are center managers, the class teacher or an examiner assigned to the assignment; deciding one's own appeal answers 403 GRADE_APPEAL_SELF_REVIEW, a non-pending appeal 422 GRADE_APPEAL_INVALID_TRANSITION and a target changed since filing 409 GRADE_APPEAL_TARGET_CHANGED. Audit-logged with target type and status. Requires permission grade-appeals:decide.",
    params(("id" = String, Path, description = "Grade appeal id")),
    request_body = DecideGradeAppealRequest,
    responses((status = 200, description = "Decided grade appeal", body = Envelope<GradeAppeal>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn decide_grade_appeal(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(appeal_id): Path<String>,
    Json(request): Json<DecideGradeAppealRequest>,
) -> Result<Json<Envelope<GradeAppeal>>, ApiError> {
    let caller = authorize(&state, &headers, "grade-appeals:decide", &DECIDER_ROLES).await?;
    let appeal = service::decide_appeal(
        &state.pool,
        &caller,
        &appeal_id,
        &request.decision,
        request.new_score,
        &request.decision_reason,
    )
    .await?;
    Ok(Envelope::ok(GradeAppeal::from(appeal)))
}

/// `POST /api/v1/grade-appeals/{id}/withdraw` — withdraw
/// one's own pending appeal.
#[utoipa::path(
    post,
    path = "/api/v1/grade-appeals/{id}/withdraw",
    tag = "grade-appeals",
    description = "Withdraw the caller's own pending grade appeal, freeing the grade for a new filing while the window is open; a non-pending appeal answers 422 GRADE_APPEAL_INVALID_TRANSITION and another student's appeal GRADE_APPEAL_NOT_FOUND. Audit-logged with target type and status. Requires permission grade-appeals:create.",
    params(("id" = String, Path, description = "Grade appeal id")),
    responses((status = 200, description = "Withdrawn grade appeal", body = Envelope<GradeAppeal>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn withdraw_grade_appeal(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(appeal_id): Path<String>,
) -> Result<Json<Envelope<GradeAppeal>>, ApiError> {
    let caller = authorize(&state, &headers, "grade-appeals:create", &CREATOR_ROLES).await?;
    let appeal = service::withdraw_appeal(&state.pool, &caller, &appeal_id).await?;
    Ok(Envelope::ok(GradeAppeal::from(appeal)))
}
