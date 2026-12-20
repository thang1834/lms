//! Service layer for the operations forecast
//! (phase 9, feature 66): run validation, the
//! deterministic forecast math, the
//! completed/archived lifecycle, the actual-value
//! refresh and the transactions that keep each
//! write together with its audit row. Handlers
//! authenticate and check the permission; this
//! layer re-checks the matrix role from the
//! caller's roles, so a custom role holding a
//! permission alone reaches nothing.
//!
//! Assumptions pending the owner's word: metrics
//! `new_enrollments`/`active_students`/
//! `collected_revenue`/`attendance_rate`, methods
//! `linear_trend` (ordinary least squares) and
//! `moving_average` (mean of the last three
//! observed months), history 3-24 completed months
//! (default 12), horizon 1-12 months from the
//! current month (default 6), at least three
//! observed months, bounds at plus/minus 1.96
//! residual standard errors clamped at zero (100
//! for the attendance rate), lifecycle `completed`
//! -> `archived` (archived is final, locked for
//! actual refresh, soft-delete only an archived
//! run), and the roles in the migration. This
//! slice calls no AI provider and no external
//! service, sends nothing and writes nothing back
//! into the source tables.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::forecast::repository::{
    self, MonthlyValue, PointFields, PointRow, RunFields, RunFilter, RunRow, SummaryRow,
};

pub const METRICS: [&str; 4] = [
    "new_enrollments",
    "active_students",
    "collected_revenue",
    "attendance_rate",
];
pub const METHODS: [&str; 2] = ["linear_trend", "moving_average"];
pub const RUN_STATUSES: [&str; 2] = ["completed", "archived"];

/// Roles that may read forecasts of the center.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may run, refresh, archive and delete
/// forecasts (collected revenue is finance data).
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

/// Authenticated caller with matrix roles, built by
/// the handler after the permission check.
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

    fn is_manager(&self) -> bool {
        self.has_role(&MANAGER_ROLES)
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

fn run_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "FORECAST_RUN_NOT_FOUND",
        "The requested forecast run does not exist.",
    )
}

fn invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "FORECAST_RUN_INVALID_TRANSITION",
        "The forecast run is not in a status that allows this action.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn insufficient_history(sample_count: usize) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "FORECAST_INSUFFICIENT_HISTORY",
        "At least three observed history months are needed to run a forecast.",
    );
    error.details = Some(serde_json::json!({ "sampleCount": sample_count }));
    error
}

// ---------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------

/// Canonical UUID text form, so a malformed id
/// answers the same not-found as a foreign one.
pub fn valid_uuid(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.chars().all(|ch| ch.is_ascii_hexdigit()))
}

/// Adds whole months to a `YYYY-MM-01` period
/// start, returning the same day-of-month form.
pub fn add_months(period_start: &str, months: i32) -> Option<String> {
    let year: i32 = period_start.get(0..4)?.parse().ok()?;
    let month: i32 = period_start.get(5..7)?.parse().ok()?;
    if !(1..=12).contains(&month) {
        return None;
    }
    let total = year * 12 + (month - 1) + months;
    let new_year = total.div_euclid(12);
    let new_month = total.rem_euclid(12) + 1;
    Some(format!("{new_year:04}-{new_month:02}-01"))
}

