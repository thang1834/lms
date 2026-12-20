//! SQL repository for the operations forecast
//! (phase 9, feature 66): every query is scoped by
//! the caller's `center_id`, monthly metric values
//! are aggregated from the center's existing
//! enrollment, receipt and attendance rows in
//! `Asia/Ho_Chi_Minh` calendar months, and writes
//! run inside the service transaction together
//! with their audit rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// One forecast run with its point counts.
#[derive(Debug)]
pub struct RunRow {
    pub id: String,
    pub metric: String,
    pub method: String,
    pub history_months: i32,
    pub horizon_months: i32,
    pub status: String,
    pub sample_count: i32,
    pub slope: f64,
    pub intercept: f64,
    pub r_squared: Option<f64>,
    pub mape_percent: Option<f64>,
    pub note: Option<String>,
    pub forecast_point_count: i64,
    pub actualized_point_count: i64,
    pub created_by_name: Option<String>,
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One history or forecast point of a run.
#[derive(Debug)]
pub struct PointRow {
    pub id: String,
    pub kind: String,
    pub period_start: String,
    pub sequence: i32,
    pub value: f64,
    pub lower_bound: Option<f64>,
    pub upper_bound: Option<f64>,
    pub actual_value: Option<f64>,
}

/// Forecast counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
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

/// One observed monthly metric value; `value` is
/// `None` only for the attendance rate in a month
/// with no attendance rows.
#[derive(Debug)]
pub struct MonthlyValue {
    pub period_start: String,
    pub value: Option<f64>,
}

const RUN_COLUMNS: &str = "r.id::text AS id, r.metric, \
     r.method, r.history_months, r.horizon_months, \
     r.status, r.sample_count, \
     r.slope::float8 AS slope, \
     r.intercept::float8 AS intercept, \
     r.r_squared::float8 AS r_squared, \
     r.mape_percent::float8 AS mape_percent, r.note, \
     (SELECT count(*) FROM forecast_points fp \
      WHERE fp.run_id = r.id AND fp.kind = 'forecast' \
        AND fp.deleted_at IS NULL) \
         AS forecast_point_count, \
     (SELECT count(*) FROM forecast_points fp \
      WHERE fp.run_id = r.id AND fp.kind = 'forecast' \
        AND fp.actual_value IS NOT NULL \
        AND fp.deleted_at IS NULL) \
         AS actualized_point_count, \
     creator.full_name AS created_by_name, \
     r.archived_at::text AS archived_at, \
     r.created_at::text AS created_at, \
     r.updated_at::text AS updated_at";

const RUN_FROM: &str = "FROM forecast_runs r \
     LEFT JOIN users creator ON creator.id = r.created_by";

fn run_from_row(row: &sqlx::postgres::PgRow) -> Result<RunRow, ApiError> {
    Ok(RunRow {
        id: row.try_get("id")?,
        metric: row.try_get("metric")?,
        method: row.try_get("method")?,
        history_months: row.try_get("history_months")?,
        horizon_months: row.try_get("horizon_months")?,
        status: row.try_get("status")?,
        sample_count: row.try_get("sample_count")?,
        slope: row.try_get("slope")?,
        intercept: row.try_get("intercept")?,
        r_squared: row.try_get("r_squared")?,
        mape_percent: row.try_get("mape_percent")?,
        note: row.try_get("note")?,
        forecast_point_count: row.try_get("forecast_point_count")?,
        actualized_point_count: row.try_get("actualized_point_count")?,
        created_by_name: row.try_get("created_by_name")?,
        archived_at: row.try_get("archived_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn point_from_row(row: &sqlx::postgres::PgRow) -> Result<PointRow, ApiError> {
    Ok(PointRow {
        id: row.try_get("id")?,
        kind: row.try_get("kind")?,
        period_start: row.try_get("period_start")?,
        sequence: row.try_get("sequence")?,
        value: row.try_get("value")?,
        lower_bound: row.try_get("lower_bound")?,
        upper_bound: row.try_get("upper_bound")?,
        actual_value: row.try_get("actual_value")?,
    })
}

/// Run list filters, already validated.
pub struct RunFilter<'a> {
    pub status: Option<&'a str>,
    pub metric: Option<&'a str>,
}

pub async fn list_runs(
    pool: &PgPool,
    center_id: &str,
    filter: &RunFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RunRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM forecast_runs \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR metric = $3)",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.metric)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} {RUN_FROM} \
         WHERE r.center_id = $1::uuid \
           AND r.deleted_at IS NULL \
           AND ($2::text IS NULL OR r.status = $2) \
           AND ($3::text IS NULL OR r.metric = $3) \
         ORDER BY CASE r.status WHEN 'completed' THEN 0 \
                  ELSE 1 END, \
                  r.created_at DESC, r.id \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.metric)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let runs = rows.iter().map(run_from_row).collect::<Result<_, _>>()?;
    Ok((runs, total))
}

pub async fn fetch_run(
    pool: &PgPool,
    center_id: &str,
    run_id: &str,
) -> Result<Option<RunRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} {RUN_FROM} \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL"
    )))
    .bind(run_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(run_from_row).transpose()
}

