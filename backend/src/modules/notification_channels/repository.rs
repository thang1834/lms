//! SQL repository for the notification
//! channel configuration, routing and
//! internal test registry (feature 35): every
//! query is scoped by the caller's
//! `center_id`, and writes run inside the
//! service transaction together with their
//! audit rows. Only a configuration reference
//! name is stored, never a secret value, and
//! test runs read the existing outbox without
//! changing it.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

/// One configured channel of a center, with
/// route and test rollups.
#[derive(Debug, Clone)]
pub struct ChannelRow {
    pub id: String,
    pub code: String,
    pub display_name: String,
    pub channel_kind: String,
    pub status: String,
    pub sender_label: Option<String>,
    pub config_reference: Option<String>,
    pub quiet_hours_start: Option<String>,
    pub quiet_hours_end: Option<String>,
    pub daily_message_limit: Option<i32>,
    pub per_minute_limit: Option<i32>,
    pub description: Option<String>,
    pub routes_total: i64,
    pub routes_enabled: i64,
    pub test_runs_total: i64,
    pub last_tested_at: Option<String>,
    pub last_test_outcome: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One routing rule with its channel summary.
#[derive(Debug, Clone)]
pub struct RouteRow {
    pub id: String,
    pub channel_config_id: String,
    pub channel_code: Option<String>,
    pub channel_display_name: Option<String>,
    pub channel_kind: String,
    pub channel_status: Option<String>,
    pub category: String,
    pub priority: i32,
    pub is_enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// One internal dry-run test record. It holds
/// the routing decision only: no recipient,
/// no message content, no provider response.
#[derive(Debug, Clone)]
pub struct TestRunRow {
    pub id: String,
    pub channel_config_id: String,
    pub channel_code: Option<String>,
    pub channel_display_name: Option<String>,
    pub channel_kind: String,
    pub outbox_id: Option<String>,
    pub category: String,
    pub outcome: String,
    pub reason_codes: Vec<String>,
    pub quiet_hours_active: bool,
    pub daily_outbox_count: i32,
    pub per_minute_outbox_count: i32,
    pub evaluated_at: String,
    pub created_by_name: Option<String>,
    pub created_at: String,
}

/// Registry counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub channels_total: i64,
    pub channels_draft: i64,
    pub channels_ready: i64,
    pub channels_disabled: i64,
    pub channels_zalo_oa_ready: i64,
    pub channels_sms_ready: i64,
    pub channels_email_ready: i64,
    pub routes_total: i64,
    pub routes_enabled: i64,
    pub test_runs_total: i64,
    pub test_runs_passed: i64,
    pub test_runs_blocked: i64,
    pub outbox_queued: i64,
}

const CHANNEL_COLUMNS: &str = "c.id::text AS id, c.code, \
    c.display_name, c.channel_kind, c.status, \
    c.sender_label, c.config_reference, \
    c.quiet_hours_start, c.quiet_hours_end, \
    c.daily_message_limit, c.per_minute_limit, \
    c.description, \
    (SELECT count(*) FROM notification_channel_routes r \
     WHERE r.channel_config_id = c.id \
       AND r.deleted_at IS NULL) AS routes_total, \
    (SELECT count(*) FROM notification_channel_routes r \
     WHERE r.channel_config_id = c.id \
       AND r.deleted_at IS NULL \
       AND r.is_enabled) AS routes_enabled, \
    (SELECT count(*) FROM notification_channel_test_runs t \
     WHERE t.channel_config_id = c.id \
       AND t.deleted_at IS NULL) AS test_runs_total, \
    c.last_tested_at::text AS last_tested_at, \
    c.last_test_outcome, \
    u.full_name AS created_by_name, \
    c.created_at::text AS created_at, \
    c.updated_at::text AS updated_at";

const CHANNEL_FROM: &str = "FROM notification_channel_configs c \
    LEFT JOIN users u ON u.id = c.created_by";

const ROUTE_COLUMNS: &str = "r.id::text AS id, \
    r.channel_config_id::text AS channel_config_id, \
    c.code AS channel_code, \
    c.display_name AS channel_display_name, \
    r.channel_kind, c.status AS channel_status, \
    r.category, r.priority, r.is_enabled, \
    r.created_at::text AS created_at, \
    r.updated_at::text AS updated_at";

const ROUTE_FROM: &str = "FROM notification_channel_routes r \
    LEFT JOIN notification_channel_configs c \
        ON c.id = r.channel_config_id";

const TEST_RUN_COLUMNS: &str = "t.id::text AS id, \
    t.channel_config_id::text AS channel_config_id, \
    c.code AS channel_code, \
    c.display_name AS channel_display_name, \
    t.channel_kind, t.outbox_id::text AS outbox_id, \
    t.category, t.outcome, t.reason_codes, \
    t.quiet_hours_active, t.daily_outbox_count, \
    t.per_minute_outbox_count, \
    t.evaluated_at::text AS evaluated_at, \
    u.full_name AS created_by_name, \
    t.created_at::text AS created_at";

const TEST_RUN_FROM: &str = "FROM notification_channel_test_runs t \
    LEFT JOIN notification_channel_configs c \
        ON c.id = t.channel_config_id \
    LEFT JOIN users u ON u.id = t.created_by";

fn channel_from_row(row: &sqlx::postgres::PgRow) -> Result<ChannelRow, ApiError> {
    Ok(ChannelRow {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        display_name: row.try_get("display_name")?,
        channel_kind: row.try_get("channel_kind")?,
        status: row.try_get("status")?,
        sender_label: row.try_get("sender_label")?,
        config_reference: row.try_get("config_reference")?,
        quiet_hours_start: row.try_get("quiet_hours_start")?,
        quiet_hours_end: row.try_get("quiet_hours_end")?,
        daily_message_limit: row.try_get("daily_message_limit")?,
        per_minute_limit: row.try_get("per_minute_limit")?,
        description: row.try_get("description")?,
        routes_total: row.try_get("routes_total")?,
        routes_enabled: row.try_get("routes_enabled")?,
        test_runs_total: row.try_get("test_runs_total")?,
        last_tested_at: row.try_get("last_tested_at")?,
        last_test_outcome: row.try_get("last_test_outcome")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn route_from_row(row: &sqlx::postgres::PgRow) -> Result<RouteRow, ApiError> {
    Ok(RouteRow {
        id: row.try_get("id")?,
        channel_config_id: row.try_get("channel_config_id")?,
        channel_code: row.try_get("channel_code")?,
        channel_display_name: row.try_get("channel_display_name")?,
        channel_kind: row.try_get("channel_kind")?,
        channel_status: row.try_get("channel_status")?,
        category: row.try_get("category")?,
        priority: row.try_get("priority")?,
        is_enabled: row.try_get("is_enabled")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn test_run_from_row(row: &sqlx::postgres::PgRow) -> Result<TestRunRow, ApiError> {
    Ok(TestRunRow {
        id: row.try_get("id")?,
        channel_config_id: row.try_get("channel_config_id")?,
        channel_code: row.try_get("channel_code")?,
        channel_display_name: row.try_get("channel_display_name")?,
        channel_kind: row.try_get("channel_kind")?,
        outbox_id: row.try_get("outbox_id")?,
        category: row.try_get("category")?,
        outcome: row.try_get("outcome")?,
        reason_codes: row.try_get("reason_codes")?,
        quiet_hours_active: row.try_get("quiet_hours_active")?,
        daily_outbox_count: row.try_get("daily_outbox_count")?,
        per_minute_outbox_count: row.try_get("per_minute_outbox_count")?,
        evaluated_at: row.try_get("evaluated_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
    })
}

// ---------------------------------------------------------------------
// Channels
// ---------------------------------------------------------------------

/// Whether another live channel of this center
/// already uses the code.
pub async fn code_taken(
    pool: &PgPool,
    center_id: &str,
    code: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM notification_channel_configs \
         WHERE center_id = $1::uuid AND code = $2 \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR id <> $3::uuid)",
    )
    .bind(center_id)
    .bind(code)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_channels(
    pool: &PgPool,
    center_id: &str,
    channel_kind: Option<&str>,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ChannelRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notification_channel_configs \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR channel_kind = $2) \
           AND ($3::text IS NULL OR status = $3)",
    )
    .bind(center_id)
    .bind(channel_kind)
    .bind(status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CHANNEL_COLUMNS} {CHANNEL_FROM} \
         WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
           AND ($2::text IS NULL OR c.channel_kind = $2) \
           AND ($3::text IS NULL OR c.status = $3) \
         ORDER BY (c.status = 'ready') DESC, \
                  c.channel_kind ASC, c.code ASC, c.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(channel_kind)
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut channels = Vec::with_capacity(rows.len());
    for row in &rows {
        channels.push(channel_from_row(row)?);
    }
    Ok((channels, total))
}

pub async fn get_channel(
    pool: &PgPool,
    center_id: &str,
    channel_id: &str,
) -> Result<Option<ChannelRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CHANNEL_COLUMNS} {CHANNEL_FROM} \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL"
    )))
    .bind(channel_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(channel_from_row).transpose()
}

/// Validated channel fields ready to persist.
pub struct ChannelFields {
    pub code: String,
    pub display_name: String,
    pub channel_kind: String,
    pub sender_label: Option<String>,
    pub config_reference: Option<String>,
    pub quiet_hours_start: Option<String>,
    pub quiet_hours_end: Option<String>,
    pub daily_message_limit: Option<i32>,
    pub per_minute_limit: Option<i32>,
    pub description: Option<String>,
}

pub async fn insert_channel_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &ChannelFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO notification_channel_configs \
             (center_id, code, display_name, channel_kind, \
              sender_label, config_reference, \
              quiet_hours_start, quiet_hours_end, \
              daily_message_limit, per_minute_limit, \
              description, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, \
                 $9, $10, $11, $12::uuid, $12::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.code)
    .bind(&fields.display_name)
    .bind(&fields.channel_kind)
    .bind(&fields.sender_label)
    .bind(&fields.config_reference)
    .bind(&fields.quiet_hours_start)
    .bind(&fields.quiet_hours_end)
    .bind(fields.daily_message_limit)
    .bind(fields.per_minute_limit)
    .bind(&fields.description)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_channel_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    channel_id: &str,
    fields: &ChannelFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE notification_channel_configs SET \
             code = $3, display_name = $4, \
             sender_label = $5, config_reference = $6, \
             quiet_hours_start = $7, quiet_hours_end = $8, \
             daily_message_limit = $9, \
             per_minute_limit = $10, description = $11, \
             updated_at = now(), updated_by = $12::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(channel_id)
    .bind(center_id)
    .bind(&fields.code)
    .bind(&fields.display_name)
    .bind(&fields.sender_label)
    .bind(&fields.config_reference)
    .bind(&fields.quiet_hours_start)
    .bind(&fields.quiet_hours_end)
    .bind(fields.daily_message_limit)
    .bind(fields.per_minute_limit)
    .bind(&fields.description)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one channel row and returns the fields
/// the lifecycle and test transitions decide
/// on, so concurrent transitions serialize per
/// channel.
pub struct LockedChannel {
    pub channel_kind: String,
    pub status: String,
    pub has_sender_label: bool,
    pub has_config_reference: bool,
    pub quiet_hours_start: Option<String>,
    pub quiet_hours_end: Option<String>,
    pub daily_message_limit: Option<i32>,
    pub per_minute_limit: Option<i32>,
}

pub async fn lock_channel_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    channel_id: &str,
) -> Result<Option<LockedChannel>, ApiError> {
    let row = sqlx::query(
        "SELECT channel_kind, status, \
                sender_label IS NOT NULL AS has_sender_label, \
                config_reference IS NOT NULL \
                    AS has_config_reference, \
                quiet_hours_start, quiet_hours_end, \
                daily_message_limit, per_minute_limit \
         FROM notification_channel_configs \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(channel_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedChannel {
            channel_kind: row.try_get("channel_kind")?,
            status: row.try_get("status")?,
            has_sender_label: row.try_get("has_sender_label")?,
            has_config_reference: row.try_get("has_config_reference")?,
            quiet_hours_start: row.try_get("quiet_hours_start")?,
            quiet_hours_end: row.try_get("quiet_hours_end")?,
            daily_message_limit: row.try_get("daily_message_limit")?,
            per_minute_limit: row.try_get("per_minute_limit")?,
        })
    })
    .transpose()
}

