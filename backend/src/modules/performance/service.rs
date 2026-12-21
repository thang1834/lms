//! Service layer for the performance and
//! load-testing registry (feature 82): load
//! test scenarios with performance budgets,
//! recorded run results and a deterministic
//! regression comparison against the scenario
//! baseline run. Handlers authenticate and
//! check the permission; this layer re-checks
//! the matrix role from the caller's roles, so
//! a custom role holding a permission alone
//! reaches nothing.
//!
//! Boundary: the registry never generates load
//! and calls no external service. A run is a
//! result staff or CI recorded after running a
//! load tool elsewhere (local, CI or staging);
//! nothing here runs against production. The
//! verdict is computed from the scenario
//! budget, and regression is flagged when p95
//! latency, error rate or throughput worsens
//! past the scenario tolerance versus the
//! baseline run.
//!
//! Assumptions pending the owner's word: the
//! target kinds, environments, budget defaults
//! (p95 500 ms, error rate 1%, regression
//! tolerance 10%), the regression semantics
//! and the roles.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::performance::repository::{
    self, RunFields, RunRow, ScenarioFields, ScenarioRow, SummaryRow,
};

pub const TARGET_KINDS: [&str; 5] = ["api", "web", "mobile", "desktop", "system"];
pub const ENVIRONMENTS: [&str; 3] = ["local", "ci", "staging"];
pub const RUN_SOURCES: [&str; 3] = ["manual", "ci", "import"];
pub const VERDICTS: [&str; 2] = ["passed", "failed"];

/// Roles that may read the registry.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage scenarios, record runs
/// and mark baselines.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

/// Authenticated caller with matrix roles, built
/// by the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn has_role(&self, roles: &[&str]) -> bool {
        self.roles.iter().any(|role| roles.contains(&role.as_str()))
    }

    fn is_reader(&self) -> bool {
        self.has_role(&READER_ROLES)
    }

    pub fn is_manager(&self) -> bool {
        self.has_role(&MANAGER_ROLES)
    }
}

fn require_reader(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_reader() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

fn require_manager(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_manager() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

// ---------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn scenario_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "PERFORMANCE_SCENARIO_NOT_FOUND",
        "The requested load test scenario does not exist.",
    )
}

fn run_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "PERFORMANCE_RUN_NOT_FOUND",
        "The requested load test run does not exist.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "PERFORMANCE_INVALID_TRANSITION",
        "The scenario or run cannot move to that state from its current state.",
    )
}

fn slug_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "PERFORMANCE_SLUG_ALREADY_EXISTS",
        "Another scenario of this center already uses that slug.",
    )
}

fn scenario_disabled() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "PERFORMANCE_SCENARIO_DISABLED",
        "The scenario is disabled; enable it before recording runs.",
    )
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

/// One load test scenario with its performance
/// budget, stated by staff.
pub struct ScenarioInput {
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

/// One run result recorded through the API.
pub struct RunInput {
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

// ---------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------

fn clean_label(value: &str, max: usize, message: &'static str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if cleaned.is_empty() || cleaned.chars().count() > max {
        return Err(ApiError::validation(message));
    }
    Ok(cleaned)
}

fn clean_optional(
    value: Option<String>,
    max: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if cleaned.is_empty() {
                Ok(None)
            } else if cleaned.chars().count() > max {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(cleaned))
            }
        }
    }
}

fn clean_choice(
    value: Option<String>,
    allowed: &[&str],
    default: &str,
    message: &'static str,
) -> Result<String, ApiError> {
    match value {
        None => Ok(default.to_string()),
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if allowed.contains(&cleaned.as_str()) {
                Ok(cleaned)
            } else {
                Err(ApiError::validation(message))
            }
        }
    }
}

fn clean_required_choice(
    value: &str,
    allowed: &[&str],
    message: &'static str,
) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if allowed.contains(&cleaned.as_str()) {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(message))
    }
}

fn clean_range(
    value: Option<i32>,
    default: i32,
    min: i32,
    max: i32,
    message: &'static str,
) -> Result<i32, ApiError> {
    let value = value.unwrap_or(default);
    if (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(ApiError::validation(message))
    }
}

fn parse_id(value: &str) -> Result<String, ApiError> {
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation("The id must be a UUID."))
    }
}

