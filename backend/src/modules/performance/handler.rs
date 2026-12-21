//! HTTP handlers for the performance and
//! load-testing registry (feature 82): managers
//! state load test scenarios with performance
//! budgets, record run results and mark
//! baselines; coordinators read. The service
//! layer owns validation, the budget verdict
//! and the regression comparison; these
//! handlers authenticate, check the permission
//! plus a matrix role and center scope, and map
//! DTOs.
//!
//! RBAC: `performance:read` for `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER` and `CLASS_COORDINATOR`;
//! `performance:manage` for `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER`. The registry never
//! generates load and calls no external
//! service; runs are results recorded after a
//! load tool ran elsewhere (local, CI or
//! staging), never against production. Audit
//! rows carry kinds, verdicts and counts only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::performance::repository::{RunRow, ScenarioRow, SummaryRow};
use crate::modules::performance::service::{self, Caller, RunInput, ScenarioInput};

/// Roles that may read the registry; the
/// service narrows management writes to
/// `SUPER_ADMIN` and `ACADEMIC_MANAGER`.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One load test scenario with its performance
/// budget and run rollups.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoadTestScenario {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    /// `api`, `web`, `mobile`, `desktop` or
    /// `system`.
    pub target_kind: String,
    /// `local`, `ci` or `staging`; production
    /// load runs are out of scope by design.
    pub environment: String,
    pub virtual_users: i32,
    pub duration_seconds: i32,
    pub ramp_up_seconds: i32,
    pub p95_budget_ms: i32,
    pub p99_budget_ms: Option<i32>,
    pub max_error_rate_bp: i32,
    pub min_throughput_rps: Option<f64>,
    pub regression_tolerance_bp: i32,
    pub enabled: bool,
    pub runs_total: i64,
    pub runs_passed: i64,
    pub runs_failed: i64,
    pub regressions_total: i64,
    pub baseline_run_id: Option<String>,
    pub latest_verdict: Option<String>,
    pub latest_p95_latency_ms: Option<f64>,
    pub latest_run_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<ScenarioRow> for LoadTestScenario {
    fn from(row: ScenarioRow) -> Self {
        Self {
            id: row.id,
            slug: row.slug,
            name: row.name,
            description: row.description,
            target_kind: row.target_kind,
            environment: row.environment,
            virtual_users: row.virtual_users,
            duration_seconds: row.duration_seconds,
            ramp_up_seconds: row.ramp_up_seconds,
            p95_budget_ms: row.p95_budget_ms,
            p99_budget_ms: row.p99_budget_ms,
            max_error_rate_bp: row.max_error_rate_bp,
            min_throughput_rps: row.min_throughput_rps,
            regression_tolerance_bp: row.regression_tolerance_bp,
            enabled: row.enabled,
            runs_total: row.runs_total,
            runs_passed: row.runs_passed,
            runs_failed: row.runs_failed,
            regressions_total: row.regressions_total,
            baseline_run_id: row.baseline_run_id,
            latest_verdict: row.latest_verdict,
            latest_p95_latency_ms: row.latest_p95_latency_ms,
            latest_run_at: row.latest_run_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one load test scenario.
/// Omitted budget fields take the defaults
/// (50 virtual users, 300 s, p95 500 ms, error
/// rate 1%, regression tolerance 10%).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoadTestScenarioRequest {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub target_kind: Option<String>,
    pub environment: Option<String>,
    pub virtual_users: Option<i32>,
    pub duration_seconds: Option<i32>,
    pub ramp_up_seconds: Option<i32>,
    pub p95_budget_ms: Option<i32>,
    pub p99_budget_ms: Option<i32>,
    pub max_error_rate_bp: Option<i32>,
    pub min_throughput_rps: Option<f64>,
    pub regression_tolerance_bp: Option<i32>,
    pub enabled: Option<bool>,
}

impl From<LoadTestScenarioRequest> for ScenarioInput {
    fn from(request: LoadTestScenarioRequest) -> Self {
        Self {
            slug: request.slug,
            name: request.name,
            description: request.description,
            target_kind: request.target_kind,
            environment: request.environment,
            virtual_users: request.virtual_users,
            duration_seconds: request.duration_seconds,
            ramp_up_seconds: request.ramp_up_seconds,
            p95_budget_ms: request.p95_budget_ms,
            p99_budget_ms: request.p99_budget_ms,
            max_error_rate_bp: request.max_error_rate_bp,
            min_throughput_rps: request.min_throughput_rps,
            regression_tolerance_bp: request.regression_tolerance_bp,
            enabled: request.enabled,
        }
    }
}

/// One recorded load test run with its verdict
/// and baseline comparison.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoadTestRun {
    pub id: String,
    pub scenario_id: String,
    pub scenario_slug: Option<String>,
    pub scenario_name: Option<String>,
    /// `manual`, `ci` or `import`: where the
    /// result came from.
    pub source: String,
    /// `passed` or `failed`, computed from the
    /// scenario budget at recording time.
    pub verdict: String,
    pub is_baseline: bool,
    pub baseline_run_id: Option<String>,
    /// True when p95, error rate or throughput
    /// worsened past the scenario tolerance
    /// versus the baseline run.
    pub regression: bool,
    pub requests_total: i64,
    pub errors_total: i64,
    pub error_rate_bp: i32,
    pub throughput_rps: f64,
    pub avg_latency_ms: f64,
    pub p50_latency_ms: f64,
    pub p95_latency_ms: f64,
    pub p99_latency_ms: f64,
    pub max_latency_ms: f64,
    pub duration_seconds: i32,
    pub virtual_users: i32,
    pub commit_sha: Option<String>,
    pub p95_delta_bp: Option<i32>,
    pub throughput_delta_bp: Option<i32>,
    pub error_rate_delta_bp: Option<i32>,
    pub recorded_at: String,
    pub recorded_by_name: Option<String>,
    pub created_at: String,
}

impl From<RunRow> for LoadTestRun {
    fn from(row: RunRow) -> Self {
        Self {
            id: row.id,
            scenario_id: row.scenario_id,
            scenario_slug: row.scenario_slug,
            scenario_name: row.scenario_name,
            source: row.source,
            verdict: row.verdict,
            is_baseline: row.is_baseline,
            baseline_run_id: row.baseline_run_id,
            regression: row.regression,
            requests_total: row.requests_total,
            errors_total: row.errors_total,
            error_rate_bp: row.error_rate_bp,
            throughput_rps: row.throughput_rps,
            avg_latency_ms: row.avg_latency_ms,
            p50_latency_ms: row.p50_latency_ms,
            p95_latency_ms: row.p95_latency_ms,
            p99_latency_ms: row.p99_latency_ms,
            max_latency_ms: row.max_latency_ms,
            duration_seconds: row.duration_seconds,
            virtual_users: row.virtual_users,
            commit_sha: row.commit_sha,
            p95_delta_bp: row.p95_delta_bp,
            throughput_delta_bp: row.throughput_delta_bp,
            error_rate_delta_bp: row.error_rate_delta_bp,
            recorded_at: row.recorded_at,
            recorded_by_name: row.recorded_by_name,
            created_at: row.created_at,
        }
    }
}

/// Record one run result on a scenario. The
/// verdict and regression flag are computed by
/// the server; latencies must satisfy
/// p50 <= p95 <= p99 <= max.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoadTestRunRequest {
    pub source: Option<String>,
    pub requests_total: i64,
    pub errors_total: Option<i64>,
    pub throughput_rps: f64,
    pub avg_latency_ms: f64,
    pub p50_latency_ms: f64,
    pub p95_latency_ms: f64,
    pub p99_latency_ms: f64,
    pub max_latency_ms: f64,
    pub duration_seconds: Option<i32>,
    pub virtual_users: Option<i32>,
    pub commit_sha: Option<String>,
    pub mark_baseline: Option<bool>,
}