pub async fn set_channel_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    channel_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE notification_channel_configs SET \
             status = $3, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(channel_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Soft-deletes one channel and, in the same
/// transaction, its routing rules; test runs
/// stay as history. Returns how many routes
/// were closed with it.
pub async fn delete_channel_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    channel_id: &str,
) -> Result<u64, ApiError> {
    let routes = sqlx::query(
        "UPDATE notification_channel_routes SET \
             deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid \
           AND channel_config_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(channel_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE notification_channel_configs SET \
             deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(channel_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(routes.rows_affected())
}

pub async fn stamp_last_test_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    channel_id: &str,
    outcome: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE notification_channel_configs SET \
             last_tested_at = now(), last_test_outcome = $3, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(channel_id)
    .bind(center_id)
    .bind(outcome)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------

/// The kind of one live channel of this
/// center, when it exists.
pub async fn channel_kind_of(
    pool: &PgPool,
    center_id: &str,
    channel_id: &str,
) -> Result<Option<String>, ApiError> {
    let kind: Option<String> = sqlx::query_scalar(
        "SELECT channel_kind FROM notification_channel_configs \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(channel_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    Ok(kind)
}

/// Whether another live route already maps
/// this category to this channel.
pub async fn route_channel_taken(
    pool: &PgPool,
    center_id: &str,
    category: &str,
    channel_id: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM notification_channel_routes \
         WHERE center_id = $1::uuid AND category = $2 \
           AND channel_config_id = $3::uuid \
           AND deleted_at IS NULL \
           AND ($4::text IS NULL OR id <> $4::uuid)",
    )
    .bind(center_id)
    .bind(category)
    .bind(channel_id)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

/// Whether another live route already holds
/// this priority for the category and kind.
pub async fn route_priority_taken(
    pool: &PgPool,
    center_id: &str,
    category: &str,
    channel_kind: &str,
    priority: i32,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM notification_channel_routes \
         WHERE center_id = $1::uuid AND category = $2 \
           AND channel_kind = $3 AND priority = $4 \
           AND deleted_at IS NULL \
           AND ($5::text IS NULL OR id <> $5::uuid)",
    )
    .bind(center_id)
    .bind(category)
    .bind(channel_kind)
    .bind(priority)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_routes(
    pool: &PgPool,
    center_id: &str,
    category: Option<&str>,
    channel_kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RouteRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notification_channel_routes r \
         JOIN notification_channel_configs c \
           ON c.id = r.channel_config_id \
         WHERE r.center_id = $1::uuid \
           AND r.deleted_at IS NULL \
           AND c.deleted_at IS NULL \
           AND ($2::text IS NULL OR r.category = $2) \
           AND ($3::text IS NULL OR r.channel_kind = $3)",
    )
    .bind(center_id)
    .bind(category)
    .bind(channel_kind)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ROUTE_COLUMNS} {ROUTE_FROM} \
         WHERE r.center_id = $1::uuid \
           AND r.deleted_at IS NULL \
           AND c.deleted_at IS NULL \
           AND ($2::text IS NULL OR r.category = $2) \
           AND ($3::text IS NULL OR r.channel_kind = $3) \
         ORDER BY r.category ASC, r.channel_kind ASC, \
                  r.priority ASC, r.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(category)
    .bind(channel_kind)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut routes = Vec::with_capacity(rows.len());
    for row in &rows {
        routes.push(route_from_row(row)?);
    }
    Ok((routes, total))
}

