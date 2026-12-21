//! SQL repository for the observability
//! registry (feature 83): every query is
//! scoped by the caller's `center_id`, and
//! writes run inside the service transaction
//! together with their audit rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

/// One metric definition of a center.
#[derive(Debug, Clone)]
pub struct MetricRow {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: String,
    pub unit: Option<String>,
    pub warn_threshold: Option<f64>,
    pub critical_threshold: Option<f64>,
    pub direction: String,
    pub enabled: bool,
    pub samples_total: i64,
    pub live_incidents: i64,
    pub latest_value: Option<f64>,
    pub latest_sample_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One recorded metric sample.
#[derive(Debug, Clone)]
pub struct SampleRow {
    pub id: String,
    pub metric_id: String,
    pub metric_slug: Option<String>,
    pub value: f64,
    pub source: String,
    pub recorded_at: String,
    pub recorded_by_name: Option<String>,
    pub created_at: String,
}

/// One alert incident raised by breaching
/// samples of a metric.
#[derive(Debug, Clone)]
pub struct IncidentRow {
    pub id: String,
    pub metric_id: String,
    pub metric_slug: Option<String>,
    pub metric_name: Option<String>,
    pub severity: String,
    pub status: String,
    pub breach_count: i32,
    pub first_value: f64,
    pub last_value: f64,
    pub opened_at: String,
    pub last_breached_at: String,
    pub acknowledged_at: Option<String>,
    pub acknowledged_by_name: Option<String>,
    pub resolved_at: Option<String>,
    pub resolved_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Registry counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub metrics_total: i64,
    pub metrics_enabled: i64,
    pub metrics_disabled: i64,
    pub samples_total: i64,
    pub incidents_open: i64,
    pub incidents_acknowledged: i64,
    pub incidents_resolved: i64,
    pub incidents_critical_live: i64,
    pub latest_sample_at: Option<String>,
    pub latest_incident_at: Option<String>,
}

const METRIC_COLUMNS: &str = "m.id::text AS id, m.slug, m.name, \
    m.description, m.kind, m.unit, m.warn_threshold, \
    m.critical_threshold, m.direction, m.enabled, \
    (SELECT count(*) FROM observability_samples s \
     WHERE s.metric_id = m.id) AS samples_total, \
    (SELECT count(*) FROM observability_incidents i \
     WHERE i.metric_id = m.id \
       AND i.status IN ('open', 'acknowledged')) \
        AS live_incidents, \
    (SELECT s.value FROM observability_samples s \
     WHERE s.metric_id = m.id \
     ORDER BY s.recorded_at DESC, s.created_at DESC, s.id DESC \
     LIMIT 1) AS latest_value, \
    (SELECT max(s.recorded_at)::text \
     FROM observability_samples s \
     WHERE s.metric_id = m.id) AS latest_sample_at, \
    u.full_name AS created_by_name, \
    m.created_at::text AS created_at, \
    m.updated_at::text AS updated_at";

const METRIC_FROM: &str = "FROM observability_metrics m \
    LEFT JOIN users u ON u.id = m.created_by";

const SAMPLE_COLUMNS: &str = "s.id::text AS id, \
    s.metric_id::text AS metric_id, m.slug AS metric_slug, \
    s.value, s.source, s.recorded_at::text AS recorded_at, \
    u.full_name AS recorded_by_name, \
    s.created_at::text AS created_at";

const SAMPLE_FROM: &str = "FROM observability_samples s \
    LEFT JOIN observability_metrics m ON m.id = s.metric_id \
    LEFT JOIN users u ON u.id = s.created_by";

const INCIDENT_COLUMNS: &str = "i.id::text AS id, \
    i.metric_id::text AS metric_id, m.slug AS metric_slug, \
    m.name AS metric_name, i.severity, i.status, \
    i.breach_count, i.first_value, i.last_value, \
    i.opened_at::text AS opened_at, \
    i.last_breached_at::text AS last_breached_at, \
    i.acknowledged_at::text AS acknowledged_at, \
    au.full_name AS acknowledged_by_name, \
    i.resolved_at::text AS resolved_at, \
    ru.full_name AS resolved_by_name, \
    i.created_at::text AS created_at, \
    i.updated_at::text AS updated_at";

const INCIDENT_FROM: &str = "FROM observability_incidents i \
    LEFT JOIN observability_metrics m ON m.id = i.metric_id \
    LEFT JOIN users au ON au.id = i.acknowledged_by \
    LEFT JOIN users ru ON ru.id = i.resolved_by";

fn metric_from_row(row: &sqlx::postgres::PgRow) -> Result<MetricRow, ApiError> {
    Ok(MetricRow {
        id: row.try_get("id")?,
        slug: row.try_get("slug")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        kind: row.try_get("kind")?,
        unit: row.try_get("unit")?,
        warn_threshold: row.try_get("warn_threshold")?,
        critical_threshold: row.try_get("critical_threshold")?,
        direction: row.try_get("direction")?,
        enabled: row.try_get("enabled")?,
        samples_total: row.try_get("samples_total")?,
        live_incidents: row.try_get("live_incidents")?,
        latest_value: row.try_get("latest_value")?,
        latest_sample_at: row.try_get("latest_sample_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn sample_from_row(row: &sqlx::postgres::PgRow) -> Result<SampleRow, ApiError> {
    Ok(SampleRow {
        id: row.try_get("id")?,
        metric_id: row.try_get("metric_id")?,
        metric_slug: row.try_get("metric_slug")?,
        value: row.try_get("value")?,
        source: row.try_get("source")?,
        recorded_at: row.try_get("recorded_at")?,
        recorded_by_name: row.try_get("recorded_by_name")?,
        created_at: row.try_get("created_at")?,
    })
}

fn incident_from_row(row: &sqlx::postgres::PgRow) -> Result<IncidentRow, ApiError> {
    Ok(IncidentRow {
        id: row.try_get("id")?,
        metric_id: row.try_get("metric_id")?,
        metric_slug: row.try_get("metric_slug")?,
        metric_name: row.try_get("metric_name")?,
        severity: row.try_get("severity")?,
        status: row.try_get("status")?,
        breach_count: row.try_get("breach_count")?,
        first_value: row.try_get("first_value")?,
        last_value: row.try_get("last_value")?,
        opened_at: row.try_get("opened_at")?,
        last_breached_at: row.try_get("last_breached_at")?,
        acknowledged_at: row.try_get("acknowledged_at")?,
        acknowledged_by_name: row.try_get("acknowledged_by_name")?,
        resolved_at: row.try_get("resolved_at")?,
        resolved_by_name: row.try_get("resolved_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Whether another live metric of this center
/// already uses the slug.
pub async fn slug_taken(
    pool: &PgPool,
    center_id: &str,
    slug: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM observability_metrics \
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

pub async fn list_metrics(
    pool: &PgPool,
    center_id: &str,
    enabled: Option<bool>,
    kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MetricRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM observability_metrics \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::boolean IS NULL OR enabled = $2) \
           AND ($3::text IS NULL OR kind = $3)",
    )
    .bind(center_id)
    .bind(enabled)
    .bind(kind)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {METRIC_COLUMNS} {METRIC_FROM} \
         WHERE m.center_id = $1::uuid AND m.deleted_at IS NULL \
           AND ($2::boolean IS NULL OR m.enabled = $2) \
           AND ($3::text IS NULL OR m.kind = $3) \
         ORDER BY m.enabled DESC, m.slug ASC, m.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(enabled)
    .bind(kind)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut metrics = Vec::with_capacity(rows.len());
    for row in &rows {
        metrics.push(metric_from_row(row)?);
    }
    Ok((metrics, total))
}

pub async fn get_metric(
    pool: &PgPool,
    center_id: &str,
    metric_id: &str,
) -> Result<Option<MetricRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {METRIC_COLUMNS} {METRIC_FROM} \
         WHERE m.id = $1::uuid AND m.center_id = $2::uuid \
           AND m.deleted_at IS NULL"
    )))
    .bind(metric_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(metric_from_row).transpose()
}

/// Validated metric fields ready to persist.
pub struct MetricFields {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: String,
    pub unit: Option<String>,
    pub warn_threshold: Option<f64>,
    pub critical_threshold: Option<f64>,
    pub direction: String,
    pub enabled: bool,
}

pub async fn insert_metric_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &MetricFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO observability_metrics \
             (center_id, slug, name, description, kind, unit, \
              warn_threshold, critical_threshold, direction, \
              enabled, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, $9, \
                 $10, $11::uuid, $11::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.slug)
    .bind(&fields.name)
    .bind(&fields.description)
    .bind(&fields.kind)
    .bind(&fields.unit)
    .bind(fields.warn_threshold)
    .bind(fields.critical_threshold)
    .bind(&fields.direction)
    .bind(fields.enabled)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_metric_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    metric_id: &str,
    fields: &MetricFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE observability_metrics SET \
             slug = $3, name = $4, description = $5, \
             kind = $6, unit = $7, warn_threshold = $8, \
             critical_threshold = $9, direction = $10, \
             enabled = $11, updated_at = now(), \
             updated_by = $12::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(metric_id)
    .bind(center_id)
    .bind(&fields.slug)
    .bind(&fields.name)
    .bind(&fields.description)
    .bind(&fields.kind)
    .bind(&fields.unit)
    .bind(fields.warn_threshold)
    .bind(fields.critical_threshold)
    .bind(&fields.direction)
    .bind(fields.enabled)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one metric row and returns its enabled
/// flag plus threshold settings, so sample
/// recording and incident dedupe serialize per
/// metric.
pub struct LockedMetric {
    pub enabled: bool,
    pub kind: String,
    pub direction: String,
    pub warn_threshold: Option<f64>,
    pub critical_threshold: Option<f64>,
}

pub async fn lock_metric_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    metric_id: &str,
) -> Result<Option<LockedMetric>, ApiError> {
    let row = sqlx::query(
        "SELECT enabled, kind, direction, warn_threshold, \
                critical_threshold \
         FROM observability_metrics \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(metric_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedMetric {
            enabled: row.try_get("enabled")?,
            kind: row.try_get("kind")?,
            direction: row.try_get("direction")?,
            warn_threshold: row.try_get("warn_threshold")?,
            critical_threshold: row.try_get("critical_threshold")?,
        })
    })
    .transpose()
}