pub async fn list_points(
    pool: &PgPool,
    center_id: &str,
    run_id: &str,
) -> Result<Vec<PointRow>, ApiError> {
    let rows = sqlx::query(
        "SELECT id::text AS id, kind, \
                period_start::text AS period_start, \
                sequence, value::float8 AS value, \
                lower_bound::float8 AS lower_bound, \
                upper_bound::float8 AS upper_bound, \
                actual_value::float8 AS actual_value \
         FROM forecast_points \
         WHERE center_id = $1::uuid AND run_id = $2::uuid \
           AND deleted_at IS NULL \
         ORDER BY period_start, kind, sequence",
    )
    .bind(center_id)
    .bind(run_id)
    .fetch_all(pool)
    .await?;
    rows.iter().map(point_from_row).collect()
}

/// The first day of the current `Asia/Ho_Chi_Minh`
/// calendar month, as `YYYY-MM-DD`.
pub async fn current_period_start(pool: &PgPool) -> Result<String, ApiError> {
    let period: String = sqlx::query_scalar(
        "SELECT date_trunc('month', \
                    now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date::text",
    )
    .fetch_one(pool)
    .await?;
    Ok(period)
}

/// Monthly values of one metric for `months`
/// consecutive months starting at `start_period`
/// (`YYYY-MM-DD`, first of month). Count and money
/// metrics zero-fill empty months; the attendance
/// rate stays `None` when nothing was marked.
pub async fn metric_values(
    pool: &PgPool,
    center_id: &str,
    metric: &str,
    start_period: &str,
    months: i32,
) -> Result<Vec<MonthlyValue>, ApiError> {
    let rows = sqlx::query(
        "WITH periods AS ( \
             SELECT (date_trunc('month', $3::date) \
                     + (n || ' months')::interval)::date \
                        AS period_start \
             FROM generate_series(0, $4 - 1) AS n) \
         SELECT p.period_start::text AS period_start, \
                CASE $2 \
                WHEN 'new_enrollments' THEN ( \
                    SELECT count(*)::float8 FROM enrollments e \
                    WHERE e.center_id = $1::uuid \
                      AND date_trunc('month', \
                              e.enrolled_at \
                              AT TIME ZONE 'Asia/Ho_Chi_Minh') \
                          = p.period_start) \
                WHEN 'active_students' THEN ( \
                    SELECT count(DISTINCT e.student_id)::float8 \
                    FROM enrollments e \
                    WHERE e.center_id = $1::uuid \
                      AND (e.enrolled_at \
                           AT TIME ZONE 'Asia/Ho_Chi_Minh') \
                          < p.period_start \
                            + interval '1 month' \
                      AND (e.withdrawn_at IS NULL \
                           OR (e.withdrawn_at \
                               AT TIME ZONE 'Asia/Ho_Chi_Minh') \
                              >= p.period_start \
                                 + interval '1 month')) \
                WHEN 'collected_revenue' THEN ( \
                    SELECT coalesce(sum(ir.amount_vnd), 0)::float8 \
                    FROM invoice_receipts ir \
                    WHERE ir.center_id = $1::uuid \
                      AND ir.deleted_at IS NULL \
                      AND date_trunc('month', \
                              ir.created_at \
                              AT TIME ZONE 'Asia/Ho_Chi_Minh') \
                          = p.period_start) \
                WHEN 'attendance_rate' THEN ( \
                    SELECT CASE WHEN count(*) = 0 THEN NULL \
                           ELSE 100.0 * count(*) FILTER ( \
                                    WHERE sa.status IN \
                                        ('present', 'late')) \
                                / count(*) END \
                    FROM student_attendance sa \
                    WHERE sa.center_id = $1::uuid \
                      AND sa.deleted_at IS NULL \
                      AND date_trunc('month', \
                              sa.marked_at \
                              AT TIME ZONE 'Asia/Ho_Chi_Minh') \
                          = p.period_start) \
                END AS value \
         FROM periods p \
         ORDER BY p.period_start",
    )
    .bind(center_id)
    .bind(metric)
    .bind(start_period)
    .bind(months)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(MonthlyValue {
                period_start: row.try_get("period_start")?,
                value: row.try_get("value")?,
            })
        })
        .collect()
}

/// Validated run fields, ready to bind.
pub struct RunFields<'a> {
    pub metric: &'a str,
    pub method: &'a str,
    pub history_months: i32,
    pub horizon_months: i32,
    pub sample_count: i32,
    pub slope: f64,
    pub intercept: f64,
    pub r_squared: Option<f64>,
    pub note: Option<&'a str>,
}