pub async fn get_route(
    pool: &PgPool,
    center_id: &str,
    route_id: &str,
) -> Result<Option<RouteRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ROUTE_COLUMNS} {ROUTE_FROM} \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL"
    )))
    .bind(route_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(route_from_row).transpose()
}

/// Validated route fields ready to persist.
pub struct RouteFields {
    pub channel_config_id: String,
    pub channel_kind: String,
    pub category: String,
    pub priority: i32,
    pub is_enabled: bool,
}

pub async fn insert_route_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &RouteFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO notification_channel_routes \
             (center_id, channel_config_id, channel_kind, \
              category, priority, is_enabled, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.channel_config_id)
    .bind(&fields.channel_kind)
    .bind(&fields.category)
    .bind(fields.priority)
    .bind(fields.is_enabled)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_route_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    route_id: &str,
    fields: &RouteFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE notification_channel_routes SET \
             channel_config_id = $3::uuid, \
             channel_kind = $4, category = $5, \
             priority = $6, is_enabled = $7, \
             updated_at = now(), updated_by = $8::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(route_id)
    .bind(center_id)
    .bind(&fields.channel_config_id)
    .bind(&fields.channel_kind)
    .bind(&fields.category)
    .bind(fields.priority)
    .bind(fields.is_enabled)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_route_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    route_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE notification_channel_routes SET \
             deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(route_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Whether an enabled live route maps this
/// category to this channel, checked inside
/// the test transaction.
pub async fn enabled_route_exists_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    category: &str,
    channel_id: &str,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM notification_channel_routes \
         WHERE center_id = $1::uuid AND category = $2 \
           AND channel_config_id = $3::uuid \
           AND is_enabled AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(category)
    .bind(channel_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(found.is_some())
}

// ---------------------------------------------------------------------
// Test runs over the existing outbox
// ---------------------------------------------------------------------

/// The outbox facts a test evaluation reads:
/// its channel, queue status and the parent
/// notification category. Recipient and
/// message content are never read here.
pub struct OutboxFacts {
    pub channel: String,
    pub status: String,
    pub category: String,
}

pub async fn outbox_facts_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    outbox_id: &str,
) -> Result<Option<OutboxFacts>, ApiError> {
    let row = sqlx::query(
        "SELECT o.channel, o.status, n.category \
         FROM notification_outbox o \
         JOIN notifications n ON n.id = o.notification_id \
         WHERE o.id = $1::uuid AND o.center_id = $2::uuid \
           AND o.deleted_at IS NULL \
           AND n.deleted_at IS NULL",
    )
    .bind(outbox_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(OutboxFacts {
            channel: row.try_get("channel")?,
            status: row.try_get("status")?,
            category: row.try_get("category")?,
        })
    })
    .transpose()
}

