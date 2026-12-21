//! SQL repository for the performance and
//! load-testing registry (feature 82): every
//! query is scoped by the caller's `center_id`,
//! and writes run inside the service
//! transaction together with their audit rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

/// One load test scenario of a center, with its
/// performance budget and run rollups.
#[derive(Debug, Clone)]
pub struct ScenarioRow {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub target_kind: String,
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

/// One recorded load test run with its verdict
/// and baseline comparison.
#[derive(Debug, Clone)]
pub struct RunRow {
    pub id: String,
    pub scenario_id: String,
    pub scenario_slug: Option<String>,
    pub scenario_name: Option<String>,
    pub source: String,
    pub verdict: String,
    pub is_baseline: bool,
    pub baseline_run_id: Option<String>,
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

/// Registry counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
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

const SCENARIO_COLUMNS: &str = "s.id::text AS id, s.slug, s.name, \
    s.description, s.target_kind, s.environment, \
    s.virtual_users, s.duration_seconds, \
    s.ramp_up_seconds, s.p95_budget_ms, \
    s.p99_budget_ms, s.max_error_rate_bp, \
    s.min_throughput_rps, s.regression_tolerance_bp, \
    s.enabled, \
    (SELECT count(*) FROM load_test_runs r \
     WHERE r.scenario_id = s.id) AS runs_total, \
    (SELECT count(*) FROM load_test_runs r \
     WHERE r.scenario_id = s.id \
       AND r.verdict = 'passed') AS runs_passed, \
    (SELECT count(*) FROM load_test_runs r \
     WHERE r.scenario_id = s.id \
       AND r.verdict = 'failed') AS runs_failed, \
    (SELECT count(*) FROM load_test_runs r \
     WHERE r.scenario_id = s.id AND r.regression) \
        AS regressions_total, \
    (SELECT r.id::text FROM load_test_runs r \
     WHERE r.scenario_id = s.id AND r.is_baseline \
     LIMIT 1) AS baseline_run_id, \
    (SELECT r.verdict FROM load_test_runs r \
     WHERE r.scenario_id = s.id \
     ORDER BY r.recorded_at DESC, r.created_at DESC, r.id DESC \
     LIMIT 1) AS latest_verdict, \
    (SELECT r.p95_latency_ms FROM load_test_runs r \
     WHERE r.scenario_id = s.id \
     ORDER BY r.recorded_at DESC, r.created_at DESC, r.id DESC \
     LIMIT 1) AS latest_p95_latency_ms, \
    (SELECT max(r.recorded_at)::text \
     FROM load_test_runs r \
     WHERE r.scenario_id = s.id) AS latest_run_at, \
    u.full_name AS created_by_name, \
    s.created_at::text AS created_at, \
    s.updated_at::text AS updated_at";

const SCENARIO_FROM: &str = "FROM load_test_scenarios s \
    LEFT JOIN users u ON u.id = s.created_by";

const RUN_COLUMNS: &str = "r.id::text AS id, \
    r.scenario_id::text AS scenario_id, \
    s.slug AS scenario_slug, s.name AS scenario_name, \
    r.source, r.verdict, r.is_baseline, \
    r.baseline_run_id::text AS baseline_run_id, \
    r.regression, r.requests_total, r.errors_total, \
    r.error_rate_bp, r.throughput_rps, \
    r.avg_latency_ms, r.p50_latency_ms, \
    r.p95_latency_ms, r.p99_latency_ms, \
    r.max_latency_ms, r.duration_seconds, \
    r.virtual_users, r.commit_sha, r.p95_delta_bp, \
    r.throughput_delta_bp, r.error_rate_delta_bp, \
    r.recorded_at::text AS recorded_at, \
    u.full_name AS recorded_by_name, \
    r.created_at::text AS created_at";

const RUN_FROM: &str = "FROM load_test_runs r \
    LEFT JOIN load_test_scenarios s ON s.id = r.scenario_id \
    LEFT JOIN users u ON u.id = r.created_by";

fn scenario_from_row(row: &sqlx::postgres::PgRow) -> Result<ScenarioRow, ApiError> {
    Ok(ScenarioRow {
        id: row.try_get("id")?,
        slug: row.try_get("slug")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        target_kind: row.try_get("target_kind")?,
        environment: row.try_get("environment")?,
        virtual_users: row.try_get("virtual_users")?,
        duration_seconds: row.try_get("duration_seconds")?,
        ramp_up_seconds: row.try_get("ramp_up_seconds")?,
        p95_budget_ms: row.try_get("p95_budget_ms")?,
        p99_budget_ms: row.try_get("p99_budget_ms")?,
        max_error_rate_bp: row.try_get("max_error_rate_bp")?,
        min_throughput_rps: row.try_get("min_throughput_rps")?,
        regression_tolerance_bp: row.try_get("regression_tolerance_bp")?,
        enabled: row.try_get("enabled")?,
        runs_total: row.try_get("runs_total")?,
        runs_passed: row.try_get("runs_passed")?,
        runs_failed: row.try_get("runs_failed")?,
        regressions_total: row.try_get("regressions_total")?,
        baseline_run_id: row.try_get("baseline_run_id")?,
        latest_verdict: row.try_get("latest_verdict")?,
        latest_p95_latency_ms: row.try_get("latest_p95_latency_ms")?,
        latest_run_at: row.try_get("latest_run_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn run_from_row(row: &sqlx::postgres::PgRow) -> Result<RunRow, ApiError> {
    Ok(RunRow {
        id: row.try_get("id")?,
        scenario_id: row.try_get("scenario_id")?,
        scenario_slug: row.try_get("scenario_slug")?,
        scenario_name: row.try_get("scenario_name")?,
        source: row.try_get("source")?,
        verdict: row.try_get("verdict")?,
        is_baseline: row.try_get("is_baseline")?,
        baseline_run_id: row.try_get("baseline_run_id")?,
        regression: row.try_get("regression")?,
        requests_total: row.try_get("requests_total")?,
        errors_total: row.try_get("errors_total")?,
        error_rate_bp: row.try_get("error_rate_bp")?,
        throughput_rps: row.try_get("throughput_rps")?,
        avg_latency_ms: row.try_get("avg_latency_ms")?,
        p50_latency_ms: row.try_get("p50_latency_ms")?,
        p95_latency_ms: row.try_get("p95_latency_ms")?,
        p99_latency_ms: row.try_get("p99_latency_ms")?,
        max_latency_ms: row.try_get("max_latency_ms")?,
        duration_seconds: row.try_get("duration_seconds")?,
        virtual_users: row.try_get("virtual_users")?,
        commit_sha: row.try_get("commit_sha")?,
        p95_delta_bp: row.try_get("p95_delta_bp")?,
        throughput_delta_bp: row.try_get("throughput_delta_bp")?,
        error_rate_delta_bp: row.try_get("error_rate_delta_bp")?,
        recorded_at: row.try_get("recorded_at")?,
        recorded_by_name: row.try_get("recorded_by_name")?,
        created_at: row.try_get("created_at")?,
    })
}

/// Whether another live scenario of this center
/// already uses the slug.
pub async fn slug_taken(
    pool: &PgPool,
    center_id: &str,
    slug: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM load_test_scenarios \
         WHERE center_id = $1::uuid AND slug = $2 \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR id <> $3::uuid)",
    )
    .bind(center_id)
    .bind(slug)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_scenarios(
    pool: &PgPool,
    center_id: &str,
    enabled: Option<bool>,
    target_kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ScenarioRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM load_test_scenarios \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::boolean IS NULL OR enabled = $2) \
           AND ($3::text IS NULL OR target_kind = $3)",
    )
    .bind(center_id)
    .bind(enabled)
    .bind(target_kind)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SCENARIO_COLUMNS} {SCENARIO_FROM} \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND ($2::boolean IS NULL OR s.enabled = $2) \
           AND ($3::text IS NULL OR s.target_kind = $3) \
         ORDER BY s.enabled DESC, s.slug ASC, s.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(enabled)
    .bind(target_kind)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut scenarios = Vec::with_capacity(rows.len());
    for row in &rows {
        scenarios.push(scenario_from_row(row)?);
    }
    Ok((scenarios, total))
}

pub async fn get_scenario(
    pool: &PgPool,
    center_id: &str,
    scenario_id: &str,
) -> Result<Option<ScenarioRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SCENARIO_COLUMNS} {SCENARIO_FROM} \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL"
    )))
    .bind(scenario_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(scenario_from_row).transpose()
}