/// Exact `f64` for the small counts this module
/// handles (at most 24 history months), without a
/// silent `as` conversion.
fn count_f64(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn round6(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

/// Clamps one forecast value into the metric's
/// meaningful range.
fn clamp_value(metric: &str, value: f64) -> f64 {
    let clamped = value.max(0.0);
    if metric == "attendance_rate" {
        clamped.min(100.0)
    } else {
        clamped
    }
}

/// Fitted model over the observed history points.
pub struct ForecastModel {
    pub slope: f64,
    pub intercept: f64,
    pub r_squared: Option<f64>,
    /// Residual standard error driving the bounds.
    pub residual_error: f64,
}

/// Fits the chosen method over observed points
/// `(month_index, value)`; the month index keeps
/// gaps where a month had no observation. Callers
/// guarantee at least three points.
pub fn fit_model(method: &str, observed: &[(f64, f64)]) -> ForecastModel {
    let count = count_f64(observed.len());
    if method == "moving_average" {
        let tail = &observed[observed.len().saturating_sub(3)..];
        let mean = tail.iter().map(|(_, value)| value).sum::<f64>() / count_f64(tail.len());
        let variance = observed
            .iter()
            .map(|(_, value)| (value - mean).powi(2))
            .sum::<f64>()
            / count;
        return ForecastModel {
            slope: 0.0,
            intercept: mean,
            r_squared: None,
            residual_error: variance.sqrt(),
        };
    }
    let mean_x = observed.iter().map(|(x, _)| x).sum::<f64>() / count;
    let mean_y = observed.iter().map(|(_, y)| y).sum::<f64>() / count;
    let sxx: f64 = observed.iter().map(|(x, _)| (x - mean_x).powi(2)).sum();
    let sxy: f64 = observed
        .iter()
        .map(|(x, y)| (x - mean_x) * (y - mean_y))
        .sum();
    let slope = if sxx > 0.0 { sxy / sxx } else { 0.0 };
    let intercept = mean_y - slope * mean_x;
    let ss_res: f64 = observed
        .iter()
        .map(|(x, y)| (y - (intercept + slope * x)).powi(2))
        .sum();
    let ss_tot: f64 = observed.iter().map(|(_, y)| (y - mean_y).powi(2)).sum();
    let r_squared = if ss_tot > 0.0 {
        Some((1.0 - ss_res / ss_tot).clamp(0.0, 1.0))
    } else {
        Some(1.0)
    };
    let residual_error = if count > 2.0 {
        (ss_res / (count - 2.0)).sqrt()
    } else {
        0.0
    };
    ForecastModel {
        slope,
        intercept,
        r_squared,
        residual_error,
    }
}

/// One forecast point value with its bounds at
/// month index `x` (history occupies `0..history`).
pub fn forecast_at(model: &ForecastModel, metric: &str, x: f64) -> (f64, f64, f64) {
    let raw = model.intercept + model.slope * x;
    let margin = 1.96 * model.residual_error;
    (
        round2(clamp_value(metric, raw)),
        round2(clamp_value(metric, raw - margin)),
        round2(clamp_value(metric, raw + margin)),
    )
}

/// Mean absolute percentage error over actualized
/// points with a non-zero actual; `None` when no
/// point qualifies yet.
pub fn mean_absolute_percentage_error(points: &[(f64, Option<f64>)]) -> Option<f64> {
    let mut total = 0.0;
    let mut counted = 0_usize;
    for (forecast, actual) in points {
        if let Some(actual) = actual {
            if *actual != 0.0 {
                total += ((forecast - actual) / actual).abs() * 100.0;
                counted += 1;
            }
        }
    }
    if counted == 0 {
        None
    } else {
        Some(round2(total / count_f64(counted)))
    }
}

fn clean_optional(
    value: Option<String>,
    max_chars: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.chars().count() > max_chars {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(trimmed))
            }
        }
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
// Runs
// ---------------------------------------------------------------------

/// Validated run input from the handler DTO.
pub struct RunInput {
    pub metric: String,
    pub method: Option<String>,
    pub history_months: Option<i32>,
    pub horizon_months: Option<i32>,
    pub note: Option<String>,
}

struct CleanedRun {
    metric: String,
    method: String,
    history_months: i32,
    horizon_months: i32,
    note: Option<String>,
}

fn clean_run(input: RunInput) -> Result<CleanedRun, ApiError> {
    let metric = input.metric.trim().to_string();
    if !METRICS.contains(&metric.as_str()) {
        return Err(ApiError::validation(
            "metric must be new_enrollments, active_students, collected_revenue or attendance_rate.",
        ));
    }
    let method = input
        .method
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or("linear_trend")
        .to_string();
    if !METHODS.contains(&method.as_str()) {
        return Err(ApiError::validation(
            "method must be linear_trend or moving_average.",
        ));
    }
    let history_months = input.history_months.unwrap_or(12);
    if !(3..=24).contains(&history_months) {
        return Err(ApiError::validation(
            "historyMonths must be between 3 and 24.",
        ));
    }
    let horizon_months = input.horizon_months.unwrap_or(6);
    if !(1..=12).contains(&horizon_months) {
        return Err(ApiError::validation(
            "horizonMonths must be between 1 and 12.",
        ));
    }
    Ok(CleanedRun {
        metric,
        method,
        history_months,
        horizon_months,
        note: clean_optional(input.note, 1000, "note must be at most 1000 characters.")?,
    })
}

/// Run list query, already split by the handler.
pub struct RunListQuery<'a> {
    pub status: Option<&'a str>,
    pub metric: Option<&'a str>,
}