/// Current local time (`HH:MM`,
/// `Asia/Ho_Chi_Minh`) plus today's and the
/// last minute's outbox volume for one
/// external channel of this center. Failed
/// rows do not consume the limit; queued,
/// sending and sent rows do.
pub struct OutboxVolume {
    pub local_time: String,
    pub daily_count: i64,
    pub per_minute_count: i64,
}

pub async fn outbox_volume_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    outbox_channel: &str,
) -> Result<OutboxVolume, ApiError> {
    let row = sqlx::query(
        "SELECT \
           to_char(now() AT TIME ZONE 'Asia/Ho_Chi_Minh', \
                   'HH24:MI') AS local_time, \
           (SELECT count(*) FROM notification_outbox o \
            WHERE o.center_id = $1::uuid \
              AND o.channel = $2 \
              AND o.deleted_at IS NULL \
              AND o.status IN ('QUEUED', 'SENDING', 'SENT') \
              AND (o.created_at \
                       AT TIME ZONE 'Asia/Ho_Chi_Minh')::date \
                  = (now() \
                       AT TIME ZONE 'Asia/Ho_Chi_Minh')::date) \
               AS daily_count, \
           (SELECT count(*) FROM notification_outbox o \
            WHERE o.center_id = $1::uuid \
              AND o.channel = $2 \
              AND o.deleted_at IS NULL \
              AND o.status IN ('QUEUED', 'SENDING', 'SENT') \
              AND o.created_at >= now() - interval '1 minute') \
               AS per_minute_count",
    )
    .bind(center_id)
    .bind(outbox_channel)
    .fetch_one(&mut **tx)
    .await?;
    Ok(OutboxVolume {
        local_time: row.try_get("local_time")?,
        daily_count: row.try_get("daily_count")?,
        per_minute_count: row.try_get("per_minute_count")?,
    })
}