pub async fn set_metric_enabled_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    metric_id: &str,
    target: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE observability_metrics SET enabled = ($3 = 'enabled'), \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(metric_id)
    .bind(center_id)
    .bind(target)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_metric_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    metric_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE observability_metrics SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(metric_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Live incident count of one metric, read
/// inside the delete transaction.
pub async fn live_incidents_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    metric_id: &str,
) -> Result<i64, ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM observability_incidents \
         WHERE center_id = $1::uuid AND metric_id = $2::uuid \
           AND status IN ('open', 'acknowledged')",
    )
    .bind(center_id)
    .bind(metric_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(total)
}

pub async fn list_samples(
    pool: &PgPool,
    center_id: &str,
    metric_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SampleRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM observability_samples \
         WHERE center_id = $1::uuid AND metric_id = $2::uuid",
    )
    .bind(center_id)
    .bind(metric_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SAMPLE_COLUMNS} {SAMPLE_FROM} \
         WHERE s.center_id = $1::uuid AND s.metric_id = $2::uuid \
         ORDER BY s.recorded_at DESC, s.created_at DESC, s.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(metric_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut samples = Vec::with_capacity(rows.len());
    for row in &rows {
        samples.push(sample_from_row(row)?);
    }
    Ok((samples, total))
}

pub async fn get_sample(
    pool: &PgPool,
    center_id: &str,
    sample_id: &str,
) -> Result<Option<SampleRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SAMPLE_COLUMNS} {SAMPLE_FROM} \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid"
    )))
    .bind(sample_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(sample_from_row).transpose()
}