/// Scenario slugs are stable machine names:
/// lowercase letters, digits, underscores and
/// dashes, starting with a letter or digit.
pub fn clean_slug(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_ascii_lowercase();
    let valid = (2..=80).contains(&cleaned.chars().count())
        && cleaned
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
        && cleaned
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        && !cleaned.ends_with('_')
        && !cleaned.ends_with('-');
    if valid {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "slug must be 2-80 lowercase letters, digits, underscores or dashes.",
        ))
    }
}

/// Error rate in basis points, rounded half up;
/// the same inputs always give the same rate.
pub fn error_rate_bp(requests_total: i64, errors_total: i64) -> i32 {
    if requests_total <= 0 {
        return 0;
    }
    let scaled = errors_total.saturating_mul(10_000);
    let rounded = (scaled + requests_total / 2) / requests_total;
    i32::try_from(rounded.clamp(0, 10_000)).unwrap_or(10_000)
}

/// Signed change from a baseline value in basis
/// points; `None` when the baseline is zero, so
/// the comparison never divides by zero.
pub fn delta_bp(baseline: f64, current: f64) -> Option<i32> {
    if baseline <= 0.0 || !baseline.is_finite() || !current.is_finite() {
        return None;
    }
    let delta = ((current - baseline) / baseline * 10_000.0).round();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "delta is clamped to the i32 range before the cast"
    )]
    let clamped = delta.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
    Some(clamped)
}

/// The budget verdict of one run: passed only
/// when p95 (and p99 when budgeted) stay at or
/// under budget, the error rate stays at or
/// under its cap and throughput reaches its
/// floor when one is set.
pub fn verdict(
    p95_budget_ms: i32,
    p99_budget_ms: Option<i32>,
    max_error_rate_bp: i32,
    min_throughput_rps: Option<f64>,
    run: &RunInput,
    run_error_rate_bp: i32,
) -> &'static str {
    let p95_ok = run.p95_latency_ms <= f64::from(p95_budget_ms);
    let p99_ok = p99_budget_ms.is_none_or(|budget| run.p99_latency_ms <= f64::from(budget));
    let errors_ok = run_error_rate_bp <= max_error_rate_bp;
    let throughput_ok = min_throughput_rps.is_none_or(|floor| run.throughput_rps >= floor);
    if p95_ok && p99_ok && errors_ok && throughput_ok {
        "passed"
    } else {
        "failed"
    }
}

/// Whether one run regressed versus its
/// baseline past the tolerance: p95 latency up,
/// error rate up (absolute basis points) or
/// throughput down, each by more than the
/// tolerance. Deterministic for equal inputs.
pub fn is_regression(
    tolerance_bp: i32,
    p95_delta_bp: Option<i32>,
    throughput_delta_bp: Option<i32>,
    error_rate_delta_bp: Option<i32>,
) -> bool {
    p95_delta_bp.is_some_and(|delta| delta > tolerance_bp)
        || throughput_delta_bp.is_some_and(|delta| delta < -tolerance_bp)
        || error_rate_delta_bp.is_some_and(|delta| delta > tolerance_bp)
}