/// Validated scenario fields ready to persist.
pub struct ScenarioFields {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub target_kind: String,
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
}

pub async fn insert_scenario_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &ScenarioFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO load_test_scenarios \
             (center_id, slug, name, description, \
              target_kind, environment, virtual_users, \
              duration_seconds, ramp_up_seconds, \
              p95_budget_ms, p99_budget_ms, \
              max_error_rate_bp, min_throughput_rps, \
              regression_tolerance_bp, enabled, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, \
                 $9, $10, $11, $12, $13, $14, $15, \
                 $16::uuid, $16::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.slug)
    .bind(&fields.name)
    .bind(&fields.description)
    .bind(&fields.target_kind)
    .bind(&fields.environment)
    .bind(fields.virtual_users)
    .bind(fields.duration_seconds)
    .bind(fields.ramp_up_seconds)
    .bind(fields.p95_budget_ms)
    .bind(fields.p99_budget_ms)
    .bind(fields.max_error_rate_bp)
    .bind(fields.min_throughput_rps)
    .bind(fields.regression_tolerance_bp)
    .bind(fields.enabled)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_scenario_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    scenario_id: &str,
    fields: &ScenarioFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE load_test_scenarios SET \
             slug = $3, name = $4, description = $5, \
             target_kind = $6, environment = $7, \
             virtual_users = $8, duration_seconds = $9, \
             ramp_up_seconds = $10, p95_budget_ms = $11, \
             p99_budget_ms = $12, max_error_rate_bp = $13, \
             min_throughput_rps = $14, \
             regression_tolerance_bp = $15, \
             enabled = $16, updated_at = now(), \
             updated_by = $17::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(scenario_id)
    .bind(center_id)
    .bind(&fields.slug)
    .bind(&fields.name)
    .bind(&fields.description)
    .bind(&fields.target_kind)
    .bind(&fields.environment)
    .bind(fields.virtual_users)
    .bind(fields.duration_seconds)
    .bind(fields.ramp_up_seconds)
    .bind(fields.p95_budget_ms)
    .bind(fields.p99_budget_ms)
    .bind(fields.max_error_rate_bp)
    .bind(fields.min_throughput_rps)
    .bind(fields.regression_tolerance_bp)
    .bind(fields.enabled)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one scenario row and returns its budget