pub async fn list_runs(
    pool: &PgPool,
    caller: &Caller,
    query: RunListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RunRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if RUN_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be completed or archived.",
            ));
        }
    };
    let metric = match query.metric {
        None => None,
        Some(raw) if METRICS.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "metric must be new_enrollments, active_students, collected_revenue or attendance_rate.",
            ));
        }
    };
    repository::list_runs(
        pool,
        &caller.center_id,
        &RunFilter { status, metric },
        limit,
        offset,
    )
    .await
}

async fn fetch_run_or_404(
    pool: &PgPool,
    caller: &Caller,
    run_id: &str,
) -> Result<RunRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(run_id) {
        return Err(run_not_found());
    }
    repository::fetch_run(pool, &caller.center_id, run_id)
        .await?
        .ok_or_else(run_not_found)
}

/// One run with all of its history and forecast
/// points, oldest month first.
pub async fn get_run(
    pool: &PgPool,
    caller: &Caller,
    run_id: &str,
) -> Result<(RunRow, Vec<PointRow>), ApiError> {
    let run = fetch_run_or_404(pool, caller, run_id).await?;
    let points = repository::list_points(pool, &caller.center_id, run_id).await?;
    Ok((run, points))
}

/// Runs one forecast: aggregates the completed
/// history months, fits the method and stores the
/// run with its history and forecast points.
pub async fn create_run(
    pool: &PgPool,
    caller: &Caller,
    input: RunInput,
) -> Result<(RunRow, Vec<PointRow>), ApiError> {
    require_manager(caller)?;
    let cleaned = clean_run(input)?;
    let current_period = repository::current_period_start(pool).await?;
    let history_start = add_months(&current_period, -cleaned.history_months)
        .ok_or_else(|| ApiError::validation("historyMonths must be between 3 and 24."))?;
    let history: Vec<MonthlyValue> = repository::metric_values(
        pool,
        &caller.center_id,
        &cleaned.metric,
        &history_start,
        cleaned.history_months,
    )
    .await?;
    let observed: Vec<(f64, f64)> = history
        .iter()
        .enumerate()
        .filter_map(|(index, month)| month.value.map(|value| (count_f64(index), value)))
        .collect();
    if observed.len() < 3 {
        return Err(insufficient_history(observed.len()));
    }
    let model = fit_model(&cleaned.method, &observed);
    let sample_count = i32::try_from(observed.len()).unwrap_or(24);

    let mut tx = pool.begin().await?;
    let run_id = repository::insert_run(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &RunFields {
            metric: &cleaned.metric,
            method: &cleaned.method,
            history_months: cleaned.history_months,
            horizon_months: cleaned.horizon_months,
            sample_count,
            slope: round6(model.slope),
            intercept: round6(model.intercept),
            r_squared: model.r_squared.map(round6),
            note: cleaned.note.as_deref(),
        },
    )
    .await?;
    for (index, month) in history.iter().enumerate() {
        if let Some(value) = month.value {
            repository::insert_point(
                &mut tx,
                &caller.center_id,
                &run_id,
                &caller.user_id,
                &PointFields {
                    kind: "history",
                    period_start: &month.period_start,
                    sequence: i32::try_from(index + 1).unwrap_or(36),
                    value: round2(clamp_value(&cleaned.metric, value)),
                    lower_bound: None,
                    upper_bound: None,
                },
            )
            .await?;
        }
    }
    for step in 0..cleaned.horizon_months {
        let period_start = add_months(&current_period, step)
            .ok_or_else(|| ApiError::validation("horizonMonths must be between 1 and 12."))?;
        let x = f64::from(cleaned.history_months + step);
        let (value, lower_bound, upper_bound) = forecast_at(&model, &cleaned.metric, x);
        repository::insert_point(
            &mut tx,
            &caller.center_id,
            &run_id,
            &caller.user_id,
            &PointFields {
                kind: "forecast",
                period_start: &period_start,
                sequence: cleaned.history_months + step + 1,
                value,
                lower_bound: Some(lower_bound),
                upper_bound: Some(upper_bound),
            },
        )
        .await?;
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "forecast.run_created",
        "forecast_run",
        &run_id,
        serde_json::json!({
            "metric": cleaned.metric,
            "method": cleaned.method,
            "historyMonths": cleaned.history_months,
            "horizonMonths": cleaned.horizon_months,
            "sampleCount": sample_count,
        }),
    )
    .await?;
    tx.commit().await?;
    get_run(pool, caller, &run_id).await
}