/// Validated test-run fields ready to persist.
pub struct TestRunFields {
    pub channel_config_id: String,
    pub channel_kind: String,
    pub outbox_id: Option<String>,
    pub category: String,
    pub outcome: String,
    pub reason_codes: Vec<String>,
    pub quiet_hours_active: bool,
    pub daily_outbox_count: i32,
    pub per_minute_outbox_count: i32,
}

pub async fn insert_test_run_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &TestRunFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO notification_channel_test_runs \
             (center_id, channel_config_id, channel_kind, \
              outbox_id, category, outcome, reason_codes, \
              quiet_hours_active, daily_outbox_count, \
              per_minute_outbox_count, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4::uuid, $5, $6, \
                 $7, $8, $9, $10, $11::uuid, $11::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.channel_config_id)
    .bind(&fields.channel_kind)
    .bind(&fields.outbox_id)
    .bind(&fields.category)
    .bind(&fields.outcome)
    .bind(&fields.reason_codes)
    .bind(fields.quiet_hours_active)
    .bind(fields.daily_outbox_count)
    .bind(fields.per_minute_outbox_count)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn list_test_runs(
    pool: &PgPool,
    center_id: &str,
    channel_id: Option<&str>,
    outcome: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<TestRunRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notification_channel_test_runs \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL \
                OR channel_config_id = $2::uuid) \
           AND ($3::text IS NULL OR outcome = $3)",
    )
    .bind(center_id)
    .bind(channel_id)
    .bind(outcome)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {TEST_RUN_COLUMNS} {TEST_RUN_FROM} \
         WHERE t.center_id = $1::uuid \
           AND t.deleted_at IS NULL \
           AND ($2::text IS NULL \
                OR t.channel_config_id = $2::uuid) \
           AND ($3::text IS NULL OR t.outcome = $3) \
         ORDER BY t.evaluated_at DESC, t.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(channel_id)
    .bind(outcome)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut runs = Vec::with_capacity(rows.len());
    for row in &rows {
        runs.push(test_run_from_row(row)?);
    }
    Ok((runs, total))
}