async fn validate_scenario_fields(
    pool: &PgPool,
    caller: &Caller,
    input: ScenarioInput,
    except_id: Option<&str>,
) -> Result<ScenarioFields, ApiError> {
    let slug = clean_slug(&input.slug)?;
    if repository::slug_taken(pool, &caller.center_id, &slug, except_id).await? {
        return Err(slug_already_exists());
    }
    let duration_seconds = clean_range(
        input.duration_seconds,
        300,
        10,
        86_400,
        "durationSeconds must be between 10 and 86400.",
    )?;
    let ramp_up_seconds = clean_range(
        input.ramp_up_seconds,
        60,
        0,
        3600,
        "rampUpSeconds must be between 0 and 3600.",
    )?;
    if ramp_up_seconds > duration_seconds {
        return Err(ApiError::validation(
            "rampUpSeconds must not exceed durationSeconds.",
        ));
    }
    let p95_budget_ms = clean_range(
        input.p95_budget_ms,
        500,
        1,
        600_000,
        "p95BudgetMs must be between 1 and 600000.",
    )?;
    if let Some(p99) = input.p99_budget_ms {
        if !(1..=600_000).contains(&p99) || p99 <= p95_budget_ms {
            return Err(ApiError::validation(
                "p99BudgetMs must be greater than p95BudgetMs.",
            ));
        }
    }
    if let Some(floor) = input.min_throughput_rps {
        if !floor.is_finite() || floor <= 0.0 {
            return Err(ApiError::validation(
                "minThroughputRps must be a positive number.",
            ));
        }
    }
    Ok(ScenarioFields {
        slug,
        name: clean_label(&input.name, 160, "name must be 1-160 characters.")?,
        description: clean_optional(
            input.description,
            500,
            "description must be at most 500 characters.",
        )?,
        target_kind: clean_choice(
            input.target_kind,
            &TARGET_KINDS,
            "api",
            "targetKind must be api, web, mobile, desktop or system.",
        )?,
        environment: clean_choice(
            input.environment,
            &ENVIRONMENTS,
            "staging",
            "environment must be local, ci or staging.",
        )?,
        virtual_users: clean_range(
            input.virtual_users,
            50,
            1,
            10_000,
            "virtualUsers must be between 1 and 10000.",
        )?,
        duration_seconds,
        ramp_up_seconds,
        p95_budget_ms,
        p99_budget_ms: input.p99_budget_ms,
        max_error_rate_bp: clean_range(
            input.max_error_rate_bp,
            100,
            0,
            10_000,
            "maxErrorRateBp must be between 0 and 10000.",
        )?,
        min_throughput_rps: input.min_throughput_rps,
        regression_tolerance_bp: clean_range(
            input.regression_tolerance_bp,
            1000,
            0,
            10_000,
            "regressionToleranceBp must be between 0 and 10000.",
        )?,
        enabled: input.enabled.unwrap_or(true),
    })
}

// ---------------------------------------------------------------------
// Scenarios
// ---------------------------------------------------------------------

pub async fn list_scenarios(
    pool: &PgPool,
    caller: &Caller,
    enabled: Option<bool>,
    target_kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ScenarioRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(target_kind) = target_kind {
        clean_required_choice(
            target_kind,
            &TARGET_KINDS,
            "targetKind must be api, web, mobile, desktop or system.",
        )?;
    }
    repository::list_scenarios(pool, &caller.center_id, enabled, target_kind, limit, offset).await
}

pub async fn get_scenario(
    pool: &PgPool,
    caller: &Caller,
    scenario_id: &str,
) -> Result<ScenarioRow, ApiError> {
    require_reader(caller)?;
    let scenario_id = parse_id(scenario_id).map_err(|_| scenario_not_found())?;
    repository::get_scenario(pool, &caller.center_id, &scenario_id)
        .await?
        .ok_or_else(scenario_not_found)
}

pub async fn create_scenario(
    pool: &PgPool,
    caller: &Caller,
    input: ScenarioInput,
) -> Result<ScenarioRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_scenario_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let scenario_id =
        repository::insert_scenario_tx(&mut tx, &caller.center_id, &caller.user_id, &fields)
            .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "performance.scenario_created",
        "load_test_scenario",
        &scenario_id,
        serde_json::json!({
            "targetKind": fields.target_kind,
            "environment": fields.environment,
            "virtualUsers": fields.virtual_users,
            "p95BudgetMs": fields.p95_budget_ms,
            "enabled": fields.enabled,
        }),
    )
    .await?;
    tx.commit().await?;
    get_scenario(pool, caller, &scenario_id).await
}

pub async fn update_scenario(
    pool: &PgPool,
    caller: &Caller,
    scenario_id: &str,
    input: ScenarioInput,
) -> Result<ScenarioRow, ApiError> {
    require_manager(caller)?;
    let scenario_id = parse_id(scenario_id).map_err(|_| scenario_not_found())?;
    if repository::get_scenario(pool, &caller.center_id, &scenario_id)
        .await?
        .is_none()
    {
        return Err(scenario_not_found());
    }
    let fields = validate_scenario_fields(pool, caller, input, Some(&scenario_id)).await?;
    let mut tx = pool.begin().await?;
    repository::update_scenario_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &scenario_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "performance.scenario_updated",
        "load_test_scenario",
        &scenario_id,
        serde_json::json!({
            "targetKind": fields.target_kind,
            "environment": fields.environment,
            "virtualUsers": fields.virtual_users,
            "p95BudgetMs": fields.p95_budget_ms,
            "enabled": fields.enabled,
        }),
    )
    .await?;
    tx.commit().await?;
    get_scenario(pool, caller, &scenario_id).await
}