impl From<LoadTestRunRequest> for RunInput {
    fn from(request: LoadTestRunRequest) -> Self {
        Self {
            source: request.source,
            requests_total: request.requests_total,
            errors_total: request.errors_total,
            throughput_rps: request.throughput_rps,
            avg_latency_ms: request.avg_latency_ms,
            p50_latency_ms: request.p50_latency_ms,
            p95_latency_ms: request.p95_latency_ms,
            p99_latency_ms: request.p99_latency_ms,
            max_latency_ms: request.max_latency_ms,
            duration_seconds: request.duration_seconds,
            virtual_users: request.virtual_users,
            commit_sha: request.commit_sha,
            mark_baseline: request.mark_baseline,
        }
    }
}

/// Registry counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceSummary {
    pub scenarios_total: i64,
    pub scenarios_enabled: i64,
    pub scenarios_disabled: i64,
    pub runs_total: i64,
    pub runs_passed: i64,
    pub runs_failed: i64,
    pub regressions_total: i64,
    pub baselines_total: i64,
    pub latest_run_at: Option<String>,
}

impl From<SummaryRow> for PerformanceSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            scenarios_total: row.scenarios_total,
            scenarios_enabled: row.scenarios_enabled,
            scenarios_disabled: row.scenarios_disabled,
            runs_total: row.runs_total,
            runs_passed: row.runs_passed,
            runs_failed: row.runs_failed,
            regressions_total: row.regressions_total,
            baselines_total: row.baselines_total,
            latest_run_at: row.latest_run_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ScenarioListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub enabled: Option<bool>,
    pub target_kind: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct RunListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct AllRunListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub verdict: Option<String>,
    pub regression: Option<bool>,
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
// Scenarios
// ---------------------------------------------------------------------