/// settings, so run recording and baseline
/// marking serialize per scenario.
pub struct LockedScenario {
    pub enabled: bool,
    pub target_kind: String,
    pub environment: String,
    pub virtual_users: i32,
    pub duration_seconds: i32,
    pub p95_budget_ms: i32,
    pub p99_budget_ms: Option<i32>,
    pub max_error_rate_bp: i32,
    pub min_throughput_rps: Option<f64>,
    pub regression_tolerance_bp: i32,
}

pub async fn lock_scenario_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    scenario_id: &str,
) -> Result<Option<LockedScenario>, ApiError> {
    let row = sqlx::query(
        "SELECT enabled, target_kind, environment, \
                virtual_users, duration_seconds, \
                p95_budget_ms, p99_budget_ms, \
                max_error_rate_bp, min_throughput_rps, \
                regression_tolerance_bp \
         FROM load_test_scenarios \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(scenario_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedScenario {
            enabled: row.try_get("enabled")?,
            target_kind: row.try_get("target_kind")?,
            environment: row.try_get("environment")?,
            virtual_users: row.try_get("virtual_users")?,
            duration_seconds: row.try_get("duration_seconds")?,
            p95_budget_ms: row.try_get("p95_budget_ms")?,
            p99_budget_ms: row.try_get("p99_budget_ms")?,
            max_error_rate_bp: row.try_get("max_error_rate_bp")?,
            min_throughput_rps: row.try_get("min_throughput_rps")?,
            regression_tolerance_bp: row.try_get("regression_tolerance_bp")?,
        })
    })
    .transpose()
}

