//! SQL repository for the offline/PWA,
//! multilingual and accessibility foundation
//! (feature 80): every query is scoped by the
//! caller's `center_id`, and writes run inside the
//! service transaction together with their audit
//! rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// Center-level PWA/offline/locale settings. A
/// center without a stored row reads the defaults
/// with `is_configured` false.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent client-experience switches stored as separate columns"
)]
#[derive(Debug, Clone)]
pub struct SettingsRow {
    pub is_configured: bool,
    pub pwa_enabled: bool,
    pub offline_cache_enabled: bool,
    pub default_locale: String,
    pub allow_english: bool,
    pub cache_ttl_hours: i32,
    pub max_offline_queue_items: i32,
    pub accessibility_statement: Option<String>,
    pub updated_by_name: Option<String>,
    pub updated_at: Option<String>,
}

impl Default for SettingsRow {
    fn default() -> Self {
        Self {
            is_configured: false,
            pwa_enabled: true,
            offline_cache_enabled: true,
            default_locale: "vi".to_string(),
            allow_english: true,
            cache_ttl_hours: 24,
            max_offline_queue_items: 200,
            accessibility_statement: None,
            updated_by_name: None,
            updated_at: None,
        }
    }
}

/// One user's locale and accessibility
/// preferences. A user without a stored row reads
/// defaults derived from the center settings.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent client-experience switches stored as separate columns"
)]
#[derive(Debug, Clone)]
pub struct PreferencesRow {
    pub is_configured: bool,
    pub locale: String,
    pub text_scale_percent: i32,
    pub reduced_motion: bool,
    pub high_contrast: bool,
    pub offline_enabled: bool,
    pub updated_at: Option<String>,
}

/// One registered offline sync batch: counts and
/// outcomes only, never queued payloads.
#[derive(Debug)]
pub struct SyncBatchRow {
    pub id: String,
    pub client_batch_id: String,
    pub platform: String,
    pub device_label: Option<String>,
    pub app_version: Option<String>,
    pub queued_count: i32,
    pub applied_count: i32,
    pub failed_count: i32,
    pub status: String,
    pub user_name: Option<String>,
    pub completed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Sync batch and preference counts for the
/// summary cards, scoped by the service (own
/// batches for regular users, center-wide for
/// managers).
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub batches_total: i64,
    pub batches_open: i64,
    pub batches_completed: i64,
    pub batches_completed_with_errors: i64,
    pub batches_failed: i64,
    pub queued_total: i64,
    pub applied_total: i64,
    pub failed_total: i64,
    pub preferences_configured: i64,
    pub latest_batch_at: Option<String>,
}

const SETTINGS_COLUMNS: &str = "s.pwa_enabled, s.offline_cache_enabled, \
     s.default_locale, s.allow_english, s.cache_ttl_hours, \
     s.max_offline_queue_items, s.accessibility_statement, \
     updater.full_name AS updated_by_name, \
     s.updated_at::text AS updated_at";

pub async fn fetch_settings(pool: &PgPool, center_id: &str) -> Result<SettingsRow, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SETTINGS_COLUMNS} \
         FROM center_client_settings s \
         LEFT JOIN users updater ON updater.id = s.updated_by \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL"
    )))
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => Ok(SettingsRow {
            is_configured: true,
            pwa_enabled: row.try_get("pwa_enabled")?,
            offline_cache_enabled: row.try_get("offline_cache_enabled")?,
            default_locale: row.try_get("default_locale")?,
            allow_english: row.try_get("allow_english")?,
            cache_ttl_hours: row.try_get("cache_ttl_hours")?,
            max_offline_queue_items: row.try_get("max_offline_queue_items")?,
            accessibility_statement: row.try_get("accessibility_statement")?,
            updated_by_name: row.try_get("updated_by_name")?,
            updated_at: row.try_get("updated_at")?,
        }),
        None => Ok(SettingsRow::default()),
    }
}

/// Editable center settings, already validated.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent client-experience switches stored as separate columns"
)]
pub struct SettingsFields<'a> {
    pub pwa_enabled: bool,
    pub offline_cache_enabled: bool,
    pub default_locale: &'a str,
    pub allow_english: bool,
    pub cache_ttl_hours: i32,
    pub max_offline_queue_items: i32,
    pub accessibility_statement: Option<&'a str>,
}

