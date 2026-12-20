//! SQL repository for feature flags, A/B
//! assignment and the status page (phase 9,
//! feature 81): every query is scoped by the
//! caller's `center_id`, and writes run inside the
//! service transaction together with their audit
//! rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// One feature flag of the caller's center.
#[derive(Debug)]
pub struct FlagRow {
    pub id: String,
    pub flag_key: String,
    pub name: String,
    pub description: Option<String>,
    pub status: String,
    pub rollout_percent: i32,
    pub treatment_percent: i32,
    pub created_by_name: Option<String>,
    pub activated_at: Option<String>,
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One status incident of the caller's center.
#[derive(Debug)]
pub struct IncidentRow {
    pub id: String,
    pub title: String,
    pub message: Option<String>,
    pub severity: String,
    pub status: String,
    pub created_by_name: Option<String>,
    pub started_at: String,
    pub resolved_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Flag and incident counts for the summary cards
/// and the overall status-page state.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub flags_total: i64,
    pub flags_draft: i64,
    pub flags_active: i64,
    pub flags_paused: i64,
    pub flags_archived: i64,
    pub incidents_open: i64,
    pub incidents_open_minor: i64,
    pub incidents_open_major: i64,
    pub incidents_open_critical: i64,
    pub incidents_resolved: i64,
    pub latest_incident_at: Option<String>,
}

const FLAG_COLUMNS: &str = "f.id::text AS id, f.flag_key, f.name, \
     f.description, f.status, f.rollout_percent, \
     f.treatment_percent, \
     creator.full_name AS created_by_name, \
     f.activated_at::text AS activated_at, \
     f.archived_at::text AS archived_at, \
     f.created_at::text AS created_at, \
     f.updated_at::text AS updated_at";

const FLAG_FROM: &str = "FROM feature_flags f \
     LEFT JOIN users creator ON creator.id = f.created_by";

fn flag_from_row(row: &sqlx::postgres::PgRow) -> Result<FlagRow, ApiError> {
    Ok(FlagRow {
        id: row.try_get("id")?,
        flag_key: row.try_get("flag_key")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        status: row.try_get("status")?,
        rollout_percent: row.try_get("rollout_percent")?,
        treatment_percent: row.try_get("treatment_percent")?,
        created_by_name: row.try_get("created_by_name")?,
        activated_at: row.try_get("activated_at")?,
        archived_at: row.try_get("archived_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const INCIDENT_COLUMNS: &str = "i.id::text AS id, i.title, i.message, \
     i.severity, i.status, \
     creator.full_name AS created_by_name, \
     i.started_at::text AS started_at, \
     i.resolved_at::text AS resolved_at, \
     i.created_at::text AS created_at, \
     i.updated_at::text AS updated_at";

const INCIDENT_FROM: &str = "FROM status_incidents i \
     LEFT JOIN users creator ON creator.id = i.created_by";

fn incident_from_row(row: &sqlx::postgres::PgRow) -> Result<IncidentRow, ApiError> {
    Ok(IncidentRow {
        id: row.try_get("id")?,
        title: row.try_get("title")?,
        message: row.try_get("message")?,
        severity: row.try_get("severity")?,
        status: row.try_get("status")?,
        created_by_name: row.try_get("created_by_name")?,
        started_at: row.try_get("started_at")?,
        resolved_at: row.try_get("resolved_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Flag list filters, already validated.
pub struct FlagFilter<'a> {
    pub status: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_flags(
    pool: &PgPool,
    center_id: &str,
    filter: &FlagFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<FlagRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM feature_flags \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL \
                OR flag_key ILIKE '%' || $3 || '%' \
                OR name ILIKE '%' || $3 || '%')",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.search)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FLAG_COLUMNS} {FLAG_FROM} \
         WHERE f.center_id = $1::uuid \
           AND f.deleted_at IS NULL \
           AND ($2::text IS NULL OR f.status = $2) \
           AND ($3::text IS NULL \
                OR f.flag_key ILIKE '%' || $3 || '%' \
                OR f.name ILIKE '%' || $3 || '%') \
         ORDER BY CASE f.status \
                      WHEN 'active' THEN 0 \
                      WHEN 'paused' THEN 1 \
                      WHEN 'draft' THEN 2 \
                      ELSE 3 END, \
                  f.flag_key \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.search)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let flags = rows.iter().map(flag_from_row).collect::<Result<_, _>>()?;
    Ok((flags, total))
}

pub async fn fetch_flag(
    pool: &PgPool,
    center_id: &str,
    flag_id: &str,
) -> Result<Option<FlagRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FLAG_COLUMNS} {FLAG_FROM} \
         WHERE f.id = $1::uuid AND f.center_id = $2::uuid \
           AND f.deleted_at IS NULL"
    )))
    .bind(flag_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(flag_from_row).transpose()
}

pub async fn fetch_flag_by_key(
    pool: &PgPool,
    center_id: &str,
    flag_key: &str,
) -> Result<Option<FlagRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FLAG_COLUMNS} {FLAG_FROM} \
         WHERE f.flag_key = $1 AND f.center_id = $2::uuid \
           AND f.deleted_at IS NULL"
    )))
    .bind(flag_key)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(flag_from_row).transpose()
}