pub async fn insert_sample_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    metric_id: &str,
    value: f64,
    source: &str,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO observability_samples \
             (center_id, metric_id, value, source, created_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(metric_id)
    .bind(value)
    .bind(source)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// The live incident of one metric, if any,
/// locked for the dedupe update.
pub struct LiveIncident {
    pub id: String,
    pub status: String,
    pub breach_count: i32,
}

pub async fn lock_live_incident_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    metric_id: &str,
) -> Result<Option<LiveIncident>, ApiError> {
    let row = sqlx::query(
        "SELECT id::text AS id, status, breach_count \
         FROM observability_incidents \
         WHERE center_id = $1::uuid AND metric_id = $2::uuid \
           AND status IN ('open', 'acknowledged') \
         FOR UPDATE",
    )
    .bind(center_id)
    .bind(metric_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LiveIncident {
            id: row.try_get("id")?,
            status: row.try_get("status")?,
            breach_count: row.try_get("breach_count")?,
        })
    })
    .transpose()
}

pub async fn insert_incident_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    metric_id: &str,
    sample_id: &str,
    severity: &str,
    value: f64,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO observability_incidents \
             (center_id, metric_id, first_sample_id, \
              last_sample_id, severity, first_value, \
              last_value, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $3::uuid, $4, \
                 $5, $5, $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(metric_id)
    .bind(sample_id)
    .bind(severity)
    .bind(value)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Folds one more breaching sample into the
/// live incident: the breach count grows, the
/// last value moves and the severity only ever
/// escalates.
pub async fn touch_incident_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    incident_id: &str,
    sample_id: &str,
    severity: &str,
    value: f64,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE observability_incidents SET \
             last_sample_id = $3::uuid, \
             severity = CASE WHEN $4 = 'critical' \
                 THEN 'critical' ELSE severity END, \
             breach_count = breach_count + 1, \
             last_value = $5, last_breached_at = now(), \
             updated_at = now(), updated_by = $6::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(incident_id)
    .bind(center_id)
    .bind(sample_id)
    .bind(severity)
    .bind(value)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn list_incidents(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    severity: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<IncidentRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM observability_incidents \
         WHERE center_id = $1::uuid \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR severity = $3)",
    )
    .bind(center_id)
    .bind(status)
    .bind(severity)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {INCIDENT_COLUMNS} {INCIDENT_FROM} \
         WHERE i.center_id = $1::uuid \
           AND ($2::text IS NULL OR i.status = $2) \
           AND ($3::text IS NULL OR i.severity = $3) \
         ORDER BY CASE i.status WHEN 'open' THEN 0 \
             WHEN 'acknowledged' THEN 1 ELSE 2 END, \
             i.opened_at DESC, i.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(status)
    .bind(severity)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut incidents = Vec::with_capacity(rows.len());
    for row in &rows {
        incidents.push(incident_from_row(row)?);
    }
    Ok((incidents, total))
}

