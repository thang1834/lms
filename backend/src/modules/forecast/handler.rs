//! HTTP handlers for the operations forecast
//! (phase 9, feature 66): managers run a monthly
//! forecast over existing center data and later
//! compare forecast months with the actual values.
//! The service layer owns validation, the math and
//! the lifecycle; these handlers authenticate,
//! check the permission plus a matrix role and
//! center scope, and map DTOs.
//!
//! RBAC: `forecast:read` for `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER` and `CLASS_COORDINATOR`;
//! `forecast:manage` for `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER`. Audit rows carry
//! metric/method/status/counts only -- never the
//! run note and never per-student data.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::forecast::repository::{PointRow, RunRow, SummaryRow};
use crate::modules::forecast::service::{self, Caller, RunInput, RunListQuery};

/// Roles that may read or manage forecasts; the
/// service narrows writes to the manager roles.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Run one operations forecast.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateRunRequest {
    /// `new_enrollments`, `active_students`,
    /// `collected_revenue` or `attendance_rate`.
    pub metric: String,
    /// `linear_trend` (default) or
    /// `moving_average`.
    pub method: Option<String>,
    /// Completed history months, 3-24 (default 12).
    pub history_months: Option<i32>,
    /// Forecast months from the current month,
    /// 1-12 (default 6).
    pub horizon_months: Option<i32>,
    pub note: Option<String>,
}

