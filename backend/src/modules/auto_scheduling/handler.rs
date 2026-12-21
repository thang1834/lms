//! HTTP handlers for automatic schedule
//! planning (feature 64): managers state a week
//! plan and its demands, run the deterministic
//! solver, then approve and apply the result;
//! coordinators read plans, placements and
//! conflicts. The service layer owns validation,
//! the lifecycle and the solver; these handlers
//! authenticate, check the permission plus a
//! matrix role and center scope, and map DTOs.
//!
//! RBAC: `auto_scheduling:read` for
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`; `auto_scheduling:manage`
//! for `SUPER_ADMIN` and `ACADEMIC_MANAGER`.
//! Applying a plan only stamps the registry --
//! it never writes real `class_sessions` in this
//! slice. Audit rows carry statuses, weights and
//! counts only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::auto_scheduling::repository::{
    ConflictRow, DemandRow, PlacementRow, PlanRow, SummaryRow,
};
use crate::modules::auto_scheduling::service::{
    self, Caller, DemandInput, PlanInput, PlanListQuery,
};

/// Roles that may read schedule plans; the
/// service narrows management writes to
/// `SUPER_ADMIN` and `ACADEMIC_MANAGER`.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One automatic schedule plan of the center.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SchedulePlan {
    pub id: String,
    pub name: String,
    /// Monday of the planned week, `YYYY-MM-DD`.
    pub week_start: String,
    /// `draft`, `solved`, `approved`, `applied`
    /// or `archived`.
    pub status: String,
    /// ISO weekdays the solver may use, comma
    /// separated (`1` is Monday).
    pub working_days: String,
    pub day_start_minute: i32,
    pub day_end_minute: i32,
    pub slot_minutes: i32,
    pub weight_preferred_day: i32,
    pub weight_room_fit: i32,
    pub weight_teacher_balance: i32,
    pub weight_spread: i32,
    /// Solve quality in basis points (0-10000);
    /// null before the first solve.
    pub quality_score_bp: Option<i32>,
    pub placed_sessions: i32,
    pub unplaced_sessions: i32,
    pub demands_total: i64,
    pub conflicts_total: i64,
    pub solved_at: Option<String>,
    pub approved_at: Option<String>,
    pub applied_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<PlanRow> for SchedulePlan {
    fn from(row: PlanRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            week_start: row.week_start,
            status: row.status,
            working_days: row.working_days,
            day_start_minute: row.day_start_minute,
            day_end_minute: row.day_end_minute,
            slot_minutes: row.slot_minutes,
            weight_preferred_day: row.weight_preferred_day,
            weight_room_fit: row.weight_room_fit,
            weight_teacher_balance: row.weight_teacher_balance,
            weight_spread: row.weight_spread,
            quality_score_bp: row.quality_score_bp,
            placed_sessions: row.placed_sessions,
            unplaced_sessions: row.unplaced_sessions,
            demands_total: row.demands_total,
            conflicts_total: row.conflicts_total,
            solved_at: row.solved_at,
            approved_at: row.approved_at,
            applied_at: row.applied_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one schedule plan. Omitted
/// grid and weight fields take the defaults
/// (Mon-Sat, 07:00-21:00, 30-minute slots,
/// weights 40/20/20/20).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SchedulePlanRequest {
    pub name: String,
    /// `YYYY-MM-DD`.
    pub week_start: String,
    /// ISO weekdays, comma separated.
    pub working_days: Option<String>,
    pub day_start_minute: Option<i32>,
    pub day_end_minute: Option<i32>,
    /// 15, 30, 45 or 60.
    pub slot_minutes: Option<i32>,
    pub weight_preferred_day: Option<i32>,
    pub weight_room_fit: Option<i32>,
    pub weight_teacher_balance: Option<i32>,
    pub weight_spread: Option<i32>,
}

impl From<SchedulePlanRequest> for PlanInput {
    fn from(request: SchedulePlanRequest) -> Self {
        Self {
            name: request.name,
            week_start: request.week_start,
            working_days: request.working_days,
            day_start_minute: request.day_start_minute,
            day_end_minute: request.day_end_minute,
            slot_minutes: request.slot_minutes,
            weight_preferred_day: request.weight_preferred_day,
            weight_room_fit: request.weight_room_fit,
            weight_teacher_balance: request.weight_teacher_balance,
            weight_spread: request.weight_spread,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListPlansQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `draft`, `solved`, `approved`, `applied`
    /// or `archived`.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct PageQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// One demand of a plan.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleDemand {
    pub id: String,
    pub plan_id: String,
    pub class_label: String,
    pub subject_label: Option<String>,
    pub teacher_label: String,
    pub teacher_id: Option<String>,
    pub sessions_per_week: i32,
    pub duration_minutes: i32,
    pub group_size: i32,
    pub preferred_days: Option<String>,
    pub preferred_start_minute: Option<i32>,
    pub room_type: Option<String>,
    pub priority: i32,
    pub placed_sessions: i64,
    pub created_at: String,
    pub updated_at: String,
}

impl From<DemandRow> for ScheduleDemand {
    fn from(row: DemandRow) -> Self {
        Self {
            id: row.id,
            plan_id: row.plan_id,
            class_label: row.class_label,
            subject_label: row.subject_label,
            teacher_label: row.teacher_label,
            teacher_id: row.teacher_id,
            sessions_per_week: row.sessions_per_week,
            duration_minutes: row.duration_minutes,
            group_size: row.group_size,
            preferred_days: row.preferred_days,
            preferred_start_minute: row.preferred_start_minute,
            room_type: row.room_type,
            priority: row.priority,
            placed_sessions: row.placed_sessions,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Add one demand to a plan. Link `teacherId`
/// to a real teacher account so their declared
/// unavailable slots constrain the solver.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleDemandRequest {
    pub class_label: String,
    pub subject_label: Option<String>,
    pub teacher_label: String,
    pub teacher_id: Option<String>,
    pub sessions_per_week: Option<i32>,
    pub duration_minutes: Option<i32>,
    pub group_size: Option<i32>,
    /// ISO weekdays, comma separated.
    pub preferred_days: Option<String>,
    pub preferred_start_minute: Option<i32>,
    pub room_type: Option<String>,
    /// 1 (lowest) to 5 (highest).
    pub priority: Option<i32>,
}

impl From<ScheduleDemandRequest> for DemandInput {
    fn from(request: ScheduleDemandRequest) -> Self {
        Self {
            class_label: request.class_label,
            subject_label: request.subject_label,
            teacher_label: request.teacher_label,
            teacher_id: request.teacher_id,
            sessions_per_week: request.sessions_per_week,
            duration_minutes: request.duration_minutes,
            group_size: request.group_size,
            preferred_days: request.preferred_days,
            preferred_start_minute: request.preferred_start_minute,
            room_type: request.room_type,
            priority: request.priority,
        }
    }
}

/// One placed session of a solved plan.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SchedulePlacement {
    pub id: String,
    pub plan_id: String,
    pub demand_id: String,
    pub class_label: String,
    pub teacher_label: String,
    /// ISO weekday, Monday first.
    pub weekday: i32,
    pub start_minute: i32,
    pub end_minute: i32,
    pub room_id: Option<String>,
    pub room_label: String,
    pub room_capacity: i32,
    /// Soft cost the objective weights assigned.
    pub cost: i32,
    pub created_at: String,
}

impl From<PlacementRow> for SchedulePlacement {
    fn from(row: PlacementRow) -> Self {
        Self {
            id: row.id,
            plan_id: row.plan_id,
            demand_id: row.demand_id,
            class_label: row.class_label,
            teacher_label: row.teacher_label,
            weekday: row.weekday,
            start_minute: row.start_minute,
            end_minute: row.end_minute,
            room_id: row.room_id,
            room_label: row.room_label,
            room_capacity: row.room_capacity,
            cost: row.cost,
            created_at: row.created_at,
        }
    }
}

/// Sessions of one demand the solver could not
/// place, with the reason kind.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleConflict {
    pub id: String,
    pub plan_id: String,
    pub demand_id: Option<String>,
    pub class_label: Option<String>,
    pub teacher_label: Option<String>,
    /// `no_room_capacity`, `no_room_type` or
    /// `no_slot_available`.
    pub kind: String,
    pub missing_sessions: i32,
    pub created_at: String,
}

impl From<ConflictRow> for ScheduleConflict {
    fn from(row: ConflictRow) -> Self {
        Self {
            id: row.id,
            plan_id: row.plan_id,
            demand_id: row.demand_id,
            class_label: row.class_label,
            teacher_label: row.teacher_label,
            kind: row.kind,
            missing_sessions: row.missing_sessions,
            created_at: row.created_at,
        }
    }
}

/// Registry counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutoSchedulingSummary {
    pub plans_total: i64,
    pub plans_draft: i64,
    pub plans_solved: i64,
    pub plans_approved: i64,
    pub plans_applied: i64,
    pub plans_archived: i64,
    pub demands_total: i64,
    pub placements_total: i64,
    pub conflicts_total: i64,
    pub rooms_active: i64,
    pub latest_plan_at: Option<String>,
}

impl From<SummaryRow> for AutoSchedulingSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            plans_total: row.plans_total,
            plans_draft: row.plans_draft,
            plans_solved: row.plans_solved,
            plans_approved: row.plans_approved,
            plans_applied: row.plans_applied,
            plans_archived: row.plans_archived,
            demands_total: row.demands_total,
            placements_total: row.placements_total,
            conflicts_total: row.conflicts_total,
            rooms_active: row.rooms_active,
            latest_plan_at: row.latest_plan_at,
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
// Plan handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/auto-scheduling/plans`.
#[utoipa::path(
    get,
    path = "/api/v1/auto-scheduling/plans",
    tag = "auto-scheduling",
    description = "List the center schedule plans, newest first, optionally filtered by status, with demand and conflict counts. Requires permission auto_scheduling:read.",
    params(ListPlansQuery),
    responses((status = 200, description = "Schedule plan page", body = Envelope<Vec<SchedulePlan>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_plans(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPlansQuery>,
) -> Result<Json<Envelope<Vec<SchedulePlan>>>, ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (plans, total) = service::list_plans(
        &state.pool,
        &caller,
        PlanListQuery {
            status: query.status.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        plans.into_iter().map(SchedulePlan::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/auto-scheduling/plans`.
#[utoipa::path(
    post,
    path = "/api/v1/auto-scheduling/plans",
    tag = "auto-scheduling",
    description = "Create one draft week schedule plan with its grid and objective weights. Requires permission auto_scheduling:manage.",
    request_body = SchedulePlanRequest,
    responses((status = 201, description = "Created schedule plan", body = Envelope<SchedulePlan>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_plan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SchedulePlanRequest>,
) -> Result<(StatusCode, Json<Envelope<SchedulePlan>>), ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:manage").await?;
    let plan = service::create_plan(&state.pool, &caller, PlanInput::from(request)).await?;
    Ok((StatusCode::CREATED, Envelope::ok(SchedulePlan::from(plan))))
}

/// `GET /api/v1/auto-scheduling/plans/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/auto-scheduling/plans/{id}",
    tag = "auto-scheduling",
    description = "Get one schedule plan of the center; another center's plan answers SCHEDULE_PLAN_NOT_FOUND. Requires permission auto_scheduling:read.",
    params(("id" = String, Path, description = "Schedule plan id")),
    responses((status = 200, description = "Schedule plan", body = Envelope<SchedulePlan>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_plan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plan_id): Path<String>,
) -> Result<Json<Envelope<SchedulePlan>>, ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:read").await?;
    let plan = service::get_plan(&state.pool, &caller, &plan_id).await?;
    Ok(Envelope::ok(SchedulePlan::from(plan)))
}

/// `PUT /api/v1/auto-scheduling/plans/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/auto-scheduling/plans/{id}",
    tag = "auto-scheduling",
    description = "Replace one draft or solved schedule plan; editing a solved plan clears its placements back to draft, and an approved or applied plan answers 422 SCHEDULE_PLAN_LOCKED. Requires permission auto_scheduling:manage.",
    params(("id" = String, Path, description = "Schedule plan id")),
    request_body = SchedulePlanRequest,
    responses((status = 200, description = "Updated schedule plan", body = Envelope<SchedulePlan>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_plan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plan_id): Path<String>,
    Json(request): Json<SchedulePlanRequest>,
) -> Result<Json<Envelope<SchedulePlan>>, ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:manage").await?;
    let plan =
        service::update_plan(&state.pool, &caller, &plan_id, PlanInput::from(request)).await?;
    Ok(Envelope::ok(SchedulePlan::from(plan)))
}

/// `DELETE /api/v1/auto-scheduling/plans/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/auto-scheduling/plans/{id}",
    tag = "auto-scheduling",
    description = "Soft-delete one draft or archived schedule plan; other states answer 422 SCHEDULE_PLAN_INVALID_TRANSITION. Requires permission auto_scheduling:manage.",
    params(("id" = String, Path, description = "Schedule plan id")),
    responses((status = 200, description = "Deleted schedule plan", body = Envelope<SchedulePlan>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_plan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plan_id): Path<String>,
) -> Result<Json<Envelope<SchedulePlan>>, ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:manage").await?;
    let plan = service::delete_plan(&state.pool, &caller, &plan_id).await?;
    Ok(Envelope::ok(SchedulePlan::from(plan)))
}

/// `POST /api/v1/auto-scheduling/plans/{id}/solve`.
#[utoipa::path(
    post,
    path = "/api/v1/auto-scheduling/plans/{id}/solve",
    tag = "auto-scheduling",
    description = "Run the deterministic solver over the plan demands against the center active rooms and declared teacher unavailability, storing placements, conflicts and the quality score. No demand answers 422 SCHEDULE_PLAN_NO_DEMANDS and no active room 422 SCHEDULE_PLAN_NO_ROOMS. Requires permission auto_scheduling:manage.",
    params(("id" = String, Path, description = "Schedule plan id")),
    responses((status = 200, description = "Solved schedule plan", body = Envelope<SchedulePlan>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn solve_plan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plan_id): Path<String>,
) -> Result<Json<Envelope<SchedulePlan>>, ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:manage").await?;
    let plan = service::solve_plan(&state.pool, &caller, &plan_id).await?;
    Ok(Envelope::ok(SchedulePlan::from(plan)))
}

/// `POST /api/v1/auto-scheduling/plans/{id}/approve`.
#[utoipa::path(
    post,
    path = "/api/v1/auto-scheduling/plans/{id}/approve",
    tag = "auto-scheduling",
    description = "Approve one solved schedule plan. Other states answer 422 SCHEDULE_PLAN_INVALID_TRANSITION. Requires permission auto_scheduling:manage.",
    params(("id" = String, Path, description = "Schedule plan id")),
    responses((status = 200, description = "Approved schedule plan", body = Envelope<SchedulePlan>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn approve_plan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plan_id): Path<String>,
) -> Result<Json<Envelope<SchedulePlan>>, ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:manage").await?;
    let plan = service::set_plan_status(&state.pool, &caller, &plan_id, "approved").await?;
    Ok(Envelope::ok(SchedulePlan::from(plan)))
}

