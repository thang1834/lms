//! SQL repository for public API keys and
//! outbound webhooks (feature 49): every query is
//! scoped by the caller's `center_id` (the public
//! key lookup is scoped by the key itself and
//! resolves its center), and writes run inside the
//! service transaction together with their audit
//! rows. Key hashes and signing-secret hashes are
//! only ever read for authentication and signing,
//! never returned by the management queries.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// One issued API key as management reads see it:
/// prefix and metadata only, never the hash.
#[derive(Debug)]
pub struct ApiKeyRow {
    pub id: String,
    pub name: String,
    pub key_prefix: String,
    pub scopes: String,
    pub status: String,
    pub expires_at: Option<String>,
    pub revoked_at: Option<String>,
    pub last_used_at: Option<String>,
    pub usage_count: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One registered webhook endpoint as management
/// reads see it: never the secret hash.
#[derive(Debug)]
pub struct WebhookEndpointRow {
    pub id: String,
    pub name: String,
    pub url: String,
    pub events: String,
    pub status: String,
    pub deliveries_total: i64,
    pub deliveries_queued: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One queued webhook delivery with its signed
/// payload, for management reads.
#[derive(Debug)]
pub struct WebhookDeliveryRow {
    pub id: String,
    pub endpoint_id: String,
    pub endpoint_name: Option<String>,
    pub event_type: String,
    pub payload: serde_json::Value,
    pub signature: String,
    pub status: String,
    pub attempt_count: i32,
    pub last_status_code: Option<i32>,
    pub last_error: Option<String>,
    pub delivered_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Key, endpoint and delivery counts for the
/// summary cards, scoped to the caller's center.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub keys_total: i64,
    pub keys_active: i64,
    pub keys_revoked: i64,
    pub keys_expired: i64,
    pub key_usage_total: i64,
    pub endpoints_total: i64,
    pub endpoints_active: i64,
    pub endpoints_paused: i64,
    pub deliveries_total: i64,
    pub deliveries_queued: i64,
    pub deliveries_delivered: i64,
    pub deliveries_failed: i64,
    pub deliveries_cancelled: i64,
    pub latest_delivery_at: Option<String>,
}

/// The fields key authentication checks: the
/// stored hash, scopes, lifecycle and center.
pub struct KeyAuthRow {
    pub id: String,
    pub center_id: String,
    pub key_hash: String,
    pub scopes: String,
    pub status: String,
    pub expired: bool,
}

/// The fields delivery enqueue checks under a row
/// lock: subscription, lifecycle and the signing
/// secret hash.
pub struct LockedEndpoint {
    pub events: String,
    pub status: String,
    pub secret_hash: String,
}

/// The fields delivery transitions check under a
/// row lock.
pub struct LockedDelivery {
    pub status: String,
    pub attempt_count: i32,
}

/// The fields key transitions check under a row
/// lock.
pub struct LockedKey {
    pub status: String,
    pub expired: bool,
}

const KEY_COLUMNS: &str = "k.id::text AS id, k.name, k.key_prefix, \
     k.scopes, k.status, k.expires_at::text AS expires_at, \
     k.revoked_at::text AS revoked_at, \
     k.last_used_at::text AS last_used_at, k.usage_count, \
     creator.full_name AS created_by_name, \
     k.created_at::text AS created_at, \
     k.updated_at::text AS updated_at";

const KEY_FROM: &str = "FROM api_keys k \
     LEFT JOIN users creator ON creator.id = k.created_by";

fn key_from_row(row: &sqlx::postgres::PgRow) -> Result<ApiKeyRow, ApiError> {
    Ok(ApiKeyRow {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        key_prefix: row.try_get("key_prefix")?,
        scopes: row.try_get("scopes")?,
        status: row.try_get("status")?,
        expires_at: row.try_get("expires_at")?,
        revoked_at: row.try_get("revoked_at")?,
        last_used_at: row.try_get("last_used_at")?,
        usage_count: row.try_get("usage_count")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Key list filters, already validated. The
/// `expired` pseudo-status reads active keys past
/// their expiry; `active` excludes them.
pub struct KeyFilter<'a> {
    pub status: Option<&'a str>,
}

pub async fn list_keys(
    pool: &PgPool,
    center_id: &str,
    filter: &KeyFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ApiKeyRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM api_keys \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL \
                OR ($2 = 'active' AND status = 'active' \
                    AND (expires_at IS NULL \
                         OR expires_at > now())) \
                OR ($2 = 'expired' AND status = 'active' \
                    AND expires_at IS NOT NULL \
                    AND expires_at <= now()) \
                OR ($2 = 'revoked' AND status = 'revoked'))",
    )
    .bind(center_id)
    .bind(filter.status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {KEY_COLUMNS} {KEY_FROM} \
         WHERE k.center_id = $1::uuid AND k.deleted_at IS NULL \
           AND ($2::text IS NULL \
                OR ($2 = 'active' AND k.status = 'active' \
                    AND (k.expires_at IS NULL \
                         OR k.expires_at > now())) \
                OR ($2 = 'expired' AND k.status = 'active' \
                    AND k.expires_at IS NOT NULL \
                    AND k.expires_at <= now()) \
                OR ($2 = 'revoked' AND k.status = 'revoked')) \
         ORDER BY k.created_at DESC, k.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let keys = rows.iter().map(key_from_row).collect::<Result<_, _>>()?;
    Ok((keys, total))
}

pub async fn fetch_key(
    pool: &PgPool,
    center_id: &str,
    key_id: &str,
) -> Result<Option<ApiKeyRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {KEY_COLUMNS} {KEY_FROM} \
         WHERE k.id = $1::uuid AND k.center_id = $2::uuid \
           AND k.deleted_at IS NULL"
    )))
    .bind(key_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(key_from_row).transpose()
}