/// Enables or disables one scenario; recording
/// runs requires an enabled scenario, while the
/// recorded history stays readable either way.
pub async fn set_scenario_enabled(
    pool: &PgPool,
    caller: &Caller,
    scenario_id: &str,
    target: &str,
) -> Result<ScenarioRow, ApiError> {
    let enabled = target == "enabled";
    require_manager(caller)?;
    let scenario_id = parse_id(scenario_id).map_err(|_| scenario_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_scenario_tx(&mut tx, &caller.center_id, &scenario_id)
        .await?
        .ok_or_else(scenario_not_found)?;
    if locked.enabled == enabled {
        return Err(invalid_transition());
    }
    repository::set_scenario_enabled_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &scenario_id,
        target,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        if enabled {
            "performance.scenario_enabled"
        } else {
            "performance.scenario_disabled"
        },
        "load_test_scenario",
        &scenario_id,
        serde_json::json!({
            "targetKind": locked.target_kind,
            "environment": locked.environment,
            "enabled": enabled,
        }),
    )
    .await?;
    tx.commit().await?;
    get_scenario(pool, caller, &scenario_id).await
}

/// Soft-deletes one disabled scenario; recorded
/// runs stay as history.
pub async fn delete_scenario(
    pool: &PgPool,
    caller: &Caller,
    scenario_id: &str,
) -> Result<ScenarioRow, ApiError> {
    require_manager(caller)?;
    let scenario_id = parse_id(scenario_id).map_err(|_| scenario_not_found())?;
    let scenario = get_scenario(pool, caller, &scenario_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_scenario_tx(&mut tx, &caller.center_id, &scenario_id)
        .await?
        .ok_or_else(scenario_not_found)?;
    if locked.enabled {
        return Err(invalid_transition());
    }
    repository::delete_scenario_tx(&mut tx, &caller.center_id, &caller.user_id, &scenario_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "performance.scenario_deleted",
        "load_test_scenario",
        &scenario_id,
        serde_json::json!({
            "targetKind": locked.target_kind,
            "environment": locked.environment,
            "enabled": locked.enabled,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(scenario)
}

// ---------------------------------------------------------------------
// Runs
// ---------------------------------------------------------------------

pub async fn list_scenario_runs(
    pool: &PgPool,
    caller: &Caller,
    scenario_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RunRow>, i64), ApiError> {
    require_reader(caller)?;
    let scenario = get_scenario(pool, caller, scenario_id).await?;
    repository::list_scenario_runs(pool, &caller.center_id, &scenario.id, limit, offset).await
}

pub async fn list_runs(
    pool: &PgPool,
    caller: &Caller,
    verdict_filter: Option<&str>,
    regression: Option<bool>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RunRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(verdict_filter) = verdict_filter {
        clean_required_choice(
            verdict_filter,
            &VERDICTS,
            "verdict must be passed or failed.",
        )?;
    }
    repository::list_runs(
        pool,
        &caller.center_id,
        verdict_filter,
        regression,
        limit,
        offset,
    )
    .await
}

pub async fn get_run(pool: &PgPool, caller: &Caller, run_id: &str) -> Result<RunRow, ApiError> {
    require_reader(caller)?;
    let run_id = parse_id(run_id).map_err(|_| run_not_found())?;
    repository::get_run(pool, &caller.center_id, &run_id)
        .await?
        .ok_or_else(run_not_found)
}

fn validate_run_input(input: &RunInput) -> Result<(), ApiError> {
    if input.requests_total < 1 {
        return Err(ApiError::validation("requestsTotal must be at least 1."));
    }
    let errors_total = input.errors_total.unwrap_or(0);
    if errors_total < 0 || errors_total > input.requests_total {
        return Err(ApiError::validation(
            "errorsTotal must be between 0 and requestsTotal.",
        ));
    }
    let latencies = [
        input.avg_latency_ms,
        input.p50_latency_ms,
        input.p95_latency_ms,
        input.p99_latency_ms,
        input.max_latency_ms,
    ];
    if latencies
        .iter()
        .any(|value| !value.is_finite() || *value < 0.0)
        || !input.throughput_rps.is_finite()
        || input.throughput_rps < 0.0
    {
        return Err(ApiError::validation(
            "latencies and throughputRps must be finite, non-negative numbers.",
        ));
    }
    if input.p50_latency_ms > input.p95_latency_ms
        || input.p95_latency_ms > input.p99_latency_ms
        || input.p99_latency_ms > input.max_latency_ms
    {
        return Err(ApiError::validation(
            "latencies must satisfy p50 <= p95 <= p99 <= max.",
        ));
    }
    Ok(())
}

/// Records one run on an enabled scenario: the
/// verdict comes from the scenario budget, the
/// regression flag and deltas from the baseline
/// run, all in the same transaction as the
/// audit row. `markBaseline` also moves the
/// baseline flag to this run.
pub async fn record_run(
    pool: &PgPool,
    caller: &Caller,
    scenario_id: &str,
    input: RunInput,
) -> Result<RunRow, ApiError> {
    require_manager(caller)?;
    validate_run_input(&input)?;
    let source = clean_choice(
        input.source.clone(),
        &RUN_SOURCES,
        "manual",
        "source must be manual, ci or import.",
    )?;
    let commit_sha = clean_optional(input.commit_sha.clone(), 64, "commitSha is too long.")?;
    if let Some(sha) = &commit_sha {
        if sha.chars().count() < 4 {
            return Err(ApiError::validation(
                "commitSha must be at least 4 characters.",
            ));
        }
    }
    let scenario_id = parse_id(scenario_id).map_err(|_| scenario_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_scenario_tx(&mut tx, &caller.center_id, &scenario_id)
        .await?
        .ok_or_else(scenario_not_found)?;
    if !locked.enabled {
        return Err(scenario_disabled());
    }
    let errors_total = input.errors_total.unwrap_or(0);
    let run_error_rate_bp = error_rate_bp(input.requests_total, errors_total);
    let run_verdict = verdict(
        locked.p95_budget_ms,
        locked.p99_budget_ms,
        locked.max_error_rate_bp,
        locked.min_throughput_rps,
        &input,
        run_error_rate_bp,
    );
    let baseline =
        repository::lock_baseline_run_tx(&mut tx, &caller.center_id, &scenario_id).await?;
    let (baseline_run_id, p95_delta, throughput_delta, error_rate_delta) = match &baseline {
        Some(baseline) => (
            Some(baseline.id.clone()),
            delta_bp(baseline.p95_latency_ms, input.p95_latency_ms),
            delta_bp(baseline.throughput_rps, input.throughput_rps),
            Some(run_error_rate_bp - baseline.error_rate_bp),
        ),
        None => (None, None, None, None),
    };
    let regression = is_regression(
        locked.regression_tolerance_bp,
        p95_delta,
        throughput_delta,
        error_rate_delta,
    );
    let fields = RunFields {
        source: source.clone(),
        verdict: run_verdict.to_string(),
        baseline_run_id,
        regression,
        requests_total: input.requests_total,
        errors_total,
        error_rate_bp: run_error_rate_bp,
        throughput_rps: input.throughput_rps,
        avg_latency_ms: input.avg_latency_ms,
        p50_latency_ms: input.p50_latency_ms,
        p95_latency_ms: input.p95_latency_ms,
        p99_latency_ms: input.p99_latency_ms,
        max_latency_ms: input.max_latency_ms,
        duration_seconds: clean_range(
            input.duration_seconds,
            locked.duration_seconds,
            1,
            86_400,
            "durationSeconds must be between 1 and 86400.",
        )?,
        virtual_users: clean_range(
            input.virtual_users,
            locked.virtual_users,
            1,
            10_000,
            "virtualUsers must be between 1 and 10000.",
        )?,
        commit_sha,
        p95_delta_bp: p95_delta,
        throughput_delta_bp: throughput_delta,
        error_rate_delta_bp: error_rate_delta,
    };
    let run_id = repository::insert_run_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &scenario_id,
        &fields,
    )
    .await?;
    let mark_baseline = input.mark_baseline.unwrap_or(false);
    if mark_baseline {
        repository::set_baseline_tx(&mut tx, &caller.center_id, &scenario_id, &run_id).await?;
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "performance.run_recorded",
        "load_test_run",
        &run_id,
        serde_json::json!({
            "targetKind": locked.target_kind,
            "environment": locked.environment,
            "source": source,
            "verdict": run_verdict,
            "regression": regression,
            "errorRateBp": run_error_rate_bp,
            "requestsTotal": input.requests_total,
            "markedBaseline": mark_baseline,
        }),
    )
    .await?;
    tx.commit().await?;
    get_run(pool, caller, &run_id).await
}

/// Marks one passed run as the baseline of its
/// scenario, clearing the previous holder.
pub async fn mark_baseline(
    pool: &PgPool,
    caller: &Caller,
    run_id: &str,
) -> Result<RunRow, ApiError> {
    require_manager(caller)?;
    let run_id = parse_id(run_id).map_err(|_| run_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_run_tx(&mut tx, &caller.center_id, &run_id)
        .await?
        .ok_or_else(run_not_found)?;
    if locked.is_baseline || locked.verdict != "passed" {
        return Err(invalid_transition());
    }
    // Serialize against concurrent run recording
    // on the same scenario.
    repository::lock_scenario_tx(&mut tx, &caller.center_id, &locked.scenario_id).await?;
    repository::set_baseline_tx(&mut tx, &caller.center_id, &locked.scenario_id, &run_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "performance.baseline_marked",
        "load_test_run",
        &run_id,
        serde_json::json!({ "verdict": locked.verdict }),
    )
    .await?;
    tx.commit().await?;
    get_run(pool, caller, &run_id).await
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(p95: f64, p99: f64, throughput: f64) -> RunInput {
        RunInput {
            source: None,
            requests_total: 10_000,
            errors_total: Some(50),
            throughput_rps: throughput,
            avg_latency_ms: 100.0,
            p50_latency_ms: 120.0,
            p95_latency_ms: p95,
            p99_latency_ms: p99,
            max_latency_ms: 2_000.0,
            duration_seconds: None,
            virtual_users: None,
            commit_sha: None,
            mark_baseline: None,
        }
    }

    #[test]
    fn slug_validation() {
        assert_eq!(clean_slug(" Login_Load_Test ").unwrap(), "login_load_test");
        assert_eq!(clean_slug("api-smoke").unwrap(), "api-smoke");
        assert!(clean_slug("_private").is_err());
        assert!(clean_slug("trailing-").is_err());
        assert!(clean_slug("có dấu").is_err());
        assert!(clean_slug("x").is_err());
    }

    #[test]
    fn error_rate_rounds_half_up() {
        assert_eq!(error_rate_bp(10_000, 50), 50);
        assert_eq!(error_rate_bp(3, 1), 3333);
        assert_eq!(error_rate_bp(8, 1), 1250);
        assert_eq!(error_rate_bp(10_000, 0), 0);
        assert_eq!(error_rate_bp(10_000, 10_000), 10_000);
        assert_eq!(error_rate_bp(0, 0), 0);
    }

    #[test]
    fn verdict_uses_every_budget() {
        // p95 400 <= 500, p99 800 <= 1000,
        // error rate 50bp <= 100bp, throughput
        // 120 >= 100: passed.
        assert_eq!(
            verdict(
                500,
                Some(1000),
                100,
                Some(100.0),
                &run(400.0, 800.0, 120.0),
                50
            ),
            "passed"
        );
        // Exactly at budget still passes.
        assert_eq!(
            verdict(
                500,
                Some(1000),
                100,
                Some(100.0),
                &run(500.0, 1000.0, 100.0),
                100
            ),
            "passed"
        );
        // Each budget alone can fail the run.
        assert_eq!(
            verdict(
                500,
                Some(1000),
                100,
                Some(100.0),
                &run(501.0, 800.0, 120.0),
                50
            ),
            "failed"
        );
        assert_eq!(
            verdict(
                500,
                Some(1000),
                100,
                Some(100.0),
                &run(400.0, 1001.0, 120.0),
                50
            ),
            "failed"
        );
        assert_eq!(
            verdict(
                500,
                Some(1000),
                100,
                Some(100.0),
                &run(400.0, 800.0, 120.0),
                101
            ),
            "failed"
        );
        assert_eq!(
            verdict(
                500,
                Some(1000),
                100,
                Some(100.0),
                &run(400.0, 800.0, 99.0),
                50
            ),
            "failed"
        );
        // Optional budgets never fail the run.
        assert_eq!(
            verdict(500, None, 100, None, &run(400.0, 9_999.0, 1.0), 50),
            "passed"
        );
    }

    #[test]
    fn regression_past_tolerance_only() {
        // Tolerance 10% = 1000bp.
        assert!(!is_regression(1000, Some(1000), Some(-1000), Some(1000)));
        assert!(is_regression(1000, Some(1001), None, None));
        assert!(is_regression(1000, None, Some(-1001), None));
        assert!(is_regression(1000, None, None, Some(1001)));
        // Improvements and missing deltas never
        // regress.
        assert!(!is_regression(1000, Some(-5000), Some(5000), Some(-500)));
        assert!(!is_regression(1000, None, None, None));
        // Delta arithmetic is deterministic and
        // zero baselines yield no delta.
        assert_eq!(delta_bp(400.0, 440.0), Some(1000));
        assert_eq!(delta_bp(400.0, 360.0), Some(-1000));
        assert_eq!(delta_bp(0.0, 10.0), None);
    }
}

/// Database-backed scenario tests. They are
/// ignored in the plain unit run and executed by
/// the CI `Integration (real PostgreSQL)` job
/// against its ephemeral database
/// (`DATABASE_URL`), where startup has already
/// applied every migration. Each test seeds its
/// own center so tests stay parallel-safe.
#[cfg(test)]
mod integration_tests {
    use super::*;

    #[expect(
        clippy::struct_field_names,
        reason = "every fixture field is the id of the seeded row it names"
    )]
    struct Fixture {
        center_id: String,
        manager_id: String,
        coordinator_id: String,
    }

    async fn pool() -> PgPool {
        let url = std::env::var("DATABASE_URL")
            .expect("DATABASE_URL must point at the CI PostgreSQL service");
        PgPool::connect(&url).await.expect("connect test database")
    }

    async fn insert_id(pool: &PgPool, sql: &str, binds: &[&str]) -> String {
        let mut query = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_string()));
        for bind in binds {
            query = query.bind(*bind);
        }
        query.fetch_one(pool).await.expect("seed insert")
    }

    async fn seed(pool: &PgPool) -> Fixture {
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("performance-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Performance Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [
            ("manager", "ACADEMIC_MANAGER"),
            ("coordinator", "CLASS_COORDINATOR"),
        ] {
            let email = format!("{name}-{suffix}@example.com");
            let user_id = insert_id(
                pool,
                "INSERT INTO users \
                     (center_id, email, password_hash, full_name) \
                 VALUES ($1::uuid, $2, 'test-only', $3) \
                 RETURNING id::text",
                &[&center_id, &email, name],
            )
            .await;
            sqlx::query(
                "INSERT INTO user_roles (user_id, role_id) \
                 SELECT $1::uuid, id FROM roles WHERE code = $2",
            )
            .bind(&user_id)
            .bind(role)
            .execute(pool)
            .await
            .expect("seed role");
            user_ids.push(user_id);
        }
        Fixture {
            center_id,
            manager_id: user_ids[0].clone(),
            coordinator_id: user_ids[1].clone(),
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, role: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec![role.to_string()],
        }
    }

    fn scenario_input(slug: &str) -> ScenarioInput {
        ScenarioInput {
            slug: slug.to_string(),
            name: "Login load test".to_string(),
            description: None,
            target_kind: Some("api".to_string()),
            environment: Some("staging".to_string()),
            virtual_users: Some(50),
            duration_seconds: Some(300),
            ramp_up_seconds: Some(60),
            p95_budget_ms: Some(500),
            p99_budget_ms: Some(1000),
            max_error_rate_bp: Some(100),
            min_throughput_rps: Some(100.0),
            regression_tolerance_bp: Some(1000),
            enabled: None,
        }
    }

    fn run_input(p95: f64) -> RunInput {
        RunInput {
            source: Some("ci".to_string()),
            requests_total: 10_000,
            errors_total: Some(50),
            throughput_rps: 120.0,
            avg_latency_ms: 100.0,
            p50_latency_ms: 120.0,
            p95_latency_ms: p95,
            p99_latency_ms: 800.0,
            max_latency_ms: 2_000.0,
            duration_seconds: None,
            virtual_users: None,
            commit_sha: Some("abc1234".to_string()),
            mark_baseline: Some(false),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn verdict_baseline_and_regression_flow() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // Coordinators read but never manage.
        let denied = create_scenario(&pool, &coordinator, scenario_input("login_load"))
            .await
            .expect_err("coordinator cannot manage scenarios");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let scenario = create_scenario(&pool, &manager, scenario_input("login_load"))
            .await
            .expect("create scenario");
        assert!(scenario.enabled);
        let duplicate = create_scenario(&pool, &manager, scenario_input("login_load"))
            .await
            .expect_err("duplicate slug rejected");
        assert_eq!(duplicate.code, "PERFORMANCE_SLUG_ALREADY_EXISTS");

        // A run inside every budget passes and
        // becomes the baseline.
        let baseline = record_run(
            &pool,
            &manager,
            &scenario.id,
            RunInput {
                mark_baseline: Some(true),
                ..run_input(400.0)
            },
        )
        .await
        .expect("record baseline run");
        assert_eq!(baseline.verdict, "passed");
        assert!(baseline.is_baseline);
        assert!(!baseline.regression);
        assert_eq!(baseline.error_rate_bp, 50);

        // Within tolerance (+5% p95): still
        // passed, no regression.
        let steady = record_run(&pool, &manager, &scenario.id, run_input(420.0))
            .await
            .expect("record steady run");
        assert_eq!(steady.verdict, "passed");
        assert!(!steady.regression);
        assert_eq!(steady.p95_delta_bp, Some(500));
        assert_eq!(
            steady.baseline_run_id.as_deref(),
            Some(baseline.id.as_str())
        );

        // Past tolerance (+20% p95) but still
        // inside budget: passed with regression.
        let regressed = record_run(&pool, &manager, &scenario.id, run_input(480.0))
            .await
            .expect("record regressed run");
        assert_eq!(regressed.verdict, "passed");
        assert!(regressed.regression);

        // Over budget: failed, and a failed run
        // cannot become the baseline.
        let failed = record_run(&pool, &manager, &scenario.id, run_input(600.0))
            .await
            .expect("record failed run");
        assert_eq!(failed.verdict, "failed");
        let blocked = mark_baseline(&pool, &manager, &failed.id)
            .await
            .expect_err("failed run cannot be baseline");
        assert_eq!(blocked.code, "PERFORMANCE_INVALID_TRANSITION");

        // Moving the baseline clears the old one.
        let moved = mark_baseline(&pool, &manager, &steady.id)
            .await
            .expect("move baseline");
        assert!(moved.is_baseline);
        let old = get_run(&pool, &manager, &baseline.id)
            .await
            .expect("old baseline readable");
        assert!(!old.is_baseline);

        // Disabling stops recording; deletion
        // needs a disabled scenario.
        let blocked = delete_scenario(&pool, &manager, &scenario.id)
            .await
            .expect_err("enabled scenario cannot be deleted");
        assert_eq!(blocked.code, "PERFORMANCE_INVALID_TRANSITION");
        let scenario = set_scenario_enabled(&pool, &manager, &scenario.id, "disabled")
            .await
            .expect("disable scenario");
        assert!(!scenario.enabled);
        let blocked = record_run(&pool, &manager, &scenario.id, run_input(400.0))
            .await
            .expect_err("disabled scenario rejects runs");
        assert_eq!(blocked.code, "PERFORMANCE_SCENARIO_DISABLED");
        delete_scenario(&pool, &manager, &scenario.id)
            .await
            .expect("delete disabled scenario");
        let gone = get_scenario(&pool, &manager, &scenario.id)
            .await
            .expect_err("deleted scenario hidden");
        assert_eq!(gone.code, "PERFORMANCE_SCENARIO_NOT_FOUND");

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.scenarios_total, 0);
        assert_eq!(summary.runs_total, 4);
        assert_eq!(summary.runs_passed, 3);
        assert_eq!(summary.runs_failed, 1);
        assert_eq!(summary.regressions_total, 2);
        assert_eq!(summary.baselines_total, 1);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn other_center_is_isolated() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let other_manager = caller(&other, &other.manager_id, "ACADEMIC_MANAGER");

        let scenario = create_scenario(&pool, &manager, scenario_input("login_load"))
            .await
            .expect("create scenario");
        let run = record_run(
            &pool,
            &manager,
            &scenario.id,
            RunInput {
                mark_baseline: Some(true),
                ..run_input(400.0)
            },
        )
        .await
        .expect("record run");

        let hidden = get_scenario(&pool, &other_manager, &scenario.id)
            .await
            .expect_err("other center cannot see the scenario");
        assert_eq!(hidden.code, "PERFORMANCE_SCENARIO_NOT_FOUND");
        let hidden = get_run(&pool, &other_manager, &run.id)
            .await
            .expect_err("other center cannot see the run");
        assert_eq!(hidden.code, "PERFORMANCE_RUN_NOT_FOUND");

        // The same slug is free in the other
        // center.
        create_scenario(&pool, &other_manager, scenario_input("login_load"))
            .await
            .expect("same slug in other center");
    }
}