/// One forecast run.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForecastRun {
    pub id: String,
    pub metric: String,
    pub method: String,
    pub history_months: i32,
    pub horizon_months: i32,
    /// `completed` or `archived`.
    pub status: String,
    pub sample_count: i32,
    pub slope: f64,
    pub intercept: f64,
    pub r_squared: Option<f64>,
    /// Mean absolute percentage error once forecast
    /// months have completed and been refreshed.
    pub mape_percent: Option<f64>,
    pub note: Option<String>,
    pub forecast_point_count: i64,
    pub actualized_point_count: i64,
    pub created_by_name: Option<String>,
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<RunRow> for ForecastRun {
    fn from(row: RunRow) -> Self {
        Self {
            id: row.id,
            metric: row.metric,
            method: row.method,
            history_months: row.history_months,
            horizon_months: row.horizon_months,
            status: row.status,
            sample_count: row.sample_count,
            slope: row.slope,
            intercept: row.intercept,
            r_squared: row.r_squared,
            mape_percent: row.mape_percent,
            note: row.note,
            forecast_point_count: row.forecast_point_count,
            actualized_point_count: row.actualized_point_count,
            created_by_name: row.created_by_name,
            archived_at: row.archived_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// One history or forecast point of a run.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForecastPoint {
    pub id: String,
    /// `history` or `forecast`.
    pub kind: String,
    /// First day of the month, `YYYY-MM-DD`.
    pub period_start: String,
    pub sequence: i32,
    pub value: f64,
    pub lower_bound: Option<f64>,
    pub upper_bound: Option<f64>,
    /// Actual value once the forecast month has
    /// completed and actuals were refreshed.
    pub actual_value: Option<f64>,
}

impl From<PointRow> for ForecastPoint {
    fn from(row: PointRow) -> Self {
        Self {
            id: row.id,
            kind: row.kind,
            period_start: row.period_start,
            sequence: row.sequence,
            value: row.value,
            lower_bound: row.lower_bound,
            upper_bound: row.upper_bound,
            actual_value: row.actual_value,
        }
    }
}

/// One run with all of its points.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForecastRunDetail {
    #[serde(flatten)]
    pub run: ForecastRun,
    pub points: Vec<ForecastPoint>,
}

impl From<(RunRow, Vec<PointRow>)> for ForecastRunDetail {
    fn from((run, points): (RunRow, Vec<PointRow>)) -> Self {
        Self {
            run: ForecastRun::from(run),
            points: points.into_iter().map(ForecastPoint::from).collect(),
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListRunsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub metric: Option<String>,
}

/// Forecast counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForecastSummary {
    pub runs_total: i64,
    pub runs_completed: i64,
    pub runs_archived: i64,
    pub new_enrollments_runs: i64,
    pub active_students_runs: i64,
    pub collected_revenue_runs: i64,
    pub attendance_rate_runs: i64,
    pub average_mape_percent: Option<f64>,
    pub latest_run_at: Option<String>,
}

impl From<SummaryRow> for ForecastSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            runs_total: row.runs_total,
            runs_completed: row.runs_completed,
            runs_archived: row.runs_archived,
            new_enrollments_runs: row.new_enrollments_runs,
            active_students_runs: row.active_students_runs,
            collected_revenue_runs: row.collected_revenue_runs,
            attendance_rate_runs: row.attendance_rate_runs,
            average_mape_percent: row.average_mape_percent,
            latest_run_at: row.latest_run_at,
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
// Handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/forecasts` — run list.
#[utoipa::path(
    get,
    path = "/api/v1/forecasts",
    tag = "forecast",
    description = "List operations forecast runs of the caller's center (feature 66), completed first then newest, optionally filtered by status and metric. Requires permission forecast:read.",
    params(ListRunsQuery),
    responses((status = 200, description = "Forecast run page", body = Envelope<Vec<ForecastRun>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_runs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListRunsQuery>,
) -> Result<Json<Envelope<Vec<ForecastRun>>>, ApiError> {
    let caller = authorize(&state, &headers, "forecast:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (runs, total) = service::list_runs(
        &state.pool,
        &caller,
        RunListQuery {
            status: query.status.as_deref(),
            metric: query.metric.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        runs.into_iter().map(ForecastRun::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/forecasts` — run one forecast.
#[utoipa::path(
    post,
    path = "/api/v1/forecasts",
    tag = "forecast",
    description = "Run a monthly operations forecast over completed history months of existing center data (new enrollments, active students, collected tuition revenue or attendance rate) with a linear-trend or moving-average method, storing the run with its history and forecast points and bounds. Fewer than three observed months answers 422 FORECAST_INSUFFICIENT_HISTORY. Requires permission forecast:manage.",
    request_body = CreateRunRequest,
    responses((status = 201, description = "Created forecast run with points", body = Envelope<ForecastRunDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateRunRequest>,
) -> Result<(StatusCode, Json<Envelope<ForecastRunDetail>>), ApiError> {
    let caller = authorize(&state, &headers, "forecast:manage").await?;
    let detail = service::create_run(
        &state.pool,
        &caller,
        RunInput {
            metric: request.metric,
            method: request.method,
            history_months: request.history_months,
            horizon_months: request.horizon_months,
            note: request.note,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(ForecastRunDetail::from(detail)),
    ))
}

/// `GET /api/v1/forecasts/{id}` — run with points.
#[utoipa::path(
    get,
    path = "/api/v1/forecasts/{id}",
    tag = "forecast",
    description = "Get one forecast run of the caller's center with all history and forecast points; another center's run answers FORECAST_RUN_NOT_FOUND. Requires permission forecast:read.",
    params(("id" = String, Path, description = "Forecast run id")),
    responses((status = 200, description = "Forecast run with points", body = Envelope<ForecastRunDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
) -> Result<Json<Envelope<ForecastRunDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "forecast:read").await?;
    let detail = service::get_run(&state.pool, &caller, &run_id).await?;
    Ok(Envelope::ok(ForecastRunDetail::from(detail)))
}

/// `POST /api/v1/forecasts/{id}/refresh-actuals`.
#[utoipa::path(
    post,
    path = "/api/v1/forecasts/{id}/refresh-actuals",
    tag = "forecast",
    description = "Fill the actual value of every forecast month that has completed since the run, from the same aggregation the history used, and recompute the mean absolute percentage error. An archived run answers 422 FORECAST_RUN_INVALID_TRANSITION. Requires permission forecast:manage.",
    params(("id" = String, Path, description = "Forecast run id")),
    responses((status = 200, description = "Forecast run with refreshed actuals", body = Envelope<ForecastRunDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn refresh_actuals(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
) -> Result<Json<Envelope<ForecastRunDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "forecast:manage").await?;
    let detail = service::refresh_actuals(&state.pool, &caller, &run_id).await?;
    Ok(Envelope::ok(ForecastRunDetail::from(detail)))
}

/// `POST /api/v1/forecasts/{id}/archive`.
#[utoipa::path(
    post,
    path = "/api/v1/forecasts/{id}/archive",
    tag = "forecast",
    description = "Archive a completed forecast run; archived is final and locked for actual refresh. Requires permission forecast:manage.",
    params(("id" = String, Path, description = "Forecast run id")),
    responses((status = 200, description = "Archived forecast run with points", body = Envelope<ForecastRunDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn archive_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
) -> Result<Json<Envelope<ForecastRunDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "forecast:manage").await?;
    let detail = service::archive_run(&state.pool, &caller, &run_id).await?;
    Ok(Envelope::ok(ForecastRunDetail::from(detail)))
}

/// `DELETE /api/v1/forecasts/{id}` — remove.
#[utoipa::path(
    delete,
    path = "/api/v1/forecasts/{id}",
    tag = "forecast",
    description = "Soft-delete an archived forecast run together with its points; a completed run answers 422 FORECAST_RUN_INVALID_TRANSITION so it is archived first. Requires permission forecast:manage.",
    params(("id" = String, Path, description = "Forecast run id")),
    responses((status = 200, description = "Deleted forecast run with points", body = Envelope<ForecastRunDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
) -> Result<Json<Envelope<ForecastRunDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "forecast:manage").await?;
    let detail = service::get_run(&state.pool, &caller, &run_id).await?;
    service::delete_run(&state.pool, &caller, &run_id).await?;
    Ok(Envelope::ok(ForecastRunDetail::from(detail)))
}

/// `GET /api/v1/forecasts/summary` — run counts.
#[utoipa::path(
    get,
    path = "/api/v1/forecasts/summary",
    tag = "forecast",
    description = "Count forecast runs by status and metric, with the average mean absolute percentage error and the latest run time, for the caller's center. Requires permission forecast:read.",
    responses((status = 200, description = "Forecast summary", body = Envelope<ForecastSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn forecast_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<ForecastSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "forecast:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(ForecastSummary::from(summary)))
}