/// Locks the run for a manager write; another
/// center's run reads as missing.
async fn lock_run(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    run_id: &str,
) -> Result<repository::LockedRun, ApiError> {
    if !valid_uuid(run_id) {
        return Err(run_not_found());
    }
    repository::lock_run(tx, &caller.center_id, run_id)
        .await?
        .ok_or_else(run_not_found)
}

/// Fills the actual value of every forecast month
/// that has completed since the run and recomputes
/// the mean absolute percentage error.
pub async fn refresh_actuals(
    pool: &PgPool,
    caller: &Caller,
    run_id: &str,
) -> Result<(RunRow, Vec<PointRow>), ApiError> {
    require_manager(caller)?;
    let current_period = repository::current_period_start(pool).await?;
    let mut tx = pool.begin().await?;
    let locked = lock_run(&mut tx, caller, run_id).await?;
    if locked.status != "completed" {
        return Err(invalid_transition(&locked.status));
    }
    let points = repository::lock_forecast_points(&mut tx, &caller.center_id, run_id).await?;
    let mut refreshed = 0_i64;
    if let Some(first) = points.first() {
        // Actuals come from the same aggregation the
        // history used, over the forecast window.
        let actuals = repository::metric_values(
            pool,
            &caller.center_id,
            &locked.metric,
            &first.period_start,
            locked.horizon_months,
        )
        .await?;
        for point in &points {
            if point.period_start >= current_period {
                continue;
            }
            let actual = actuals
                .iter()
                .find(|month| month.period_start == point.period_start)
                .and_then(|month| month.value);
            if let Some(actual) = actual {
                repository::set_point_actual(
                    &mut tx,
                    &caller.center_id,
                    &point.id,
                    &caller.user_id,
                    round2(clamp_value(&locked.metric, actual)),
                )
                .await?;
                refreshed += 1;
            }
        }
    }
    let updated_points =
        repository::lock_forecast_points(&mut tx, &caller.center_id, run_id).await?;
    let pairs: Vec<(f64, Option<f64>)> = updated_points
        .iter()
        .map(|point| (point.value, point.actual_value))
        .collect();
    let mape = mean_absolute_percentage_error(&pairs);
    repository::set_run_mape(&mut tx, &caller.center_id, run_id, &caller.user_id, mape).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "forecast.actuals_refreshed",
        "forecast_run",
        run_id,
        serde_json::json!({
            "metric": locked.metric,
            "refreshedPoints": refreshed,
            "mapePercent": mape,
        }),
    )
    .await?;
    tx.commit().await?;
    get_run(pool, caller, run_id).await
}