/// New key fields, already validated. Only the
/// hash of the shown-once key is stored.
pub struct KeyFields<'a> {
    pub name: &'a str,
    pub key_prefix: &'a str,
    pub key_hash: &'a str,
    pub scopes: &'a str,
    pub expires_in_days: Option<i32>,
}

/// Inserts one API key. Returns the raw database
/// error so the service can retry on the
/// astronomically unlikely prefix collision.
pub async fn insert_key(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &KeyFields<'_>,
) -> Result<String, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        "INSERT INTO api_keys \
             (center_id, name, key_prefix, key_hash, scopes, \
              expires_at, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, \
                 CASE WHEN $6::integer IS NULL THEN NULL \
                      ELSE now() + make_interval(days => $6) \
                 END, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.name)
    .bind(fields.key_prefix)
    .bind(fields.key_hash)
    .bind(fields.scopes)
    .bind(fields.expires_in_days)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await
}

pub async fn lock_key(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    key_id: &str,
) -> Result<Option<LockedKey>, ApiError> {
    let row = sqlx::query(
        "SELECT status, \
                (expires_at IS NOT NULL \
                 AND expires_at <= now()) AS expired \
         FROM api_keys \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(key_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedKey {
            status: row.try_get("status")?,
            expired: row.try_get("expired")?,
        })),
        None => Ok(None),
    }
}

