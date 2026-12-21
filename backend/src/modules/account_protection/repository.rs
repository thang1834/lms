//! SQL repository for account sharing
//! protection (feature 67): every query is
//! scoped by the caller's `center_id`, and
//! writes run inside the service transaction
//! together with their audit rows. Real
//! `sessions` are never read or written by this
//! slice.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

/// The center sharing policy; defaults are
/// served when no row exists yet.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the policy toggles are independent center settings"
)]
pub struct SettingsRow {
    pub is_configured: bool,
    pub enabled: bool,
    pub max_mobile_devices: i32,
    pub max_tablet_devices: i32,
    pub max_pc_devices: i32,
    pub max_concurrent_sessions: i32,
    pub anomaly_window_hours: i32,
    pub anomaly_threshold: i32,
    pub enforcement_mode: String,
    pub watermark_enabled: bool,
    pub watermark_show_name: bool,
    pub watermark_show_code: bool,
    pub watermark_opacity_percent: i32,
    pub watermark_pattern: String,
    pub updated_at: Option<String>,
}

impl Default for SettingsRow {
    fn default() -> Self {
        Self {
            is_configured: false,
            enabled: true,
            max_mobile_devices: 1,
            max_tablet_devices: 1,
            max_pc_devices: 1,
            max_concurrent_sessions: 3,
            anomaly_window_hours: 24,
            anomaly_threshold: 5,
            enforcement_mode: "observe".to_string(),
            watermark_enabled: true,
            watermark_show_name: true,
            watermark_show_code: true,
            watermark_opacity_percent: 18,
            watermark_pattern: "diagonal".to_string(),
            updated_at: None,
        }
    }
}