/// `POST /api/v1/auto-scheduling/plans/{id}/apply`.
#[utoipa::path(
    post,
    path = "/api/v1/auto-scheduling/plans/{id}/apply",
    tag = "auto-scheduling",
    description = "Mark one approved schedule plan applied. This only stamps the registry; it never writes or overwrites real class sessions in this slice. Other states answer 422 SCHEDULE_PLAN_INVALID_TRANSITION. Requires permission auto_scheduling:manage.",
    params(("id" = String, Path, description = "Schedule plan id")),
    responses((status = 200, description = "Applied schedule plan", body = Envelope<SchedulePlan>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn apply_plan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plan_id): Path<String>,
) -> Result<Json<Envelope<SchedulePlan>>, ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:manage").await?;
    let plan = service::set_plan_status(&state.pool, &caller, &plan_id, "applied").await?;
    Ok(Envelope::ok(SchedulePlan::from(plan)))
}

/// `POST /api/v1/auto-scheduling/plans/{id}/archive`.
#[utoipa::path(
    post,
    path = "/api/v1/auto-scheduling/plans/{id}/archive",
    tag = "auto-scheduling",
    description = "Archive one draft, solved or approved schedule plan. Other states answer 422 SCHEDULE_PLAN_INVALID_TRANSITION. Requires permission auto_scheduling:manage.",
    params(("id" = String, Path, description = "Schedule plan id")),
    responses((status = 200, description = "Archived schedule plan", body = Envelope<SchedulePlan>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn archive_plan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plan_id): Path<String>,
) -> Result<Json<Envelope<SchedulePlan>>, ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:manage").await?;
    let plan = service::set_plan_status(&state.pool, &caller, &plan_id, "archived").await?;
    Ok(Envelope::ok(SchedulePlan::from(plan)))
}