pub async fn upsert_settings(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &SettingsFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO center_client_settings \
             (center_id, pwa_enabled, offline_cache_enabled, \
              default_locale, allow_english, cache_ttl_hours, \
              max_offline_queue_items, accessibility_statement, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, \
                 $9::uuid, $9::uuid) \
         ON CONFLICT (center_id) WHERE deleted_at IS NULL \
         DO UPDATE SET pwa_enabled = EXCLUDED.pwa_enabled, \
              offline_cache_enabled = EXCLUDED.offline_cache_enabled, \
              default_locale = EXCLUDED.default_locale, \
              allow_english = EXCLUDED.allow_english, \
              cache_ttl_hours = EXCLUDED.cache_ttl_hours, \
              max_offline_queue_items = \
                  EXCLUDED.max_offline_queue_items, \
              accessibility_statement = \
                  EXCLUDED.accessibility_statement, \
              updated_at = now(), updated_by = EXCLUDED.updated_by \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.pwa_enabled)
    .bind(fields.offline_cache_enabled)
    .bind(fields.default_locale)
    .bind(fields.allow_english)
    .bind(fields.cache_ttl_hours)
    .bind(fields.max_offline_queue_items)
    .bind(fields.accessibility_statement)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn fetch_preferences(
    pool: &PgPool,
    center_id: &str,
    user_id: &str,
) -> Result<Option<PreferencesRow>, ApiError> {
    let row = sqlx::query(
        "SELECT locale, text_scale_percent, reduced_motion, \
                high_contrast, offline_enabled, \
                updated_at::text AS updated_at \
         FROM user_client_preferences \
         WHERE center_id = $1::uuid AND user_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => Ok(Some(PreferencesRow {
            is_configured: true,
            locale: row.try_get("locale")?,
            text_scale_percent: row.try_get("text_scale_percent")?,
            reduced_motion: row.try_get("reduced_motion")?,
            high_contrast: row.try_get("high_contrast")?,
            offline_enabled: row.try_get("offline_enabled")?,
            updated_at: row.try_get("updated_at")?,
        })),
        None => Ok(None),
    }
}

/// Editable user preferences, already validated.
pub struct PreferencesFields<'a> {
    pub locale: &'a str,
    pub text_scale_percent: i32,
    pub reduced_motion: bool,
    pub high_contrast: bool,
    pub offline_enabled: bool,
}

pub async fn upsert_preferences(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &PreferencesFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO user_client_preferences \
             (center_id, user_id, locale, text_scale_percent, \
              reduced_motion, high_contrast, offline_enabled, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, \
                 $2::uuid, $2::uuid) \
         ON CONFLICT (center_id, user_id) WHERE deleted_at IS NULL \
         DO UPDATE SET locale = EXCLUDED.locale, \
              text_scale_percent = EXCLUDED.text_scale_percent, \
              reduced_motion = EXCLUDED.reduced_motion, \
              high_contrast = EXCLUDED.high_contrast, \
              offline_enabled = EXCLUDED.offline_enabled, \
              updated_at = now(), updated_by = EXCLUDED.updated_by \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(user_id)
    .bind(fields.locale)
    .bind(fields.text_scale_percent)
    .bind(fields.reduced_motion)
    .bind(fields.high_contrast)
    .bind(fields.offline_enabled)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

const BATCH_COLUMNS: &str = "b.id::text AS id, b.client_batch_id, \
     b.platform, b.device_label, b.app_version, b.queued_count, \
     b.applied_count, b.failed_count, b.status, \
     owner.full_name AS user_name, \
     b.completed_at::text AS completed_at, \
     b.created_at::text AS created_at, \
     b.updated_at::text AS updated_at";

const BATCH_FROM: &str = "FROM offline_sync_batches b \
     LEFT JOIN users owner ON owner.id = b.user_id";

fn batch_from_row(row: &sqlx::postgres::PgRow) -> Result<SyncBatchRow, ApiError> {
    Ok(SyncBatchRow {
        id: row.try_get("id")?,
        client_batch_id: row.try_get("client_batch_id")?,
        platform: row.try_get("platform")?,
        device_label: row.try_get("device_label")?,
        app_version: row.try_get("app_version")?,
        queued_count: row.try_get("queued_count")?,
        applied_count: row.try_get("applied_count")?,
        failed_count: row.try_get("failed_count")?,
        status: row.try_get("status")?,
        user_name: row.try_get("user_name")?,
        completed_at: row.try_get("completed_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Batch list filters, already validated. A null
/// owner reads the whole center (managers only,
/// enforced by the service).
pub struct BatchFilter<'a> {
    pub status: Option<&'a str>,
    pub owner_user_id: Option<&'a str>,
}

pub async fn list_batches(
    pool: &PgPool,
    center_id: &str,
    filter: &BatchFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SyncBatchRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM offline_sync_batches \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::uuid IS NULL OR user_id = $3::uuid)",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.owner_user_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {BATCH_COLUMNS} {BATCH_FROM} \
         WHERE b.center_id = $1::uuid AND b.deleted_at IS NULL \
           AND ($2::text IS NULL OR b.status = $2) \
           AND ($3::uuid IS NULL OR b.user_id = $3::uuid) \
         ORDER BY b.created_at DESC, b.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.owner_user_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let batches = rows.iter().map(batch_from_row).collect::<Result<_, _>>()?;
    Ok((batches, total))
}

pub async fn fetch_batch(
    pool: &PgPool,
    center_id: &str,
    batch_id: &str,
    owner_user_id: Option<&str>,
) -> Result<Option<SyncBatchRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {BATCH_COLUMNS} {BATCH_FROM} \
         WHERE b.id = $1::uuid AND b.center_id = $2::uuid \
           AND b.deleted_at IS NULL \
           AND ($3::uuid IS NULL OR b.user_id = $3::uuid)"
    )))
    .bind(batch_id)
    .bind(center_id)
    .bind(owner_user_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(batch_from_row).transpose()
}