/// Editable flag fields, already validated. The
/// key is set at creation and never changes, so
/// bucket assignments stay stable.
pub struct FlagFields<'a> {
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub rollout_percent: i32,
    pub treatment_percent: i32,
}

/// Inserts a draft flag. Returns the raw database
/// error so the service can map the live-key
/// unique-index race to the same conflict the
/// pre-check returns.
pub async fn insert_flag(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    flag_key: &str,
    fields: &FlagFields<'_>,
) -> Result<String, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        "INSERT INTO feature_flags \
             (center_id, flag_key, name, description, \
              rollout_percent, treatment_percent, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(flag_key)
    .bind(fields.name)
    .bind(fields.description)
    .bind(fields.rollout_percent)
    .bind(fields.treatment_percent)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await
}

pub async fn update_flag(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    flag_id: &str,
    user_id: &str,
    fields: &FlagFields<'_>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE feature_flags \
         SET name = $3, description = $4, \
             rollout_percent = $5, \
             treatment_percent = $6, \
             updated_at = now(), updated_by = $7::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(flag_id)
    .bind(center_id)
    .bind(fields.name)
    .bind(fields.description)
    .bind(fields.rollout_percent)
    .bind(fields.treatment_percent)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The lifecycle fields a manager write checks
/// under a row lock.
pub struct LockedFlag {
    pub flag_key: String,
    pub status: String,
    pub rollout_percent: i32,
    pub treatment_percent: i32,
}

pub async fn lock_flag(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    flag_id: &str,
) -> Result<Option<LockedFlag>, ApiError> {
    let row = sqlx::query(
        "SELECT flag_key, status, rollout_percent, \
                treatment_percent \
         FROM feature_flags \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(flag_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedFlag {
            flag_key: row.try_get("flag_key")?,
            status: row.try_get("status")?,
            rollout_percent: row.try_get("rollout_percent")?,
            treatment_percent: row.try_get("treatment_percent")?,
        })),
        None => Ok(None),
    }
}

/// Moves a flag to `status`, stamping the
/// activation or archive time when the target
/// status carries one.
pub async fn set_flag_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    flag_id: &str,
    user_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE feature_flags \
         SET status = $3, \
             activated_at = CASE WHEN $3 = 'active' \
                                 THEN now() \
                                 ELSE activated_at END, \
             archived_at = CASE WHEN $3 = 'archived' \
                                THEN now() \
                                ELSE archived_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(flag_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn soft_delete_flag(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    flag_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE feature_flags \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(flag_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Incident list filters, already validated.
pub struct IncidentFilter<'a> {
    pub status: Option<&'a str>,
    pub severity: Option<&'a str>,
}

pub async fn list_incidents(
    pool: &PgPool,
    center_id: &str,
    filter: &IncidentFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<IncidentRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM status_incidents \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR severity = $3)",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.severity)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {INCIDENT_COLUMNS} {INCIDENT_FROM} \
         WHERE i.center_id = $1::uuid \
           AND i.deleted_at IS NULL \
           AND ($2::text IS NULL OR i.status = $2) \
           AND ($3::text IS NULL OR i.severity = $3) \
         ORDER BY CASE WHEN i.status = 'resolved' \
                       THEN 1 ELSE 0 END, \
                  i.started_at DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.severity)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let incidents = rows
        .iter()
        .map(incident_from_row)
        .collect::<Result<_, _>>()?;
    Ok((incidents, total))
}

/// Incident fields, already validated.
pub struct IncidentFields<'a> {
    pub title: &'a str,
    pub message: Option<&'a str>,
    pub severity: &'a str,
    pub status: &'a str,
}