pub async fn set_scenario_enabled_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    scenario_id: &str,
    target: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE load_test_scenarios \
         SET enabled = ($3 = 'enabled'), \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(scenario_id)
    .bind(center_id)
    .bind(target)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_scenario_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    scenario_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE load_test_scenarios SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(scenario_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The baseline run of one scenario, if any,
/// locked for the regression comparison.
pub struct BaselineRun {
    pub id: String,
    pub error_rate_bp: i32,
    pub throughput_rps: f64,
    pub p95_latency_ms: f64,
}

pub async fn lock_baseline_run_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    scenario_id: &str,
) -> Result<Option<BaselineRun>, ApiError> {
    let row = sqlx::query(
        "SELECT id::text AS id, error_rate_bp, \
                throughput_rps, p95_latency_ms \
         FROM load_test_runs \
         WHERE center_id = $1::uuid AND scenario_id = $2::uuid \
           AND is_baseline \
         FOR UPDATE",
    )
    .bind(center_id)
    .bind(scenario_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(BaselineRun {
            id: row.try_get("id")?,
            error_rate_bp: row.try_get("error_rate_bp")?,
            throughput_rps: row.try_get("throughput_rps")?,
            p95_latency_ms: row.try_get("p95_latency_ms")?,
        })
    })
    .transpose()
}

pub async fn list_scenario_runs(
    pool: &PgPool,
    center_id: &str,
    scenario_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RunRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM load_test_runs \
         WHERE center_id = $1::uuid AND scenario_id = $2::uuid",
    )
    .bind(center_id)
    .bind(scenario_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} {RUN_FROM} \
         WHERE r.center_id = $1::uuid AND r.scenario_id = $2::uuid \
         ORDER BY r.recorded_at DESC, r.created_at DESC, r.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(scenario_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut runs = Vec::with_capacity(rows.len());
    for row in &rows {
        runs.push(run_from_row(row)?);
    }
    Ok((runs, total))
}

pub async fn list_runs(
    pool: &PgPool,
    center_id: &str,
    verdict: Option<&str>,
    regression: Option<bool>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RunRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM load_test_runs \
         WHERE center_id = $1::uuid \
           AND ($2::text IS NULL OR verdict = $2) \
           AND ($3::boolean IS NULL OR regression = $3)",
    )
    .bind(center_id)
    .bind(verdict)
    .bind(regression)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} {RUN_FROM} \
         WHERE r.center_id = $1::uuid \
           AND ($2::text IS NULL OR r.verdict = $2) \
           AND ($3::boolean IS NULL OR r.regression = $3) \
         ORDER BY r.regression DESC, r.recorded_at DESC, r.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(verdict)
    .bind(regression)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut runs = Vec::with_capacity(rows.len());
    for row in &rows {
        runs.push(run_from_row(row)?);
    }
    Ok((runs, total))
}

pub async fn get_run(
    pool: &PgPool,
    center_id: &str,
    run_id: &str,
) -> Result<Option<RunRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} {RUN_FROM} \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid"
    )))
    .bind(run_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(run_from_row).transpose()
}

/// Validated run fields with the computed
/// verdict and baseline comparison.
pub struct RunFields {
    pub source: String,
    pub verdict: String,
    pub baseline_run_id: Option<String>,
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
}