pub async fn revoke_key(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    key_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE api_keys \
         SET status = 'revoked', revoked_at = now(), \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(key_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Replaces the stored hash on rotation; the old
/// secret stops authenticating immediately.
pub async fn rotate_key(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    key_id: &str,
    user_id: &str,
    key_prefix: &str,
    key_hash: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE api_keys \
         SET key_prefix = $3, key_hash = $4, \
             updated_at = now(), updated_by = $5::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(key_id)
    .bind(center_id)
    .bind(key_prefix)
    .bind(key_hash)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Resolves a presented key by its public prefix.
/// The caller compares hashes in constant time
/// and checks lifecycle and scopes.
pub async fn fetch_key_auth(
    pool: &PgPool,
    key_prefix: &str,
) -> Result<Option<KeyAuthRow>, ApiError> {
    let row = sqlx::query(
        "SELECT id::text AS id, center_id::text AS center_id, \
                key_hash, scopes, status, \
                (expires_at IS NOT NULL \
                 AND expires_at <= now()) AS expired \
         FROM api_keys \
         WHERE key_prefix = $1 AND deleted_at IS NULL",
    )
    .bind(key_prefix)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => Ok(Some(KeyAuthRow {
            id: row.try_get("id")?,
            center_id: row.try_get("center_id")?,
            key_hash: row.try_get("key_hash")?,
            scopes: row.try_get("scopes")?,
            status: row.try_get("status")?,
            expired: row.try_get("expired")?,
        })),
        None => Ok(None),
    }
}

/// Records one authenticated public call.
pub async fn touch_key_usage(pool: &PgPool, key_id: &str) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE api_keys \
         SET last_used_at = now(), \
             usage_count = usage_count + 1 \
         WHERE id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(key_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Center profile for the public read seam.
pub struct CenterProfileRow {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub status: String,
}

pub async fn fetch_center_profile(
    pool: &PgPool,
    center_id: &str,
) -> Result<Option<CenterProfileRow>, ApiError> {
    let row = sqlx::query(
        "SELECT id::text AS id, name, slug, status \
         FROM centers WHERE id = $1::uuid",
    )
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => Ok(Some(CenterProfileRow {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            slug: row.try_get("slug")?,
            status: row.try_get("status")?,
        })),
        None => Ok(None),
    }
}

const ENDPOINT_COLUMNS: &str = "e.id::text AS id, e.name, e.url, \
     e.events, e.status, \
     (SELECT count(*) FROM webhook_deliveries d \
      WHERE d.endpoint_id = e.id \
        AND d.deleted_at IS NULL) AS deliveries_total, \
     (SELECT count(*) FROM webhook_deliveries d \
      WHERE d.endpoint_id = e.id AND d.status = 'queued' \
        AND d.deleted_at IS NULL) AS deliveries_queued, \
     creator.full_name AS created_by_name, \
     e.created_at::text AS created_at, \
     e.updated_at::text AS updated_at";

const ENDPOINT_FROM: &str = "FROM webhook_endpoints e \
     LEFT JOIN users creator ON creator.id = e.created_by";

fn endpoint_from_row(row: &sqlx::postgres::PgRow) -> Result<WebhookEndpointRow, ApiError> {
    Ok(WebhookEndpointRow {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        url: row.try_get("url")?,
        events: row.try_get("events")?,
        status: row.try_get("status")?,
        deliveries_total: row.try_get("deliveries_total")?,
        deliveries_queued: row.try_get("deliveries_queued")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Endpoint list filters, already validated.
pub struct EndpointFilter<'a> {
    pub status: Option<&'a str>,
}

pub async fn list_endpoints(
    pool: &PgPool,
    center_id: &str,
    filter: &EndpointFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<WebhookEndpointRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_endpoints \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2)",
    )
    .bind(center_id)
    .bind(filter.status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ENDPOINT_COLUMNS} {ENDPOINT_FROM} \
         WHERE e.center_id = $1::uuid AND e.deleted_at IS NULL \
           AND ($2::text IS NULL OR e.status = $2) \
         ORDER BY e.created_at DESC, e.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let endpoints = rows
        .iter()
        .map(endpoint_from_row)
        .collect::<Result<_, _>>()?;
    Ok((endpoints, total))
}

pub async fn fetch_endpoint(
    pool: &PgPool,
    center_id: &str,
    endpoint_id: &str,
) -> Result<Option<WebhookEndpointRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ENDPOINT_COLUMNS} {ENDPOINT_FROM} \
         WHERE e.id = $1::uuid AND e.center_id = $2::uuid \
           AND e.deleted_at IS NULL"
    )))
    .bind(endpoint_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(endpoint_from_row).transpose()
}

/// New endpoint fields, already validated. Only
/// the hash of the shown-once signing secret is
/// stored.
pub struct EndpointFields<'a> {
    pub name: &'a str,
    pub url: &'a str,
    pub secret_hash: &'a str,
    pub events: &'a str,
}

pub async fn insert_endpoint(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &EndpointFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO webhook_endpoints \
             (center_id, name, url, secret_hash, events, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.name)
    .bind(fields.url)
    .bind(fields.secret_hash)
    .bind(fields.events)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn lock_endpoint(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    endpoint_id: &str,
) -> Result<Option<LockedEndpoint>, ApiError> {
    let row = sqlx::query(
        "SELECT events, status, secret_hash \
         FROM webhook_endpoints \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(endpoint_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedEndpoint {
            events: row.try_get("events")?,
            status: row.try_get("status")?,
            secret_hash: row.try_get("secret_hash")?,
        })),
        None => Ok(None),
    }
}