pub async fn fetch_batch_by_client_id(
    pool: &PgPool,
    center_id: &str,
    user_id: &str,
    client_batch_id: &str,
) -> Result<Option<SyncBatchRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {BATCH_COLUMNS} {BATCH_FROM} \
         WHERE b.center_id = $1::uuid AND b.user_id = $2::uuid \
           AND b.client_batch_id = $3 AND b.deleted_at IS NULL"
    )))
    .bind(center_id)
    .bind(user_id)
    .bind(client_batch_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(batch_from_row).transpose()
}

/// New batch fields, already validated.
pub struct BatchFields<'a> {
    pub client_batch_id: &'a str,
    pub platform: &'a str,
    pub device_label: Option<&'a str>,
    pub app_version: Option<&'a str>,
    pub queued_count: i32,
}

/// Inserts one batch. Returns the raw database
/// error so the service can map the client-id
/// unique-index race to the idempotent re-read.
pub async fn insert_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &BatchFields<'_>,
) -> Result<String, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        "INSERT INTO offline_sync_batches \
             (center_id, user_id, client_batch_id, platform, \
              device_label, app_version, queued_count, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, \
                 $2::uuid, $2::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(user_id)
    .bind(fields.client_batch_id)
    .bind(fields.platform)
    .bind(fields.device_label)
    .bind(fields.app_version)
    .bind(fields.queued_count)
    .fetch_one(&mut **tx)
    .await
}

/// The outcome fields a completion report checks
/// under a row lock.
pub struct LockedBatch {
    pub queued_count: i32,
    pub applied_count: i32,
    pub failed_count: i32,
    pub status: String,
}

pub async fn lock_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
    owner_user_id: Option<&str>,
) -> Result<Option<LockedBatch>, ApiError> {
    let row = sqlx::query(
        "SELECT queued_count, applied_count, failed_count, status \
         FROM offline_sync_batches \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
           AND ($3::uuid IS NULL OR user_id = $3::uuid) \
         FOR UPDATE",
    )
    .bind(batch_id)
    .bind(center_id)
    .bind(owner_user_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedBatch {
            queued_count: row.try_get("queued_count")?,
            applied_count: row.try_get("applied_count")?,
            failed_count: row.try_get("failed_count")?,
            status: row.try_get("status")?,
        })),
        None => Ok(None),
    }
}

pub async fn set_batch_outcome(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
    user_id: &str,
    applied_count: i32,
    failed_count: i32,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE offline_sync_batches \
         SET applied_count = $3, failed_count = $4, status = $5, \
             completed_at = CASE \
                 WHEN $5 IN ('completed', \
                             'completed_with_errors', 'failed') \
                 THEN COALESCE(completed_at, now()) \
                 ELSE completed_at END, \
             updated_at = now(), updated_by = $6::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(batch_id)
    .bind(center_id)
    .bind(applied_count)
    .bind(failed_count)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn summary(
    pool: &PgPool,
    center_id: &str,
    owner_user_id: Option<&str>,
) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           count(*) AS batches_total, \
           count(*) FILTER (WHERE status IN \
               ('received', 'in_progress')) AS batches_open, \
           count(*) FILTER (WHERE status = 'completed') \
               AS batches_completed, \
           count(*) FILTER \
               (WHERE status = 'completed_with_errors') \
               AS batches_completed_with_errors, \
           count(*) FILTER (WHERE status = 'failed') \
               AS batches_failed, \
           COALESCE(sum(queued_count), 0)::bigint \
               AS queued_total, \
           COALESCE(sum(applied_count), 0)::bigint \
               AS applied_total, \
           COALESCE(sum(failed_count), 0)::bigint \
               AS failed_total, \
           max(created_at)::text AS latest_batch_at \
         FROM offline_sync_batches \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::uuid IS NULL OR user_id = $2::uuid)",
    )
    .bind(center_id)
    .bind(owner_user_id)
    .fetch_one(pool)
    .await?;
    let preferences_configured: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM user_client_preferences \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::uuid IS NULL OR user_id = $2::uuid)",
    )
    .bind(center_id)
    .bind(owner_user_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        batches_total: row.try_get("batches_total")?,
        batches_open: row.try_get("batches_open")?,
        batches_completed: row.try_get("batches_completed")?,
        batches_completed_with_errors: row.try_get("batches_completed_with_errors")?,
        batches_failed: row.try_get("batches_failed")?,
        queued_total: row.try_get("queued_total")?,
        applied_total: row.try_get("applied_total")?,
        failed_total: row.try_get("failed_total")?,
        preferences_configured,
        latest_batch_at: row.try_get("latest_batch_at")?,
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