/// One recorded sharing anomaly case.
#[derive(Debug, Clone)]
pub struct EventRow {
    pub id: String,
    pub member_label: String,
    pub member_code: Option<String>,
    pub user_id: Option<String>,
    pub kind: String,
    pub severity: String,
    pub device_type: Option<String>,
    pub observed_count: i32,
    pub threshold_count: i32,
    pub risk_score: i32,
    pub status: String,
    pub note: Option<String>,
    pub actions_total: i64,
    pub detected_at: String,
    pub reviewed_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One recorded enforcement action.
#[derive(Debug, Clone)]
pub struct ActionRow {
    pub id: String,
    pub event_id: Option<String>,
    pub member_label: String,
    pub member_code: Option<String>,
    pub user_id: Option<String>,
    pub action: String,
    pub status: String,
    pub reason: Option<String>,
    pub applied_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Registry counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub events_total: i64,
    pub events_open: i64,
    pub events_reviewing: i64,
    pub events_confirmed: i64,
    pub events_dismissed: i64,
    pub events_high_severity_open: i64,
    pub actions_total: i64,
    pub actions_recorded: i64,
    pub actions_applied: i64,
    pub latest_event_at: Option<String>,
}

const EVENT_COLUMNS: &str = "e.id::text AS id, e.member_label, e.member_code, \
    e.user_id::text AS user_id, e.kind, e.severity, e.device_type, \
    e.observed_count, e.threshold_count, e.risk_score, e.status, e.note, \
    (SELECT count(*) FROM enforcement_actions a \
     WHERE a.event_id = e.id AND a.deleted_at IS NULL) AS actions_total, \
    e.detected_at::text AS detected_at, \
    e.reviewed_at::text AS reviewed_at, \
    u.full_name AS created_by_name, \
    e.created_at::text AS created_at, \
    e.updated_at::text AS updated_at";

const ACTION_COLUMNS: &str = "a.id::text AS id, a.event_id::text AS event_id, \
    a.member_label, a.member_code, a.user_id::text AS user_id, \
    a.action, a.status, a.reason, \
    a.applied_at::text AS applied_at, \
    u.full_name AS created_by_name, \
    a.created_at::text AS created_at, \
    a.updated_at::text AS updated_at";

fn event_from_row(row: &sqlx::postgres::PgRow) -> Result<EventRow, ApiError> {
    Ok(EventRow {
        id: row.try_get("id")?,
        member_label: row.try_get("member_label")?,
        member_code: row.try_get("member_code")?,
        user_id: row.try_get("user_id")?,
        kind: row.try_get("kind")?,
        severity: row.try_get("severity")?,
        device_type: row.try_get("device_type")?,
        observed_count: row.try_get("observed_count")?,
        threshold_count: row.try_get("threshold_count")?,
        risk_score: row.try_get("risk_score")?,
        status: row.try_get("status")?,
        note: row.try_get("note")?,
        actions_total: row.try_get("actions_total")?,
        detected_at: row.try_get("detected_at")?,
        reviewed_at: row.try_get("reviewed_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn action_from_row(row: &sqlx::postgres::PgRow) -> Result<ActionRow, ApiError> {
    Ok(ActionRow {
        id: row.try_get("id")?,
        event_id: row.try_get("event_id")?,
        member_label: row.try_get("member_label")?,
        member_code: row.try_get("member_code")?,
        user_id: row.try_get("user_id")?,
        action: row.try_get("action")?,
        status: row.try_get("status")?,
        reason: row.try_get("reason")?,
        applied_at: row.try_get("applied_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub async fn get_settings(pool: &PgPool, center_id: &str) -> Result<SettingsRow, ApiError> {
    let row = sqlx::query(
        "SELECT enabled, max_mobile_devices, max_tablet_devices, \
                max_pc_devices, max_concurrent_sessions, \
                anomaly_window_hours, anomaly_threshold, \
                enforcement_mode, watermark_enabled, \
                watermark_show_name, watermark_show_code, \
                watermark_opacity_percent, watermark_pattern, \
                updated_at::text AS updated_at \
         FROM account_protection_settings WHERE center_id = $1::uuid",
    )
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(SettingsRow::default());
    };
    Ok(SettingsRow {
        is_configured: true,
        enabled: row.try_get("enabled")?,
        max_mobile_devices: row.try_get("max_mobile_devices")?,
        max_tablet_devices: row.try_get("max_tablet_devices")?,
        max_pc_devices: row.try_get("max_pc_devices")?,
        max_concurrent_sessions: row.try_get("max_concurrent_sessions")?,
        anomaly_window_hours: row.try_get("anomaly_window_hours")?,
        anomaly_threshold: row.try_get("anomaly_threshold")?,
        enforcement_mode: row.try_get("enforcement_mode")?,
        watermark_enabled: row.try_get("watermark_enabled")?,
        watermark_show_name: row.try_get("watermark_show_name")?,
        watermark_show_code: row.try_get("watermark_show_code")?,
        watermark_opacity_percent: row.try_get("watermark_opacity_percent")?,
        watermark_pattern: row.try_get("watermark_pattern")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Validated settings fields ready to persist.
#[expect(
    clippy::struct_excessive_bools,
    reason = "the policy toggles are independent center settings"
)]
pub struct SettingsFields {
    pub enabled: bool,
    pub max_mobile_devices: i32,
    pub max_tablet_devices: i32,
    pub max_pc_devices: i32,
    pub max_concurrent_sessions: i32,
    pub anomaly_window_hours: i32,
    pub anomaly_threshold: i32,
    pub enforcement_mode: String,
    pub watermark_enabled: bool,
    pub watermark_show_name: bool,
    pub watermark_show_code: bool,
    pub watermark_opacity_percent: i32,
    pub watermark_pattern: String,
}

pub async fn upsert_settings_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &SettingsFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO account_protection_settings \
             (center_id, enabled, max_mobile_devices, \
              max_tablet_devices, max_pc_devices, \
              max_concurrent_sessions, anomaly_window_hours, \
              anomaly_threshold, enforcement_mode, \
              watermark_enabled, watermark_show_name, \
              watermark_show_code, watermark_opacity_percent, \
              watermark_pattern, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, $9, $10, \
                 $11, $12, $13, $14, $15::uuid, $15::uuid) \
         ON CONFLICT (center_id) DO UPDATE SET \
             enabled = EXCLUDED.enabled, \
             max_mobile_devices = EXCLUDED.max_mobile_devices, \
             max_tablet_devices = EXCLUDED.max_tablet_devices, \
             max_pc_devices = EXCLUDED.max_pc_devices, \
             max_concurrent_sessions = \
                 EXCLUDED.max_concurrent_sessions, \
             anomaly_window_hours = EXCLUDED.anomaly_window_hours, \
             anomaly_threshold = EXCLUDED.anomaly_threshold, \
             enforcement_mode = EXCLUDED.enforcement_mode, \
             watermark_enabled = EXCLUDED.watermark_enabled, \
             watermark_show_name = EXCLUDED.watermark_show_name, \
             watermark_show_code = EXCLUDED.watermark_show_code, \
             watermark_opacity_percent = \
                 EXCLUDED.watermark_opacity_percent, \
             watermark_pattern = EXCLUDED.watermark_pattern, \
             updated_at = now(), updated_by = EXCLUDED.updated_by",
    )
    .bind(center_id)
    .bind(fields.enabled)
    .bind(fields.max_mobile_devices)
    .bind(fields.max_tablet_devices)
    .bind(fields.max_pc_devices)
    .bind(fields.max_concurrent_sessions)
    .bind(fields.anomaly_window_hours)
    .bind(fields.anomaly_threshold)
    .bind(&fields.enforcement_mode)
    .bind(fields.watermark_enabled)
    .bind(fields.watermark_show_name)
    .bind(fields.watermark_show_code)
    .bind(fields.watermark_opacity_percent)
    .bind(&fields.watermark_pattern)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Whether the account exists in this center.
pub async fn user_in_center(
    pool: &PgPool,
    center_id: &str,
    user_id: &str,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM users \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(user_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_events(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<EventRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sharing_events \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2)",
    )
    .bind(center_id)
    .bind(status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {EVENT_COLUMNS} FROM sharing_events e \
         LEFT JOIN users u ON u.id = e.created_by \
         WHERE e.center_id = $1::uuid AND e.deleted_at IS NULL \
           AND ($2::text IS NULL OR e.status = $2) \
         ORDER BY e.created_at DESC, e.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut events = Vec::with_capacity(rows.len());
    for row in &rows {
        events.push(event_from_row(row)?);
    }
    Ok((events, total))
}

pub async fn get_event(
    pool: &PgPool,
    center_id: &str,
    event_id: &str,
) -> Result<Option<EventRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {EVENT_COLUMNS} FROM sharing_events e \
         LEFT JOIN users u ON u.id = e.created_by \
         WHERE e.id = $1::uuid AND e.center_id = $2::uuid \
           AND e.deleted_at IS NULL"
    )))
    .bind(event_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(event_from_row).transpose()
}

/// Validated event fields ready to persist.
pub struct EventFields {
    pub member_label: String,
    pub member_code: Option<String>,
    pub user_id: Option<String>,
    pub kind: String,
    pub severity: String,
    pub device_type: Option<String>,
    pub observed_count: i32,
    pub threshold_count: i32,
    pub risk_score: i32,
    pub note: Option<String>,
}

pub async fn insert_event_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &EventFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO sharing_events \
             (center_id, member_label, member_code, user_id, kind, \
              severity, device_type, observed_count, \
              threshold_count, risk_score, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4::uuid, $5, $6, $7, $8, $9, \
                 $10, $11, $12::uuid, $12::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.member_label)
    .bind(&fields.member_code)
    .bind(&fields.user_id)
    .bind(&fields.kind)
    .bind(&fields.severity)
    .bind(&fields.device_type)
    .bind(fields.observed_count)
    .bind(fields.threshold_count)
    .bind(fields.risk_score)
    .bind(&fields.note)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Locks one event row and returns its status.
pub async fn lock_event_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    event_id: &str,
) -> Result<Option<String>, ApiError> {
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM sharing_events \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(event_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(status)
}

pub async fn set_event_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    event_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE sharing_events SET status = $3, \
             reviewed_at = CASE WHEN $3 IN ('confirmed', 'dismissed') \
                 THEN now() ELSE reviewed_at END, \
             reviewed_by = CASE WHEN $3 IN ('confirmed', 'dismissed') \
                 THEN $4::uuid ELSE reviewed_by END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(event_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn list_actions(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ActionRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM enforcement_actions \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2)",
    )
    .bind(center_id)
    .bind(status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ACTION_COLUMNS} FROM enforcement_actions a \
         LEFT JOIN users u ON u.id = a.created_by \
         WHERE a.center_id = $1::uuid AND a.deleted_at IS NULL \
           AND ($2::text IS NULL OR a.status = $2) \
         ORDER BY a.created_at DESC, a.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut actions = Vec::with_capacity(rows.len());
    for row in &rows {
        actions.push(action_from_row(row)?);
    }
    Ok((actions, total))
}

pub async fn get_action(
    pool: &PgPool,
    center_id: &str,
    action_id: &str,
) -> Result<Option<ActionRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ACTION_COLUMNS} FROM enforcement_actions a \
         LEFT JOIN users u ON u.id = a.created_by \
         WHERE a.id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL"
    )))
    .bind(action_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(action_from_row).transpose()
}