/// Archives a completed run; archived is final.
pub async fn archive_run(
    pool: &PgPool,
    caller: &Caller,
    run_id: &str,
) -> Result<(RunRow, Vec<PointRow>), ApiError> {
    require_manager(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_run(&mut tx, caller, run_id).await?;
    if locked.status != "completed" {
        return Err(invalid_transition(&locked.status));
    }
    repository::archive_run(&mut tx, &caller.center_id, run_id, &caller.user_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "forecast.run_archived",
        "forecast_run",
        run_id,
        serde_json::json!({
            "metric": locked.metric,
            "fromStatus": locked.status,
            "status": "archived",
        }),
    )
    .await?;
    tx.commit().await?;
    get_run(pool, caller, run_id).await
}

/// Only an archived run may be removed, together
/// with its points.
pub async fn delete_run(pool: &PgPool, caller: &Caller, run_id: &str) -> Result<(), ApiError> {
    require_manager(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_run(&mut tx, caller, run_id).await?;
    if locked.status != "archived" {
        return Err(invalid_transition(&locked.status));
    }
    repository::soft_delete_run(&mut tx, &caller.center_id, run_id, &caller.user_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "forecast.run_deleted",
        "forecast_run",
        run_id,
        serde_json::json!({
            "metric": locked.metric,
            "status": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn period_arithmetic_crosses_years() {
        assert_eq!(add_months("2026-12-01", 1).as_deref(), Some("2027-01-01"));
        assert_eq!(add_months("2026-01-01", -12).as_deref(), Some("2025-01-01"));
        assert_eq!(add_months("2026-13-01", 1), None);
    }

    #[test]
    fn linear_trend_recovers_a_straight_line() {
        let observed: Vec<(f64, f64)> = (0..6)
            .map(|x| (count_f64(x), 10.0 + 2.0 * count_f64(x)))
            .collect();
        let model = fit_model("linear_trend", &observed);
        assert!((model.slope - 2.0).abs() < 1e-9);
        assert!((model.intercept - 10.0).abs() < 1e-9);
        assert!(model.r_squared.is_some_and(|r| (r - 1.0).abs() < 1e-9));
        let (value, lower, upper) = forecast_at(&model, "new_enrollments", 6.0);
        assert!((value - 22.0).abs() < 1e-9);
        assert!((lower - 22.0).abs() < 1e-9);
        assert!((upper - 22.0).abs() < 1e-9);
    }

    #[test]
    fn moving_average_and_clamps_hold() {
        let observed = vec![(0.0, 90.0), (1.0, 95.0), (2.0, 100.0), (3.0, 100.0)];
        let model = fit_model("moving_average", &observed);
        assert!(model.r_squared.is_none());
        let (value, lower, upper) = forecast_at(&model, "attendance_rate", 4.0);
        assert!(value <= 100.0 && lower >= 0.0 && upper <= 100.0);
        // A falling trend never forecasts below zero.
        let falling = fit_model("linear_trend", &[(0.0, 30.0), (1.0, 20.0), (2.0, 10.0)]);
        let (value, lower, _) = forecast_at(&falling, "new_enrollments", 5.0);
        assert!(value.abs() < 1e-9 && lower.abs() < 1e-9);
    }

    #[test]
    fn mape_skips_unactualized_and_zero_actuals() {
        assert_eq!(mean_absolute_percentage_error(&[(10.0, None)]), None);
        assert_eq!(mean_absolute_percentage_error(&[(10.0, Some(0.0))]), None);
        let mape = mean_absolute_percentage_error(&[(110.0, Some(100.0)), (90.0, Some(100.0))]);
        assert!(mape.is_some_and(|value| (value - 10.0).abs() < 1e-9));
    }

    #[test]
    fn run_validation_rules_hold() {
        let input = |metric: &str, history: Option<i32>| RunInput {
            metric: metric.to_string(),
            method: None,
            history_months: history,
            horizon_months: None,
            note: None,
        };
        let cleaned = clean_run(input("collected_revenue", None)).expect("defaults apply");
        assert_eq!(cleaned.method, "linear_trend");
        assert_eq!((cleaned.history_months, cleaned.horizon_months), (12, 6));
        assert!(clean_run(input("profit", None)).is_err());
        assert!(clean_run(input("active_students", Some(2))).is_err());
        assert!(clean_run(input("active_students", Some(25))).is_err());
    }
}

/// Database-backed scenario tests. They are ignored
/// in the plain unit run and executed by the CI
/// `Integration (real PostgreSQL)` job against its
/// ephemeral database (`DATABASE_URL`), where startup
/// has already applied every migration. Each test
/// seeds its own center so tests stay parallel-safe.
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
        class_id: String,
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
        let slug = format!("forecast-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Forecast Test', $1) RETURNING id::text",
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
        // A campus, subject, course and class so
        // enrollments can be seeded in past months.
        let campus_id = insert_id(
            pool,
            "INSERT INTO campuses (center_id, code, name) \
             VALUES ($1::uuid, 'CS1', 'Campus') RETURNING id::text",
            &[&center_id],
        )
        .await;
        let subject_id = insert_id(
            pool,
            "INSERT INTO subjects (center_id, code, name) \
             VALUES ($1::uuid, 'MATH', 'Math') RETURNING id::text",
            &[&center_id],
        )
        .await;
        let course_id = insert_id(
            pool,
            "INSERT INTO courses (center_id, subject_id, code, name) \
             VALUES ($1::uuid, $2::uuid, 'MATH-1', 'Math 1') \
             RETURNING id::text",
            &[&center_id, &subject_id],
        )
        .await;
        let class_id = insert_id(
            pool,
            "INSERT INTO classes (center_id, course_id, campus_id, \
                                  code, name, start_date) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, 'C1', \
                     'Forecast Class', '2026-01-01') \
             RETURNING id::text",
            &[&center_id, &course_id, &campus_id],
        )
        .await;
        Fixture {
            center_id,
            manager_id: user_ids[0].clone(),
            coordinator_id: user_ids[1].clone(),
            class_id,
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, role: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec![role.to_string()],
        }
    }

    /// Seeds `count` enrollments `months_ago` months
    /// before the current `Asia/Ho_Chi_Minh` month.
    async fn seed_enrollments(pool: &PgPool, fixture: &Fixture, months_ago: i32, count: i32) {
        for index in 0..count {
            let suffix = uuid::Uuid::new_v4().simple().to_string();
            let email = format!("student-{suffix}@example.com");
            let student_id = insert_id(
                pool,
                "INSERT INTO users \
                     (center_id, email, password_hash, full_name) \
                 VALUES ($1::uuid, $2, 'test-only', $3) \
                 RETURNING id::text",
                &[&fixture.center_id, &email, "student"],
            )
            .await;
            sqlx::query(
                "INSERT INTO enrollments \
                     (center_id, class_id, student_id, status, enrolled_at) \
                 VALUES ($1::uuid, $2::uuid, $3::uuid, 'active', \
                         (date_trunc('month', \
                              now() AT TIME ZONE 'Asia/Ho_Chi_Minh') \
                          - ($4 || ' months')::interval \
                          + interval '5 days') \
                         AT TIME ZONE 'Asia/Ho_Chi_Minh')",
            )
            .bind(&fixture.center_id)
            .bind(&fixture.class_id)
            .bind(&student_id)
            .bind(months_ago.to_string())
            .execute(pool)
            .await
            .expect("seed enrollment");
            let _ = index;
        }
    }

    fn run_input(metric: &str) -> RunInput {
        RunInput {
            metric: metric.to_string(),
            method: Some("linear_trend".to_string()),
            history_months: Some(3),
            horizon_months: Some(2),
            note: Some("Planning run".to_string()),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn run_lifecycle_and_actual_refresh() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // Rising enrollment history: 1, 2, 3 over the
        // last three completed months.
        seed_enrollments(&pool, &fixture, 3, 1).await;
        seed_enrollments(&pool, &fixture, 2, 2).await;
        seed_enrollments(&pool, &fixture, 1, 3).await;

        // The coordinator reads but never runs.
        let denied = create_run(&pool, &coordinator, run_input("new_enrollments"))
            .await
            .expect_err("coordinator cannot run a forecast");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let (run, points) = create_run(&pool, &manager, run_input("new_enrollments"))
            .await
            .expect("manager runs forecast");
        assert_eq!(run.status, "completed");
        assert_eq!(run.sample_count, 3);
        let history: Vec<&PointRow> = points.iter().filter(|p| p.kind == "history").collect();
        let forecast: Vec<&PointRow> = points.iter().filter(|p| p.kind == "forecast").collect();
        assert_eq!(history.len(), 3);
        assert_eq!(forecast.len(), 2);
        assert!((history[0].value - 1.0).abs() < 1e-9);
        assert!((history[2].value - 3.0).abs() < 1e-9);
        // The straight line continues 4, then 5.
        assert!((forecast[0].value - 4.0).abs() < 1e-9);
        assert!((forecast[1].value - 5.0).abs() < 1e-9);

        let (runs, total) = list_runs(
            &pool,
            &coordinator,
            RunListQuery {
                status: None,
                metric: Some("new_enrollments"),
            },
            20,
            0,
        )
        .await
        .expect("coordinator lists runs");
        assert_eq!(total, 1);
        assert_eq!(runs[0].id, run.id);

        // No forecast month has completed yet, so the
        // refresh fills nothing and MAPE stays empty.
        let (refreshed, _) = refresh_actuals(&pool, &manager, &run.id)
            .await
            .expect("refresh actuals");
        assert_eq!(refreshed.actualized_point_count, 0);
        assert!(refreshed.mape_percent.is_none());

        let summary = summary(&pool, &manager).await.expect("summary");
        assert_eq!(summary.runs_completed, 1);
        assert_eq!(summary.new_enrollments_runs, 1);

        // A completed run cannot be deleted; archive
        // first, then the refresh locks and delete
        // succeeds.
        let locked_delete = delete_run(&pool, &manager, &run.id)
            .await
            .expect_err("completed run must be archived first");
        assert_eq!(locked_delete.code, "FORECAST_RUN_INVALID_TRANSITION");
        let (archived, _) = archive_run(&pool, &manager, &run.id)
            .await
            .expect("archive run");
        assert_eq!(archived.status, "archived");
        let locked_refresh = refresh_actuals(&pool, &manager, &run.id)
            .await
            .expect_err("archived run is locked");
        assert_eq!(locked_refresh.code, "FORECAST_RUN_INVALID_TRANSITION");
        delete_run(&pool, &manager, &run.id)
            .await
            .expect("delete archived run");
        let gone = get_run(&pool, &manager, &run.id)
            .await
            .expect_err("deleted run reads as missing");
        assert_eq!(gone.code, "FORECAST_RUN_NOT_FOUND");
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn insufficient_history_and_foreign_center() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other_center = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");

        // No attendance was ever marked, so the rate
        // has no observed month to fit.
        let insufficient = create_run(&pool, &manager, run_input("attendance_rate"))
            .await
            .expect_err("attendance forecast needs observed months");
        assert_eq!(insufficient.code, "FORECAST_INSUFFICIENT_HISTORY");

        seed_enrollments(&pool, &fixture, 3, 1).await;
        seed_enrollments(&pool, &fixture, 2, 1).await;
        seed_enrollments(&pool, &fixture, 1, 1).await;
        let (run, _) = create_run(&pool, &manager, run_input("active_students"))
            .await
            .expect("active students forecast");
        // Active students accumulate 1, 2, 3.
        let (_, points) = get_run(&pool, &manager, &run.id).await.expect("get run");
        let history: Vec<&PointRow> = points.iter().filter(|p| p.kind == "history").collect();
        assert!((history[2].value - 3.0).abs() < 1e-9);

        let foreign = Caller {
            user_id: other_center.manager_id.clone(),
            center_id: other_center.center_id.clone(),
            roles: vec!["ACADEMIC_MANAGER".to_string()],
        };
        let hidden = get_run(&pool, &foreign, &run.id)
            .await
            .expect_err("foreign run must read as missing");
        assert_eq!(hidden.code, "FORECAST_RUN_NOT_FOUND");
    }
}