pub async fn get_test_run(
    pool: &PgPool,
    center_id: &str,
    test_run_id: &str,
) -> Result<Option<TestRunRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {TEST_RUN_COLUMNS} {TEST_RUN_FROM} \
         WHERE t.id = $1::uuid AND t.center_id = $2::uuid \
           AND t.deleted_at IS NULL"
    )))
    .bind(test_run_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(test_run_from_row).transpose()
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM notification_channel_configs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS channels_total, \
           (SELECT count(*) FROM notification_channel_configs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'draft') AS channels_draft, \
           (SELECT count(*) FROM notification_channel_configs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'ready') AS channels_ready, \
           (SELECT count(*) FROM notification_channel_configs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'disabled') AS channels_disabled, \
           (SELECT count(*) FROM notification_channel_configs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'ready' \
              AND channel_kind = 'zalo_oa') \
               AS channels_zalo_oa_ready, \
           (SELECT count(*) FROM notification_channel_configs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'ready' \
              AND channel_kind = 'sms') \
               AS channels_sms_ready, \
           (SELECT count(*) FROM notification_channel_configs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'ready' \
              AND channel_kind = 'email') \
               AS channels_email_ready, \
           (SELECT count(*) FROM notification_channel_routes r \
            JOIN notification_channel_configs c \
              ON c.id = r.channel_config_id \
            WHERE r.center_id = $1::uuid \
              AND r.deleted_at IS NULL \
              AND c.deleted_at IS NULL) AS routes_total, \
           (SELECT count(*) FROM notification_channel_routes r \
            JOIN notification_channel_configs c \
              ON c.id = r.channel_config_id \
            WHERE r.center_id = $1::uuid \
              AND r.deleted_at IS NULL \
              AND c.deleted_at IS NULL \
              AND r.is_enabled) AS routes_enabled, \
           (SELECT count(*) \
            FROM notification_channel_test_runs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS test_runs_total, \
           (SELECT count(*) \
            FROM notification_channel_test_runs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND outcome = 'passed') AS test_runs_passed, \
           (SELECT count(*) \
            FROM notification_channel_test_runs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND outcome = 'blocked') AS test_runs_blocked, \
           (SELECT count(*) FROM notification_outbox \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'QUEUED' \
              AND channel IN ('ZALO', 'SMS', 'EMAIL')) \
               AS outbox_queued",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        channels_total: row.try_get("channels_total")?,
        channels_draft: row.try_get("channels_draft")?,
        channels_ready: row.try_get("channels_ready")?,
        channels_disabled: row.try_get("channels_disabled")?,
        channels_zalo_oa_ready: row.try_get("channels_zalo_oa_ready")?,
        channels_sms_ready: row.try_get("channels_sms_ready")?,
        channels_email_ready: row.try_get("channels_email_ready")?,
        routes_total: row.try_get("routes_total")?,
        routes_enabled: row.try_get("routes_enabled")?,
        test_runs_total: row.try_get("test_runs_total")?,
        test_runs_passed: row.try_get("test_runs_passed")?,
        test_runs_blocked: row.try_get("test_runs_blocked")?,
        outbox_queued: row.try_get("outbox_queued")?,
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