/// Validated action fields ready to persist.
pub struct ActionFields {
    pub event_id: Option<String>,
    pub member_label: String,
    pub member_code: Option<String>,
    pub user_id: Option<String>,
    pub action: String,
    pub reason: Option<String>,
}

pub async fn insert_action_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &ActionFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO enforcement_actions \
             (center_id, event_id, member_label, member_code, \
              user_id, action, reason, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5::uuid, $6, $7, \
                 $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.event_id)
    .bind(&fields.member_label)
    .bind(&fields.member_code)
    .bind(&fields.user_id)
    .bind(&fields.action)
    .bind(&fields.reason)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Locks one action row and returns its status.
pub async fn lock_action_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    action_id: &str,
) -> Result<Option<String>, ApiError> {
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM enforcement_actions \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(action_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(status)
}

pub async fn set_action_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    action_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE enforcement_actions SET status = $3, \
             applied_at = CASE WHEN $3 = 'applied' \
                 THEN now() ELSE applied_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(action_id)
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
           (SELECT count(*) FROM sharing_events \
            WHERE center_id = $1::uuid AND deleted_at IS NULL) \
               AS events_total, \
           (SELECT count(*) FROM sharing_events \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'open') AS events_open, \
           (SELECT count(*) FROM sharing_events \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'reviewing') AS events_reviewing, \
           (SELECT count(*) FROM sharing_events \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'confirmed') AS events_confirmed, \
           (SELECT count(*) FROM sharing_events \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'dismissed') AS events_dismissed, \
           (SELECT count(*) FROM sharing_events \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND severity = 'high' \
              AND status IN ('open', 'reviewing')) \
               AS events_high_severity_open, \
           (SELECT count(*) FROM enforcement_actions \
            WHERE center_id = $1::uuid AND deleted_at IS NULL) \
               AS actions_total, \
           (SELECT count(*) FROM enforcement_actions \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'recorded') AS actions_recorded, \
           (SELECT count(*) FROM enforcement_actions \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'applied') AS actions_applied, \
           (SELECT max(created_at)::text FROM sharing_events \
            WHERE center_id = $1::uuid AND deleted_at IS NULL) \
               AS latest_event_at",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        events_total: row.try_get("events_total")?,
        events_open: row.try_get("events_open")?,
        events_reviewing: row.try_get("events_reviewing")?,
        events_confirmed: row.try_get("events_confirmed")?,
        events_dismissed: row.try_get("events_dismissed")?,
        events_high_severity_open: row.try_get("events_high_severity_open")?,
        actions_total: row.try_get("actions_total")?,
        actions_recorded: row.try_get("actions_recorded")?,
        actions_applied: row.try_get("actions_applied")?,
        latest_event_at: row.try_get("latest_event_at")?,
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