pub async fn set_endpoint_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    endpoint_id: &str,
    user_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE webhook_endpoints \
         SET status = $3, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(endpoint_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Replaces the stored secret hash on rotation;
/// deliveries signed with the old secret keep
/// their stored signature for verification
/// against the old secret.
pub async fn rotate_endpoint_secret(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    endpoint_id: &str,
    user_id: &str,
    secret_hash: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE webhook_endpoints \
         SET secret_hash = $3, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(endpoint_id)
    .bind(center_id)
    .bind(secret_hash)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

const DELIVERY_COLUMNS: &str = "d.id::text AS id, \
     d.endpoint_id::text AS endpoint_id, \
     e.name AS endpoint_name, d.event_type, d.payload::text AS payload, \
     d.signature, d.status, d.attempt_count, \
     d.last_status_code, d.last_error, \
     d.delivered_at::text AS delivered_at, \
     d.created_at::text AS created_at, \
     d.updated_at::text AS updated_at";

const DELIVERY_FROM: &str = "FROM webhook_deliveries d \
     LEFT JOIN webhook_endpoints e ON e.id = d.endpoint_id";

fn delivery_from_row(row: &sqlx::postgres::PgRow) -> Result<WebhookDeliveryRow, ApiError> {
    Ok(WebhookDeliveryRow {
        id: row.try_get("id")?,
        endpoint_id: row.try_get("endpoint_id")?,
        endpoint_name: row.try_get("endpoint_name")?,
        event_type: row.try_get("event_type")?,
        payload: serde_json::from_str(&row.try_get::<String, _>("payload")?)
            .unwrap_or(serde_json::Value::Null),
        signature: row.try_get("signature")?,
        status: row.try_get("status")?,
        attempt_count: row.try_get("attempt_count")?,
        last_status_code: row.try_get("last_status_code")?,
        last_error: row.try_get("last_error")?,
        delivered_at: row.try_get("delivered_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Delivery list filters, already validated.
pub struct DeliveryFilter<'a> {
    pub status: Option<&'a str>,
    pub endpoint_id: Option<&'a str>,
    pub event_type: Option<&'a str>,
}

pub async fn list_deliveries(
    pool: &PgPool,
    center_id: &str,
    filter: &DeliveryFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<WebhookDeliveryRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_deliveries \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::uuid IS NULL OR endpoint_id = $3::uuid) \
           AND ($4::text IS NULL OR event_type = $4)",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.endpoint_id)
    .bind(filter.event_type)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {DELIVERY_COLUMNS} {DELIVERY_FROM} \
         WHERE d.center_id = $1::uuid AND d.deleted_at IS NULL \
           AND ($2::text IS NULL OR d.status = $2) \
           AND ($3::uuid IS NULL \
                OR d.endpoint_id = $3::uuid) \
           AND ($4::text IS NULL OR d.event_type = $4) \
         ORDER BY d.created_at DESC, d.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.endpoint_id)
    .bind(filter.event_type)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let deliveries = rows
        .iter()
        .map(delivery_from_row)
        .collect::<Result<_, _>>()?;
    Ok((deliveries, total))
}

pub async fn fetch_delivery(
    pool: &PgPool,
    center_id: &str,
    delivery_id: &str,
) -> Result<Option<WebhookDeliveryRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {DELIVERY_COLUMNS} {DELIVERY_FROM} \
         WHERE d.id = $1::uuid AND d.center_id = $2::uuid \
           AND d.deleted_at IS NULL"
    )))
    .bind(delivery_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(delivery_from_row).transpose()
}

/// New delivery fields, already validated and
/// signed by the service.
pub struct DeliveryFields<'a> {
    pub endpoint_id: &'a str,
    pub event_type: &'a str,
    pub payload: &'a serde_json::Value,
    pub signature: &'a str,
}