pub async fn get_incident(
    pool: &PgPool,
    center_id: &str,
    incident_id: &str,
) -> Result<Option<IncidentRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {INCIDENT_COLUMNS} {INCIDENT_FROM} \
         WHERE i.id = $1::uuid AND i.center_id = $2::uuid"
    )))
    .bind(incident_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(incident_from_row).transpose()
}

/// Locks one incident row and returns its
/// status and severity.
pub async fn lock_incident_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    incident_id: &str,
) -> Result<Option<(String, String)>, ApiError> {
    let row = sqlx::query(
        "SELECT status, severity FROM observability_incidents \
         WHERE id = $1::uuid AND center_id = $2::uuid \
         FOR UPDATE",
    )
    .bind(incident_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>((
            row.try_get::<String, _>("status")?,
            row.try_get::<String, _>("severity")?,
        ))
    })
    .transpose()
}

pub async fn set_incident_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    incident_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE observability_incidents SET status = $3, \
             acknowledged_at = CASE WHEN $3 = 'acknowledged' \
                 THEN now() ELSE acknowledged_at END, \
             acknowledged_by = CASE WHEN $3 = 'acknowledged' \
                 THEN $4::uuid ELSE acknowledged_by END, \
             resolved_at = CASE WHEN $3 = 'resolved' \
                 THEN now() ELSE resolved_at END, \
             resolved_by = CASE WHEN $3 = 'resolved' \
                 THEN $4::uuid ELSE resolved_by END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(incident_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM observability_metrics \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS metrics_total, \
           (SELECT count(*) FROM observability_metrics \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL AND enabled) \
               AS metrics_enabled, \
           (SELECT count(*) FROM observability_metrics \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL AND NOT enabled) \
               AS metrics_disabled, \
           (SELECT count(*) FROM observability_samples \
            WHERE center_id = $1::uuid) AS samples_total, \
           (SELECT count(*) FROM observability_incidents \
            WHERE center_id = $1::uuid \
              AND status = 'open') AS incidents_open, \
           (SELECT count(*) FROM observability_incidents \
            WHERE center_id = $1::uuid \
              AND status = 'acknowledged') \
               AS incidents_acknowledged, \
           (SELECT count(*) FROM observability_incidents \
            WHERE center_id = $1::uuid \
              AND status = 'resolved') \
               AS incidents_resolved, \
           (SELECT count(*) FROM observability_incidents \
            WHERE center_id = $1::uuid \
              AND status IN ('open', 'acknowledged') \
              AND severity = 'critical') \
               AS incidents_critical_live, \
           (SELECT max(recorded_at)::text \
            FROM observability_samples \
            WHERE center_id = $1::uuid) AS latest_sample_at, \
           (SELECT max(opened_at)::text \
            FROM observability_incidents \
            WHERE center_id = $1::uuid) AS latest_incident_at",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        metrics_total: row.try_get("metrics_total")?,
        metrics_enabled: row.try_get("metrics_enabled")?,
        metrics_disabled: row.try_get("metrics_disabled")?,
        samples_total: row.try_get("samples_total")?,
        incidents_open: row.try_get("incidents_open")?,
        incidents_acknowledged: row.try_get("incidents_acknowledged")?,
        incidents_resolved: row.try_get("incidents_resolved")?,
        incidents_critical_live: row.try_get("incidents_critical_live")?,
        latest_sample_at: row.try_get("latest_sample_at")?,
        latest_incident_at: row.try_get("latest_incident_at")?,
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