pub async fn insert_incident(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &IncidentFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO status_incidents \
             (center_id, title, message, severity, \
              status, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, \
                 $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.title)
    .bind(fields.message)
    .bind(fields.severity)
    .bind(fields.status)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn fetch_incident(
    pool: &PgPool,
    center_id: &str,
    incident_id: &str,
) -> Result<Option<IncidentRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {INCIDENT_COLUMNS} {INCIDENT_FROM} \
         WHERE i.id = $1::uuid AND i.center_id = $2::uuid \
           AND i.deleted_at IS NULL"
    )))
    .bind(incident_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(incident_from_row).transpose()
}

/// The lifecycle fields a manager write checks
/// under a row lock.
pub struct LockedIncident {
    pub severity: String,
    pub status: String,
}

pub async fn lock_incident(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    incident_id: &str,
) -> Result<Option<LockedIncident>, ApiError> {
    let row = sqlx::query(
        "SELECT severity, status FROM status_incidents \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(incident_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedIncident {
            severity: row.try_get("severity")?,
            status: row.try_get("status")?,
        })),
        None => Ok(None),
    }
}

/// Moves an incident to `status`, stamping the
/// resolution time when it resolves.
pub async fn set_incident_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    incident_id: &str,
    user_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE status_incidents \
         SET status = $3, \
             resolved_at = CASE WHEN $3 = 'resolved' \
                                THEN now() \
                                ELSE resolved_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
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
           (SELECT count(*) FROM feature_flags \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS flags_total, \
           (SELECT count(*) FROM feature_flags \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'draft') AS flags_draft, \
           (SELECT count(*) FROM feature_flags \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'active') AS flags_active, \
           (SELECT count(*) FROM feature_flags \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'paused') AS flags_paused, \
           (SELECT count(*) FROM feature_flags \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'archived') AS flags_archived, \
           (SELECT count(*) FROM status_incidents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status <> 'resolved') \
              AS incidents_open, \
           (SELECT count(*) FROM status_incidents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status <> 'resolved' \
              AND severity = 'minor') \
              AS incidents_open_minor, \
           (SELECT count(*) FROM status_incidents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status <> 'resolved' \
              AND severity = 'major') \
              AS incidents_open_major, \
           (SELECT count(*) FROM status_incidents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status <> 'resolved' \
              AND severity = 'critical') \
              AS incidents_open_critical, \
           (SELECT count(*) FROM status_incidents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'resolved') \
              AS incidents_resolved, \
           (SELECT max(started_at)::text \
            FROM status_incidents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) \
              AS latest_incident_at",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        flags_total: row.try_get("flags_total")?,
        flags_draft: row.try_get("flags_draft")?,
        flags_active: row.try_get("flags_active")?,
        flags_paused: row.try_get("flags_paused")?,
        flags_archived: row.try_get("flags_archived")?,
        incidents_open: row.try_get("incidents_open")?,
        incidents_open_minor: row.try_get("incidents_open_minor")?,
        incidents_open_major: row.try_get("incidents_open_major")?,
        incidents_open_critical: row.try_get("incidents_open_critical")?,
        incidents_resolved: row.try_get("incidents_resolved")?,
        latest_incident_at: row.try_get("latest_incident_at")?,
    })
}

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