/// `GET /api/v1/performance/scenarios`.
#[utoipa::path(
    get,
    path = "/api/v1/performance/scenarios",
    tag = "performance",
    description = "List load test scenarios with their performance budgets, enabled first then by slug, optionally filtered by enabled flag and target kind. Requires permission performance:read.",
    params(ScenarioListQuery),
    responses((status = 200, description = "Scenario page", body = Envelope<Vec<LoadTestScenario>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_scenarios(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ScenarioListQuery>,
) -> Result<Json<Envelope<Vec<LoadTestScenario>>>, ApiError> {
    let caller = authorize(&state, &headers, "performance:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (scenarios, total) = service::list_scenarios(
        &state.pool,
        &caller,
        query.enabled,
        query.target_kind.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        scenarios.into_iter().map(LoadTestScenario::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/performance/scenarios`.
#[utoipa::path(
    post,
    path = "/api/v1/performance/scenarios",
    tag = "performance",
    description = "Create one load test scenario with its performance budget. A taken slug answers 409 PERFORMANCE_SLUG_ALREADY_EXISTS. Requires permission performance:manage.",
    request_body = LoadTestScenarioRequest,
    responses((status = 201, description = "Created scenario", body = Envelope<LoadTestScenario>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_scenario(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<LoadTestScenarioRequest>,
) -> Result<(StatusCode, Json<Envelope<LoadTestScenario>>), ApiError> {
    let caller = authorize(&state, &headers, "performance:manage").await?;
    let scenario =
        service::create_scenario(&state.pool, &caller, ScenarioInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(LoadTestScenario::from(scenario)),
    ))
}

/// `GET /api/v1/performance/scenarios/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/performance/scenarios/{id}",
    tag = "performance",
    description = "Get one load test scenario; another center scenario answers PERFORMANCE_SCENARIO_NOT_FOUND. Requires permission performance:read.",
    params(("id" = String, Path, description = "Scenario id")),
    responses((status = 200, description = "Scenario", body = Envelope<LoadTestScenario>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_scenario(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(scenario_id): Path<String>,
) -> Result<Json<Envelope<LoadTestScenario>>, ApiError> {
    let caller = authorize(&state, &headers, "performance:read").await?;
    let scenario = service::get_scenario(&state.pool, &caller, &scenario_id).await?;
    Ok(Envelope::ok(LoadTestScenario::from(scenario)))
}

/// `PUT /api/v1/performance/scenarios/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/performance/scenarios/{id}",
    tag = "performance",
    description = "Replace one load test scenario and its performance budget. Requires permission performance:manage.",
    params(("id" = String, Path, description = "Scenario id")),
    request_body = LoadTestScenarioRequest,
    responses((status = 200, description = "Updated scenario", body = Envelope<LoadTestScenario>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_scenario(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(scenario_id): Path<String>,
    Json(request): Json<LoadTestScenarioRequest>,
) -> Result<Json<Envelope<LoadTestScenario>>, ApiError> {
    let caller = authorize(&state, &headers, "performance:manage").await?;
    let scenario = service::update_scenario(
        &state.pool,
        &caller,
        &scenario_id,
        ScenarioInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(LoadTestScenario::from(scenario)))
}

/// `POST /api/v1/performance/scenarios/{id}/enable`.
#[utoipa::path(
    post,
    path = "/api/v1/performance/scenarios/{id}/enable",
    tag = "performance",
    description = "Enable one disabled scenario so runs can be recorded again. Other states answer 422 PERFORMANCE_INVALID_TRANSITION. Requires permission performance:manage.",
    params(("id" = String, Path, description = "Scenario id")),
    responses((status = 200, description = "Updated scenario", body = Envelope<LoadTestScenario>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn enable_scenario(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(scenario_id): Path<String>,
) -> Result<Json<Envelope<LoadTestScenario>>, ApiError> {
    let caller = authorize(&state, &headers, "performance:manage").await?;
    let scenario =
        service::set_scenario_enabled(&state.pool, &caller, &scenario_id, "enabled").await?;
    Ok(Envelope::ok(LoadTestScenario::from(scenario)))
}

/// `POST /api/v1/performance/scenarios/{id}/disable`.
#[utoipa::path(
    post,
    path = "/api/v1/performance/scenarios/{id}/disable",
    tag = "performance",
    description = "Disable one enabled scenario; recording runs then answers 422 PERFORMANCE_SCENARIO_DISABLED while history stays readable. Other states answer 422 PERFORMANCE_INVALID_TRANSITION. Requires permission performance:manage.",
    params(("id" = String, Path, description = "Scenario id")),
    responses((status = 200, description = "Updated scenario", body = Envelope<LoadTestScenario>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn disable_scenario(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(scenario_id): Path<String>,
) -> Result<Json<Envelope<LoadTestScenario>>, ApiError> {
    let caller = authorize(&state, &headers, "performance:manage").await?;
    let scenario =
        service::set_scenario_enabled(&state.pool, &caller, &scenario_id, "disabled").await?;
    Ok(Envelope::ok(LoadTestScenario::from(scenario)))
}

/// `DELETE /api/v1/performance/scenarios/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/performance/scenarios/{id}",
    tag = "performance",
    description = "Soft-delete one disabled scenario; recorded runs stay as history. Requires permission performance:manage.",
    params(("id" = String, Path, description = "Scenario id")),
    responses((status = 200, description = "Deleted scenario", body = Envelope<LoadTestScenario>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_scenario(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(scenario_id): Path<String>,
) -> Result<Json<Envelope<LoadTestScenario>>, ApiError> {
    let caller = authorize(&state, &headers, "performance:manage").await?;
    let scenario = service::delete_scenario(&state.pool, &caller, &scenario_id).await?;
    Ok(Envelope::ok(LoadTestScenario::from(scenario)))
}

// ---------------------------------------------------------------------
// Runs
// ---------------------------------------------------------------------

/// `GET /api/v1/performance/scenarios/{id}/runs`.
#[utoipa::path(
    get,
    path = "/api/v1/performance/scenarios/{id}/runs",
    tag = "performance",
    description = "List recorded runs of one scenario, newest first. Requires permission performance:read.",
    params(("id" = String, Path, description = "Scenario id"), RunListQuery),
    responses((status = 200, description = "Run page", body = Envelope<Vec<LoadTestRun>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_scenario_runs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(scenario_id): Path<String>,
    Query(query): Query<RunListQuery>,
) -> Result<Json<Envelope<Vec<LoadTestRun>>>, ApiError> {
    let caller = authorize(&state, &headers, "performance:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (runs, total) = service::list_scenario_runs(
        &state.pool,
        &caller,
        &scenario_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        runs.into_iter().map(LoadTestRun::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/performance/scenarios/{id}/runs`.
#[utoipa::path(
    post,
    path = "/api/v1/performance/scenarios/{id}/runs",
    tag = "performance",
    description = "Record one run result on an enabled scenario. The server computes the budget verdict and the regression flag versus the baseline run; markBaseline also moves the baseline to this run. A disabled scenario answers 422 PERFORMANCE_SCENARIO_DISABLED. No load is generated. Requires permission performance:manage.",
    params(("id" = String, Path, description = "Scenario id")),
    request_body = LoadTestRunRequest,
    responses((status = 201, description = "Recorded run with its verdict and regression flag", body = Envelope<LoadTestRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn record_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(scenario_id): Path<String>,
    Json(request): Json<LoadTestRunRequest>,
) -> Result<(StatusCode, Json<Envelope<LoadTestRun>>), ApiError> {
    let caller = authorize(&state, &headers, "performance:manage").await?;
    let run =
        service::record_run(&state.pool, &caller, &scenario_id, RunInput::from(request)).await?;
    Ok((StatusCode::CREATED, Envelope::ok(LoadTestRun::from(run))))
}

/// `GET /api/v1/performance/runs`.
#[utoipa::path(
    get,
    path = "/api/v1/performance/runs",
    tag = "performance",
    description = "List recorded runs across scenarios, regressions first, optionally filtered by verdict and regression flag. Requires permission performance:read.",
    params(AllRunListQuery),
    responses((status = 200, description = "Run page", body = Envelope<Vec<LoadTestRun>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_runs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AllRunListQuery>,
) -> Result<Json<Envelope<Vec<LoadTestRun>>>, ApiError> {
    let caller = authorize(&state, &headers, "performance:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (runs, total) = service::list_runs(
        &state.pool,
        &caller,
        query.verdict.as_deref(),
        query.regression,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        runs.into_iter().map(LoadTestRun::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/performance/runs/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/performance/runs/{id}",
    tag = "performance",
    description = "Get one recorded run; another center run answers PERFORMANCE_RUN_NOT_FOUND. Requires permission performance:read.",
    params(("id" = String, Path, description = "Run id")),
    responses((status = 200, description = "Run", body = Envelope<LoadTestRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
) -> Result<Json<Envelope<LoadTestRun>>, ApiError> {
    let caller = authorize(&state, &headers, "performance:read").await?;
    let run = service::get_run(&state.pool, &caller, &run_id).await?;
    Ok(Envelope::ok(LoadTestRun::from(run)))
}

/// `POST /api/v1/performance/runs/{id}/baseline`.
#[utoipa::path(
    post,
    path = "/api/v1/performance/runs/{id}/baseline",
    tag = "performance",
    description = "Mark one passed run as the baseline of its scenario, clearing the previous holder. A failed run or the current baseline answers 422 PERFORMANCE_INVALID_TRANSITION. Requires permission performance:manage.",
    params(("id" = String, Path, description = "Run id")),
    responses((status = 200, description = "Updated run", body = Envelope<LoadTestRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn mark_baseline(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
) -> Result<Json<Envelope<LoadTestRun>>, ApiError> {
    let caller = authorize(&state, &headers, "performance:manage").await?;
    let run = service::mark_baseline(&state.pool, &caller, &run_id).await?;
    Ok(Envelope::ok(LoadTestRun::from(run)))
}

/// `GET /api/v1/performance/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/performance/summary",
    tag = "performance",
    description = "Registry counts for the summary cards. Requires permission performance:read.",
    responses((status = 200, description = "Performance summary", body = Envelope<PerformanceSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn performance_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<PerformanceSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "performance:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(PerformanceSummary::from(summary)))
}