pub async fn insert_run_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    scenario_id: &str,
    fields: &RunFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO load_test_runs \
             (center_id, scenario_id, source, verdict, \
              baseline_run_id, regression, requests_total, \
              errors_total, error_rate_bp, throughput_rps, \
              avg_latency_ms, p50_latency_ms, \
              p95_latency_ms, p99_latency_ms, \
              max_latency_ms, duration_seconds, \
              virtual_users, commit_sha, p95_delta_bp, \
              throughput_delta_bp, error_rate_delta_bp, \
              created_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5::uuid, $6, \
                 $7, $8, $9, $10, $11, $12, $13, $14, \
                 $15, $16, $17, $18, $19, $20, $21, \
                 $22::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(scenario_id)
    .bind(&fields.source)
    .bind(&fields.verdict)
    .bind(&fields.baseline_run_id)
    .bind(fields.regression)
    .bind(fields.requests_total)
    .bind(fields.errors_total)
    .bind(fields.error_rate_bp)
    .bind(fields.throughput_rps)
    .bind(fields.avg_latency_ms)
    .bind(fields.p50_latency_ms)
    .bind(fields.p95_latency_ms)
    .bind(fields.p99_latency_ms)
    .bind(fields.max_latency_ms)
    .bind(fields.duration_seconds)
    .bind(fields.virtual_users)
    .bind(&fields.commit_sha)
    .bind(fields.p95_delta_bp)
    .bind(fields.throughput_delta_bp)
    .bind(fields.error_rate_delta_bp)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Locks one run row and returns its scenario id
/// plus baseline flag and verdict.
pub struct LockedRun {
    pub scenario_id: String,
    pub is_baseline: bool,
    pub verdict: String,
}

pub async fn lock_run_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    run_id: &str,
) -> Result<Option<LockedRun>, ApiError> {
    let row = sqlx::query(
        "SELECT scenario_id::text AS scenario_id, \
                is_baseline, verdict \
         FROM load_test_runs \
         WHERE id = $1::uuid AND center_id = $2::uuid \
         FOR UPDATE",
    )
    .bind(run_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedRun {
            scenario_id: row.try_get("scenario_id")?,
            is_baseline: row.try_get("is_baseline")?,
            verdict: row.try_get("verdict")?,
        })
    })
    .transpose()
}

/// Moves the baseline flag of one scenario to
/// the given run, clearing the previous holder.
pub async fn set_baseline_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    scenario_id: &str,
    run_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE load_test_runs SET is_baseline = FALSE \
         WHERE center_id = $1::uuid AND scenario_id = $2::uuid \
           AND is_baseline",
    )
    .bind(center_id)
    .bind(scenario_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE load_test_runs SET is_baseline = TRUE \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(run_id)
    .bind(center_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM load_test_scenarios \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS scenarios_total, \
           (SELECT count(*) FROM load_test_scenarios \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL AND enabled) \
               AS scenarios_enabled, \
           (SELECT count(*) FROM load_test_scenarios \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL AND NOT enabled) \
               AS scenarios_disabled, \
           (SELECT count(*) FROM load_test_runs \
            WHERE center_id = $1::uuid) AS runs_total, \
           (SELECT count(*) FROM load_test_runs \
            WHERE center_id = $1::uuid \
              AND verdict = 'passed') AS runs_passed, \
           (SELECT count(*) FROM load_test_runs \
            WHERE center_id = $1::uuid \
              AND verdict = 'failed') AS runs_failed, \
           (SELECT count(*) FROM load_test_runs \
            WHERE center_id = $1::uuid AND regression) \
               AS regressions_total, \
           (SELECT count(*) FROM load_test_runs \
            WHERE center_id = $1::uuid AND is_baseline) \
               AS baselines_total, \
           (SELECT max(recorded_at)::text \
            FROM load_test_runs \
            WHERE center_id = $1::uuid) AS latest_run_at",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        scenarios_total: row.try_get("scenarios_total")?,
        scenarios_enabled: row.try_get("scenarios_enabled")?,
        scenarios_disabled: row.try_get("scenarios_disabled")?,
        runs_total: row.try_get("runs_total")?,
        runs_passed: row.try_get("runs_passed")?,
        runs_failed: row.try_get("runs_failed")?,
        regressions_total: row.try_get("regressions_total")?,
        baselines_total: row.try_get("baselines_total")?,
        latest_run_at: row.try_get("latest_run_at")?,
    })
}

pub async fn audit_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    action: &str,
    entity: &str,
    entity_id: &str,
    metadata: serde_json::Value,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::jsonb)",
    )
    .bind(center_id)
    .bind(user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}