// ---------------------------------------------------------------------
// Demand, placement, conflict and summary handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/auto-scheduling/plans/{id}/demands`.
#[utoipa::path(
    get,
    path = "/api/v1/auto-scheduling/plans/{id}/demands",
    tag = "auto-scheduling",
    description = "List the demands of one schedule plan, highest priority first. Requires permission auto_scheduling:read.",
    params(("id" = String, Path, description = "Schedule plan id"), PageQuery),
    responses((status = 200, description = "Schedule demand page", body = Envelope<Vec<ScheduleDemand>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_demands(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plan_id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Json<Envelope<Vec<ScheduleDemand>>>, ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (demands, total) = service::list_demands(
        &state.pool,
        &caller,
        &plan_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        demands.into_iter().map(ScheduleDemand::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/auto-scheduling/plans/{id}/demands`.
#[utoipa::path(
    post,
    path = "/api/v1/auto-scheduling/plans/{id}/demands",
    tag = "auto-scheduling",
    description = "Add one demand to a draft or solved plan; adding to a solved plan resets it to draft. A linked teacher outside the center answers 422 SCHEDULE_TEACHER_NOT_FOUND and a locked plan 422 SCHEDULE_PLAN_LOCKED. Requires permission auto_scheduling:manage.",
    params(("id" = String, Path, description = "Schedule plan id")),
    request_body = ScheduleDemandRequest,
    responses((status = 201, description = "Created schedule demand", body = Envelope<ScheduleDemand>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_demand(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plan_id): Path<String>,
    Json(request): Json<ScheduleDemandRequest>,
) -> Result<(StatusCode, Json<Envelope<ScheduleDemand>>), ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:manage").await?;
    let demand =
        service::create_demand(&state.pool, &caller, &plan_id, DemandInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(ScheduleDemand::from(demand)),
    ))
}

/// `DELETE /api/v1/auto-scheduling/demands/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/auto-scheduling/demands/{id}",
    tag = "auto-scheduling",
    description = "Soft-delete one demand of a draft or solved plan; deleting from a solved plan resets it to draft. Another center's demand answers SCHEDULE_DEMAND_NOT_FOUND. Requires permission auto_scheduling:manage.",
    params(("id" = String, Path, description = "Schedule demand id")),
    responses((status = 200, description = "Deleted schedule demand", body = Envelope<serde_json::Value>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_demand(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(demand_id): Path<String>,
) -> Result<Json<Envelope<serde_json::Value>>, ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:manage").await?;
    service::delete_demand(&state.pool, &caller, &demand_id).await?;
    Ok(Envelope::ok(serde_json::json!({ "deleted": true })))
}

/// `GET /api/v1/auto-scheduling/plans/{id}/placements`.
#[utoipa::path(
    get,
    path = "/api/v1/auto-scheduling/plans/{id}/placements",
    tag = "auto-scheduling",
    description = "List the placed sessions of one schedule plan by weekday and start. Requires permission auto_scheduling:read.",
    params(("id" = String, Path, description = "Schedule plan id"), PageQuery),
    responses((status = 200, description = "Schedule placement page", body = Envelope<Vec<SchedulePlacement>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_placements(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plan_id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Json<Envelope<Vec<SchedulePlacement>>>, ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (placements, total) = service::list_placements(
        &state.pool,
        &caller,
        &plan_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        placements
            .into_iter()
            .map(SchedulePlacement::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/auto-scheduling/plans/{id}/conflicts`.
#[utoipa::path(
    get,
    path = "/api/v1/auto-scheduling/plans/{id}/conflicts",
    tag = "auto-scheduling",
    description = "List the unplaced-session conflicts of one schedule plan with their reason kinds. Requires permission auto_scheduling:read.",
    params(("id" = String, Path, description = "Schedule plan id"), PageQuery),
    responses((status = 200, description = "Schedule conflict page", body = Envelope<Vec<ScheduleConflict>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_conflicts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plan_id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Json<Envelope<Vec<ScheduleConflict>>>, ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (conflicts, total) = service::list_conflicts(
        &state.pool,
        &caller,
        &plan_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        conflicts.into_iter().map(ScheduleConflict::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/auto-scheduling/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/auto-scheduling/summary",
    tag = "auto-scheduling",
    description = "Registry counts for the summary cards, scoped to the caller's center. Requires permission auto_scheduling:read.",
    responses((status = 200, description = "Auto scheduling summary", body = Envelope<AutoSchedulingSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn auto_scheduling_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<AutoSchedulingSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "auto_scheduling:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(AutoSchedulingSummary::from(summary)))
}