pub async fn insert_delivery(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &DeliveryFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO webhook_deliveries \
             (center_id, endpoint_id, event_type, payload, \
              signature, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4::jsonb, $5, \
                 $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.endpoint_id)
    .bind(fields.event_type)
    .bind(fields.payload.to_string())
    .bind(fields.signature)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn lock_delivery(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    delivery_id: &str,
) -> Result<Option<LockedDelivery>, ApiError> {
    let row = sqlx::query(
        "SELECT status, attempt_count \
         FROM webhook_deliveries \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(delivery_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedDelivery {
            status: row.try_get("status")?,
            attempt_count: row.try_get("attempt_count")?,
        })),
        None => Ok(None),
    }
}

/// Records one delivery attempt outcome. A
/// delivered outcome stamps `delivered_at`; a
/// failed one keeps the delivery retryable.
pub async fn record_delivery_attempt(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    delivery_id: &str,
    user_id: &str,
    status: &str,
    status_code: Option<i32>,
    error: Option<&str>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE webhook_deliveries \
         SET status = $3, \
             attempt_count = attempt_count + 1, \
             last_status_code = $4, last_error = $5, \
             delivered_at = CASE WHEN $3 = 'delivered' \
                                 THEN now() \
                                 ELSE delivered_at END, \
             updated_at = now(), updated_by = $6::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(delivery_id)
    .bind(center_id)
    .bind(status)
    .bind(status_code)
    .bind(error)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Moves a delivery back to queued (retry) or to
/// cancelled, clearing the last attempt outcome
/// on retry.
pub async fn set_delivery_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    delivery_id: &str,
    user_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE webhook_deliveries \
         SET status = $3, \
             last_status_code = CASE WHEN $3 = 'queued' \
                                     THEN NULL \
                                     ELSE last_status_code END, \
             last_error = CASE WHEN $3 = 'queued' \
                               THEN NULL ELSE last_error END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(delivery_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let keys = sqlx::query(
        "SELECT count(*) AS keys_total, \
           count(*) FILTER (WHERE status = 'active' \
               AND (expires_at IS NULL \
                    OR expires_at > now())) AS keys_active, \
           count(*) FILTER (WHERE status = 'revoked') \
               AS keys_revoked, \
           count(*) FILTER (WHERE status = 'active' \
               AND expires_at IS NOT NULL \
               AND expires_at <= now()) AS keys_expired, \
           COALESCE(sum(usage_count), 0)::bigint \
               AS key_usage_total \
         FROM api_keys \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    let endpoints = sqlx::query(
        "SELECT count(*) AS endpoints_total, \
           count(*) FILTER (WHERE status = 'active') \
               AS endpoints_active, \
           count(*) FILTER (WHERE status = 'paused') \
               AS endpoints_paused \
         FROM webhook_endpoints \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    let deliveries = sqlx::query(
        "SELECT count(*) AS deliveries_total, \
           count(*) FILTER (WHERE status = 'queued') \
               AS deliveries_queued, \
           count(*) FILTER (WHERE status = 'delivered') \
               AS deliveries_delivered, \
           count(*) FILTER (WHERE status = 'failed') \
               AS deliveries_failed, \
           count(*) FILTER (WHERE status = 'cancelled') \
               AS deliveries_cancelled, \
           max(created_at)::text AS latest_delivery_at \
         FROM webhook_deliveries \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        keys_total: keys.try_get("keys_total")?,
        keys_active: keys.try_get("keys_active")?,
        keys_revoked: keys.try_get("keys_revoked")?,
        keys_expired: keys.try_get("keys_expired")?,
        key_usage_total: keys.try_get("key_usage_total")?,
        endpoints_total: endpoints.try_get("endpoints_total")?,
        endpoints_active: endpoints.try_get("endpoints_active")?,
        endpoints_paused: endpoints.try_get("endpoints_paused")?,
        deliveries_total: deliveries.try_get("deliveries_total")?,
        deliveries_queued: deliveries.try_get("deliveries_queued")?,
        deliveries_delivered: deliveries.try_get("deliveries_delivered")?,
        deliveries_failed: deliveries.try_get("deliveries_failed")?,
        deliveries_cancelled: deliveries.try_get("deliveries_cancelled")?,
        latest_delivery_at: deliveries.try_get("latest_delivery_at")?,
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