pub async fn insert_run(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &RunFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO forecast_runs \
             (center_id, metric, method, history_months, \
              horizon_months, sample_count, slope, \
              intercept, r_squared, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, \
                 ($7::float8)::numeric, \
                 ($8::float8)::numeric, \
                 ($9::float8)::numeric, $10, \
                 $11::uuid, $11::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.metric)
    .bind(fields.method)
    .bind(fields.history_months)
    .bind(fields.horizon_months)
    .bind(fields.sample_count)
    .bind(fields.slope)
    .bind(fields.intercept)
    .bind(fields.r_squared)
    .bind(fields.note)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// One point to store with its run.
pub struct PointFields<'a> {
    pub kind: &'a str,
    pub period_start: &'a str,
    pub sequence: i32,
    pub value: f64,
    pub lower_bound: Option<f64>,
    pub upper_bound: Option<f64>,
}

pub async fn insert_point(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    run_id: &str,
    user_id: &str,
    fields: &PointFields<'_>,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO forecast_points \
             (center_id, run_id, kind, period_start, \
              sequence, value, lower_bound, upper_bound, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4::date, $5, \
                 ($6::float8)::numeric, \
                 ($7::float8)::numeric, \
                 ($8::float8)::numeric, \
                 $9::uuid, $9::uuid)",
    )
    .bind(center_id)
    .bind(run_id)
    .bind(fields.kind)
    .bind(fields.period_start)
    .bind(fields.sequence)
    .bind(fields.value)
    .bind(fields.lower_bound)
    .bind(fields.upper_bound)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Run facts the service needs under the row lock.
pub struct LockedRun {
    pub status: String,
    pub metric: String,
    pub horizon_months: i32,
}

pub async fn lock_run(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    run_id: &str,
) -> Result<Option<LockedRun>, ApiError> {
    let row = sqlx::query(
        "SELECT status, metric, horizon_months \
         FROM forecast_runs \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(run_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedRun {
            status: row.try_get("status")?,
            metric: row.try_get("metric")?,
            horizon_months: row.try_get("horizon_months")?,
        })),
        None => Ok(None),
    }
}

/// Forecast points of a run inside the transaction,
/// oldest first, for the actual refresh.
pub async fn lock_forecast_points(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    run_id: &str,
) -> Result<Vec<PointRow>, ApiError> {
    let rows = sqlx::query(
        "SELECT id::text AS id, kind, \
                period_start::text AS period_start, \
                sequence, value::float8 AS value, \
                lower_bound::float8 AS lower_bound, \
                upper_bound::float8 AS upper_bound, \
                actual_value::float8 AS actual_value \
         FROM forecast_points \
         WHERE center_id = $1::uuid AND run_id = $2::uuid \
           AND kind = 'forecast' AND deleted_at IS NULL \
         ORDER BY period_start \
         FOR UPDATE",
    )
    .bind(center_id)
    .bind(run_id)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter().map(point_from_row).collect()
}

pub async fn set_point_actual(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    point_id: &str,
    user_id: &str,
    actual_value: f64,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE forecast_points \
         SET actual_value = ($4::float8)::numeric, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(point_id)
    .bind(center_id)
    .bind(user_id)
    .bind(actual_value)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn set_run_mape(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    run_id: &str,
    user_id: &str,
    mape_percent: Option<f64>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE forecast_runs \
         SET mape_percent = ($4::float8)::numeric, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(run_id)
    .bind(center_id)
    .bind(user_id)
    .bind(mape_percent)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn archive_run(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    run_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE forecast_runs \
         SET status = 'archived', archived_at = now(), \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(run_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn soft_delete_run(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    run_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE forecast_points \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE run_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(run_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE forecast_runs \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(run_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           count(*) AS runs_total, \
           count(*) FILTER (WHERE status = 'completed') \
               AS runs_completed, \
           count(*) FILTER (WHERE status = 'archived') \
               AS runs_archived, \
           count(*) FILTER (WHERE metric = 'new_enrollments') \
               AS new_enrollments_runs, \
           count(*) FILTER (WHERE metric = 'active_students') \
               AS active_students_runs, \
           count(*) FILTER (WHERE metric = 'collected_revenue') \
               AS collected_revenue_runs, \
           count(*) FILTER (WHERE metric = 'attendance_rate') \
               AS attendance_rate_runs, \
           avg(mape_percent)::float8 AS average_mape_percent, \
           max(created_at)::text AS latest_run_at \
         FROM forecast_runs \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        runs_total: row.try_get("runs_total")?,
        runs_completed: row.try_get("runs_completed")?,
        runs_archived: row.try_get("runs_archived")?,
        new_enrollments_runs: row.try_get("new_enrollments_runs")?,
        active_students_runs: row.try_get("active_students_runs")?,
        collected_revenue_runs: row.try_get("collected_revenue_runs")?,
        attendance_rate_runs: row.try_get("attendance_rate_runs")?,
        average_mape_percent: row.try_get("average_mape_percent")?,
        latest_run_at: row.try_get("latest_run_at")?,
    })
}

/// Audit one write inside its transaction. Metadata
/// is metric/method/status/counts only -- never the
/// note and never per-student data.
pub async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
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
