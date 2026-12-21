//! Service layer for public API keys and
//! outbound webhooks (feature 49): key issue,
//! rotation and revocation with shown-once
//! secrets, webhook endpoint registration with a
//! fixed event catalog, the signed delivery queue
//! with recorded attempt outcomes, and the public
//! key-authenticated read seam. Handlers
//! authenticate and check the permission; this
//! layer re-checks the matrix role from the
//! caller's roles, so a custom role holding a
//! permission alone reaches nothing.
//!
//! Assumptions pending the owner's word: scopes
//! come from a fixed allowlist, keys may expire
//! 1-365 days after issue or never, rotation
//! replaces the secret immediately, webhook
//! endpoints must be HTTPS and subscribe to a
//! fixed event catalog, the signing key is the
//! hex SHA-256 of the shown-once secret (the
//! secret itself is never stored), a delivery is
//! queued, then delivered, failed or cancelled,
//! failed deliveries may be retried back to
//! queued, and the roles in the migration. No
//! outbound HTTP call is made and no domain event
//! is emitted automatically yet: attempt outcomes
//! are recorded by managers now and by the future
//! delivery worker through the same lifecycle.

use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::public_api::repository::{
    self, ApiKeyRow, CenterProfileRow, DeliveryFields, DeliveryFilter, EndpointFields,
    EndpointFilter, KeyFields, KeyFilter, SummaryRow, WebhookDeliveryRow, WebhookEndpointRow,
};

pub const SCOPES: [&str; 5] = [
    "center:read",
    "students:read",
    "classes:read",
    "enrollments:read",
    "billing:read",
];
pub const EVENTS: [&str; 6] = [
    "student.created",
    "enrollment.created",
    "payment.received",
    "class.session_completed",
    "certificate.issued",
    "test.ping",
];
pub const KEY_STATUSES: [&str; 3] = ["active", "revoked", "expired"];
pub const ENDPOINT_STATUSES: [&str; 2] = ["active", "paused"];
pub const DELIVERY_STATUSES: [&str; 4] = ["queued", "delivered", "failed", "cancelled"];
/// Queued payload ceiling, in serialized bytes.
pub const MAX_PAYLOAD_BYTES: usize = 16_384;

/// Roles that may read the public API registry.
const READER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Roles that may manage keys and webhooks.
const MANAGER_ROLES: [&str; 1] = ["SUPER_ADMIN"];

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

    pub fn is_manager(&self) -> bool {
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

fn key_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "API_KEY_NOT_FOUND",
        "The requested API key does not exist.",
    )
}

fn key_invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "API_KEY_INVALID_TRANSITION",
        "This API key cannot change state that way.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn endpoint_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "WEBHOOK_ENDPOINT_NOT_FOUND",
        "The requested webhook endpoint does not exist.",
    )
}

fn endpoint_invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "WEBHOOK_ENDPOINT_INVALID_TRANSITION",
        "This webhook endpoint cannot change state that way.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn endpoint_disabled() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "WEBHOOK_ENDPOINT_DISABLED",
        "This webhook endpoint is paused.",
    )
}

fn event_not_subscribed() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "WEBHOOK_EVENT_NOT_SUBSCRIBED",
        "This webhook endpoint is not subscribed to that event.",
    )
}

fn delivery_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "WEBHOOK_DELIVERY_NOT_FOUND",
        "The requested webhook delivery does not exist.",
    )
}

fn delivery_invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "WEBHOOK_DELIVERY_INVALID_TRANSITION",
        "This webhook delivery cannot change state that way.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn invalid_api_key() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "API_KEY_INVALID",
        "The API key is missing, unknown, revoked or expired.",
    )
}

fn scope_denied(scope: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::FORBIDDEN,
        "API_KEY_SCOPE_DENIED",
        "The API key does not carry the scope this read requires.",
    );
    error.details = Some(serde_json::json!({ "scope": scope }));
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

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, byte| {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// SHA-256 hex digest: how keys and signing
/// secrets are stored.
pub fn sha256_hex(value: &str) -> String {
    hex(&Sha256::digest(value.as_bytes()))
}

/// HMAC-SHA256 hex digest (RFC 2104) built on the
/// `sha2` digest already in the tree, the same
/// construction the payment webhook verifier uses.
pub fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    const BLOCK: usize = 64;
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        key_block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let inner_pad: Vec<u8> = key_block.iter().map(|byte| byte ^ 0x36).collect();
    let outer_pad: Vec<u8> = key_block.iter().map(|byte| byte ^ 0x5c).collect();
    let mut inner = Sha256::new();
    inner.update(&inner_pad);
    inner.update(message);
    let mut outer = Sha256::new();
    outer.update(&outer_pad);
    outer.update(inner.finalize());
    hex(&outer.finalize())
}

/// Delivery signature header value: the signing
/// key is the hex SHA-256 of the shown-once
/// secret, the signed message is
/// `{timestamp}.{payload}`. Receivers recompute
/// the same way from the secret they were shown.
pub fn sign_delivery(secret_hash: &str, timestamp: i64, payload: &str) -> String {
    let message = format!("{timestamp}.{payload}");
    format!(
        "t={timestamp},v1={}",
        hmac_sha256_hex(secret_hash.as_bytes(), message.as_bytes())
    )
}

/// Constant-time equality for hash comparison.
pub fn constant_time_eq(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

/// A freshly generated key: the full shown-once
/// value, its public prefix and its stored hash.
/// Format: `lms_live_{prefix}_{secret}` where the
/// prefix is 8 hex characters and the secret is
/// 64 hex characters from 32 random bytes.
pub struct GeneratedKey {
    pub full_key: String,
    pub prefix: String,
    pub hash: String,
}

pub fn generate_key() -> GeneratedKey {
    let prefix_bytes: [u8; 4] = rand::random();
    let secret_bytes: [u8; 32] = rand::random();
    let prefix = hex(&prefix_bytes);
    let full_key = format!("lms_live_{prefix}_{}", hex(&secret_bytes));
    let hash = sha256_hex(&full_key);
    GeneratedKey {
        full_key,
        prefix,
        hash,
    }
}

/// A freshly generated webhook signing secret:
/// the shown-once value and its stored hash.
/// Format: `whsec_{64 hex characters}`.
pub struct GeneratedSecret {
    pub secret: String,
    pub hash: String,
}

pub fn generate_secret() -> GeneratedSecret {
    let secret_bytes: [u8; 32] = rand::random();
    let secret = format!("whsec_{}", hex(&secret_bytes));
    let hash = sha256_hex(&secret);
    GeneratedSecret { secret, hash }
}

/// Parses a presented API key into its public
/// prefix, or `None` when the shape is wrong.
pub fn parse_key_prefix(presented: &str) -> Option<String> {
    let rest = presented.trim().strip_prefix("lms_live_")?;
    let (prefix, secret) = rest.split_once('_')?;
    if prefix.len() == 8
        && prefix.chars().all(|ch| ch.is_ascii_hexdigit())
        && secret.len() == 64
        && secret.chars().all(|ch| ch.is_ascii_hexdigit())
    {
        Some(prefix.to_string())
    } else {
        None
    }
}

/// Effective key status for display: an active
/// key past its expiry reads as `expired`.
pub fn effective_key_status(status: &str, expires_at: Option<&str>, now_unix: i64) -> String {
    if status == "active" {
        if let Some(raw) = expires_at {
            if let Some(expires_unix) = parse_timestamp_unix(raw) {
                if expires_unix <= now_unix {
                    return "expired".to_string();
                }
            }
        }
    }
    status.to_string()
}

/// Parses the `YYYY-MM-DD HH:MM:SS[.ffffff]+00`
/// text PostgreSQL returns for `timestamptz` into
/// Unix seconds, for the expiry display rule.
fn parse_timestamp_unix(raw: &str) -> Option<i64> {
    let digits: Vec<i64> = raw
        .split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .take(6)
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    if digits.len() < 6 {
        return None;
    }
    let (year, month, day) = (digits[0], digits[1], digits[2]);
    let (hour, minute, second) = (digits[3], digits[4], digits[5]);
    // Days from civil date (Howard Hinnant's
    // algorithm), then seconds within the day. The
    // stored text is UTC, so no offset applies.
    let adjusted_year = if month <= 2 { year - 1 } else { year };
    let era = if adjusted_year >= 0 {
        adjusted_year
    } else {
        adjusted_year - 399
    } / 400;
    let year_of_era = adjusted_year - era * 400;
    let shifted_month = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}

fn clean_name(raw: &str, message: &'static str) -> Result<String, ApiError> {
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() || trimmed.chars().count() > 80 {
        Err(ApiError::validation(message))
    } else {
        Ok(trimmed)
    }
}

/// Validates a scope list against the allowlist,
/// deduplicates it in allowlist order and joins
/// it for storage. At least one scope is
/// required.
pub fn clean_scopes(raw: &[String]) -> Result<String, ApiError> {
    let mut picked: Vec<&str> = Vec::new();
    for scope in SCOPES {
        if raw.iter().any(|value| value.trim() == scope) {
            picked.push(scope);
        }
    }
    if raw
        .iter()
        .any(|value| !SCOPES.contains(&value.trim()) || value.trim().is_empty())
    {
        return Err(ApiError::validation(
            "scopes must come from center:read, students:read, classes:read, enrollments:read, billing:read.",
        ));
    }
    if picked.is_empty() {
        return Err(ApiError::validation("scopes must name at least one scope."));
    }
    Ok(picked.join(","))
}

/// Validates an event subscription list against
/// the catalog, deduplicates it in catalog order
/// and joins it for storage. At least one event
/// is required.
pub fn clean_events(raw: &[String]) -> Result<String, ApiError> {
    let mut picked: Vec<&str> = Vec::new();
    for event in EVENTS {
        if raw.iter().any(|value| value.trim() == event) {
            picked.push(event);
        }
    }
    if raw
        .iter()
        .any(|value| !EVENTS.contains(&value.trim()) || value.trim().is_empty())
    {
        return Err(ApiError::validation(
            "events must come from student.created, enrollment.created, payment.received, class.session_completed, certificate.issued, test.ping.",
        ));
    }
    if picked.is_empty() {
        return Err(ApiError::validation("events must name at least one event."));
    }
    Ok(picked.join(","))
}

/// Webhook endpoints must be HTTPS URLs with a
/// host; credentials in the URL are refused so
/// secrets never sit in the registry.
pub fn clean_webhook_url(raw: &str) -> Result<String, ApiError> {
    let url = raw.trim().to_string();
    let host = url.strip_prefix("https://").unwrap_or("");
    let host = host.split(['/', '?', '#']).next().unwrap_or("");
    if url.chars().count() > 500
        || host.is_empty()
        || !host.contains('.')
        || host.contains('@')
        || url.chars().any(char::is_whitespace)
    {
        return Err(ApiError::validation(
            "url must be an https URL with a host and no credentials.",
        ));
    }
    Ok(url)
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

fn split_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

// ---------------------------------------------------------------------
// API keys
// ---------------------------------------------------------------------

/// Key issue input from the handler DTO.
pub struct KeyInput {
    pub name: String,
    pub scopes: Vec<String>,
    pub expires_in_days: Option<i32>,
}

pub struct KeyListQuery<'a> {
    pub status: Option<&'a str>,
}

pub async fn list_keys(
    pool: &PgPool,
    caller: &Caller,
    query: KeyListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ApiKeyRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if KEY_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be active, revoked or expired.",
            ));
        }
    };
    repository::list_keys(
        pool,
        &caller.center_id,
        &KeyFilter { status },
        limit,
        offset,
    )
    .await
}

pub async fn get_key(pool: &PgPool, caller: &Caller, key_id: &str) -> Result<ApiKeyRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(key_id) {
        return Err(key_not_found());
    }
    repository::fetch_key(pool, &caller.center_id, key_id)
        .await?
        .ok_or_else(key_not_found)
}

/// Issues one API key. The full key is returned
/// exactly once, in this response; only its hash
/// is stored.
pub async fn create_key(
    pool: &PgPool,
    caller: &Caller,
    input: KeyInput,
) -> Result<(ApiKeyRow, String), ApiError> {
    require_manager(caller)?;
    let name = clean_name(&input.name, "name must be 1-80 characters.")?;
    let scopes = clean_scopes(&input.scopes)?;
    if let Some(days) = input.expires_in_days {
        if !(1..=365).contains(&days) {
            return Err(ApiError::validation(
                "expiresInDays must be between 1 and 365.",
            ));
        }
    }
    // Prefix collisions are astronomically
    // unlikely; regenerate a few times before
    // giving up.
    for _ in 0..5 {
        let generated = generate_key();
        let fields = KeyFields {
            name: &name,
            key_prefix: &generated.prefix,
            key_hash: &generated.hash,
            scopes: &scopes,
            expires_in_days: input.expires_in_days,
        };
        let mut tx = pool.begin().await?;
        match repository::insert_key(&mut tx, &caller.center_id, &caller.user_id, &fields).await {
            Ok(key_id) => {
                repository::audit_tx(
                    &mut tx,
                    &caller.center_id,
                    &caller.user_id,
                    "api_key.created",
                    "api_key",
                    &key_id,
                    serde_json::json!({
                        "scopes": split_csv(&scopes),
                        "expiresInDays": input.expires_in_days,
                    }),
                )
                .await?;
                tx.commit().await?;
                let key = get_key(pool, caller, &key_id).await?;
                return Ok((key, generated.full_key));
            }
            Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
                drop(tx);
            }
            Err(other) => return Err(ApiError::from(other)),
        }
    }
    Err(ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "INTERNAL_ERROR",
        "The API key could not be issued.",
    ))
}

/// Revokes one active key; revoked and expired
/// keys cannot change state again.
pub async fn revoke_key(
    pool: &PgPool,
    caller: &Caller,
    key_id: &str,
) -> Result<ApiKeyRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(key_id) {
        return Err(key_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_key(&mut tx, &caller.center_id, key_id)
        .await?
        .ok_or_else(key_not_found)?;
    if locked.status != "active" || locked.expired {
        let status = if locked.expired && locked.status == "active" {
            "expired"
        } else {
            locked.status.as_str()
        };
        return Err(key_invalid_transition(status));
    }
    repository::revoke_key(&mut tx, &caller.center_id, key_id, &caller.user_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "api_key.revoked",
        "api_key",
        key_id,
        serde_json::json!({ "status": "revoked" }),
    )
    .await?;
    tx.commit().await?;
    get_key(pool, caller, key_id).await
}

/// Rotates one active key: a new secret replaces
/// the old one immediately and is shown once.
pub async fn rotate_key(
    pool: &PgPool,
    caller: &Caller,
    key_id: &str,
) -> Result<(ApiKeyRow, String), ApiError> {
    require_manager(caller)?;
    if !valid_uuid(key_id) {
        return Err(key_not_found());
    }
    for _ in 0..5 {
        let generated = generate_key();
        let mut tx = pool.begin().await?;
        let locked = repository::lock_key(&mut tx, &caller.center_id, key_id)
            .await?
            .ok_or_else(key_not_found)?;
        if locked.status != "active" || locked.expired {
            let status = if locked.expired && locked.status == "active" {
                "expired"
            } else {
                locked.status.as_str()
            };
            return Err(key_invalid_transition(status));
        }
        match repository::rotate_key(
            &mut tx,
            &caller.center_id,
            key_id,
            &caller.user_id,
            &generated.prefix,
            &generated.hash,
        )
        .await
        {
            Ok(()) => {
                repository::audit_tx(
                    &mut tx,
                    &caller.center_id,
                    &caller.user_id,
                    "api_key.rotated",
                    "api_key",
                    key_id,
                    serde_json::json!({ "status": "active" }),
                )
                .await?;
                tx.commit().await?;
                let key = get_key(pool, caller, key_id).await?;
                return Ok((key, generated.full_key));
            }
            Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
                drop(tx);
            }
            Err(other) => return Err(ApiError::from(other)),
        }
    }
    Err(ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "INTERNAL_ERROR",
        "The API key could not be rotated.",
    ))
}

// ---------------------------------------------------------------------
// Webhook endpoints
// ---------------------------------------------------------------------

/// Endpoint registration input from the handler
/// DTO.
pub struct EndpointInput {
    pub name: String,
    pub url: String,
    pub events: Vec<String>,
}

pub struct EndpointListQuery<'a> {
    pub status: Option<&'a str>,
}

pub async fn list_endpoints(
    pool: &PgPool,
    caller: &Caller,
    query: EndpointListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<WebhookEndpointRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if ENDPOINT_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation("status must be active or paused."));
        }
    };
    repository::list_endpoints(
        pool,
        &caller.center_id,
        &EndpointFilter { status },
        limit,
        offset,
    )
    .await
}

pub async fn get_endpoint(
    pool: &PgPool,
    caller: &Caller,
    endpoint_id: &str,
) -> Result<WebhookEndpointRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(endpoint_id) {
        return Err(endpoint_not_found());
    }
    repository::fetch_endpoint(pool, &caller.center_id, endpoint_id)
        .await?
        .ok_or_else(endpoint_not_found)
}

/// Registers one webhook endpoint. The signing
/// secret is returned exactly once, in this
/// response; only its hash is stored.
pub async fn create_endpoint(
    pool: &PgPool,
    caller: &Caller,
    input: EndpointInput,
) -> Result<(WebhookEndpointRow, String), ApiError> {
    require_manager(caller)?;
    let name = clean_name(&input.name, "name must be 1-80 characters.")?;
    let url = clean_webhook_url(&input.url)?;
    let events = clean_events(&input.events)?;
    let generated = generate_secret();
    let fields = EndpointFields {
        name: &name,
        url: &url,
        secret_hash: &generated.hash,
        events: &events,
    };
    let mut tx = pool.begin().await?;
    let endpoint_id =
        repository::insert_endpoint(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "webhook_endpoint.created",
        "webhook_endpoint",
        &endpoint_id,
        serde_json::json!({
            "events": split_csv(&events),
            "status": "active",
        }),
    )
    .await?;
    tx.commit().await?;
    let endpoint = get_endpoint(pool, caller, &endpoint_id).await?;
    Ok((endpoint, generated.secret))
}

/// Pauses or resumes one endpoint. A paused
/// endpoint refuses new deliveries; queued ones
/// stay queued.
pub async fn set_endpoint_status(
    pool: &PgPool,
    caller: &Caller,
    endpoint_id: &str,
    status: &str,
) -> Result<WebhookEndpointRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(endpoint_id) {
        return Err(endpoint_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_endpoint(&mut tx, &caller.center_id, endpoint_id)
        .await?
        .ok_or_else(endpoint_not_found)?;
    if locked.status == status {
        return Err(endpoint_invalid_transition(&locked.status));
    }
    repository::set_endpoint_status(
        &mut tx,
        &caller.center_id,
        endpoint_id,
        &caller.user_id,
        status,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        if status == "paused" {
            "webhook_endpoint.paused"
        } else {
            "webhook_endpoint.resumed"
        },
        "webhook_endpoint",
        endpoint_id,
        serde_json::json!({ "status": status }),
    )
    .await?;
    tx.commit().await?;
    get_endpoint(pool, caller, endpoint_id).await
}

/// Rotates one endpoint signing secret; the new
/// secret is shown once and signs future
/// deliveries.
pub async fn rotate_endpoint_secret(
    pool: &PgPool,
    caller: &Caller,
    endpoint_id: &str,
) -> Result<(WebhookEndpointRow, String), ApiError> {
    require_manager(caller)?;
    if !valid_uuid(endpoint_id) {
        return Err(endpoint_not_found());
    }
    let generated = generate_secret();
    let mut tx = pool.begin().await?;
    repository::lock_endpoint(&mut tx, &caller.center_id, endpoint_id)
        .await?
        .ok_or_else(endpoint_not_found)?;
    repository::rotate_endpoint_secret(
        &mut tx,
        &caller.center_id,
        endpoint_id,
        &caller.user_id,
        &generated.hash,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "webhook_endpoint.secret_rotated",
        "webhook_endpoint",
        endpoint_id,
        serde_json::json!({}),
    )
    .await?;
    tx.commit().await?;
    let endpoint = get_endpoint(pool, caller, endpoint_id).await?;
    Ok((endpoint, generated.secret))
}

// ---------------------------------------------------------------------
// Webhook deliveries
// ---------------------------------------------------------------------

/// Delivery enqueue input from the handler DTO.
pub struct DeliveryInput {
    pub endpoint_id: String,
    pub event_type: String,
    pub payload: serde_json::Value,
}

pub struct DeliveryListQuery<'a> {
    pub status: Option<&'a str>,
    pub endpoint_id: Option<&'a str>,
    pub event_type: Option<&'a str>,
}

pub async fn list_deliveries(
    pool: &PgPool,
    caller: &Caller,
    query: DeliveryListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<WebhookDeliveryRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if DELIVERY_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be queued, delivered, failed or cancelled.",
            ));
        }
    };
    let endpoint_id = match query.endpoint_id {
        None => None,
        Some(raw) if valid_uuid(raw) => Some(raw),
        Some(_) => return Err(endpoint_not_found()),
    };
    let event_type = match query.event_type {
        None => None,
        Some(raw) if EVENTS.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "eventType must come from the webhook event catalog.",
            ));
        }
    };
    repository::list_deliveries(
        pool,
        &caller.center_id,
        &DeliveryFilter {
            status,
            endpoint_id,
            event_type,
        },
        limit,
        offset,
    )
    .await
}

pub async fn get_delivery(
    pool: &PgPool,
    caller: &Caller,
    delivery_id: &str,
) -> Result<WebhookDeliveryRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(delivery_id) {
        return Err(delivery_not_found());
    }
    repository::fetch_delivery(pool, &caller.center_id, delivery_id)
        .await?
        .ok_or_else(delivery_not_found)
}

/// Queues one signed delivery for an active,
/// subscribed endpoint. The payload is stored
/// exactly as signed so the future delivery
/// worker sends what was signed; nothing is sent
/// by this slice.
pub async fn enqueue_delivery(
    pool: &PgPool,
    caller: &Caller,
    input: DeliveryInput,
) -> Result<WebhookDeliveryRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(&input.endpoint_id) {
        return Err(endpoint_not_found());
    }
    let event_type = input.event_type.trim().to_string();
    if !EVENTS.contains(&event_type.as_str()) {
        return Err(ApiError::validation(
            "eventType must come from the webhook event catalog.",
        ));
    }
    if !input.payload.is_object() {
        return Err(ApiError::validation("payload must be a JSON object."));
    }
    let payload_text = input.payload.to_string();
    if payload_text.len() > MAX_PAYLOAD_BYTES {
        return Err(ApiError::validation("payload must be at most 16384 bytes."));
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_endpoint(&mut tx, &caller.center_id, &input.endpoint_id)
        .await?
        .ok_or_else(endpoint_not_found)?;
    if locked.status != "active" {
        return Err(endpoint_disabled());
    }
    if !split_csv(&locked.events)
        .iter()
        .any(|event| event == &event_type)
    {
        return Err(event_not_subscribed());
    }
    let signature = sign_delivery(&locked.secret_hash, now_unix(), &payload_text);
    let fields = DeliveryFields {
        endpoint_id: &input.endpoint_id,
        event_type: &event_type,
        payload: &input.payload,
        signature: &signature,
    };
    let delivery_id =
        repository::insert_delivery(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "webhook_delivery.enqueued",
        "webhook_delivery",
        &delivery_id,
        serde_json::json!({
            "eventType": event_type,
            "payloadBytes": payload_text.len(),
            "status": "queued",
        }),
    )
    .await?;
    tx.commit().await?;
    get_delivery(pool, caller, &delivery_id).await
}

/// Records one attempt outcome for a queued
/// delivery: delivered (final) or failed
/// (retryable). Managers record outcomes now;
/// the future delivery worker records through
/// the same lifecycle.
pub async fn record_delivery_attempt(
    pool: &PgPool,
    caller: &Caller,
    delivery_id: &str,
    outcome: &str,
    status_code: Option<i32>,
    error: Option<String>,
) -> Result<WebhookDeliveryRow, ApiError> {
    require_manager(caller)?;
    if !matches!(outcome, "delivered" | "failed") {
        return Err(ApiError::validation("outcome must be delivered or failed."));
    }
    if let Some(code) = status_code {
        if !(100..=599).contains(&code) {
            return Err(ApiError::validation(
                "statusCode must be between 100 and 599.",
            ));
        }
    }
    let error = match error {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                None
            } else if trimmed.chars().count() > 500 {
                return Err(ApiError::validation(
                    "error must be at most 500 characters.",
                ));
            } else {
                Some(trimmed)
            }
        }
    };
    if !valid_uuid(delivery_id) {
        return Err(delivery_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_delivery(&mut tx, &caller.center_id, delivery_id)
        .await?
        .ok_or_else(delivery_not_found)?;
    if locked.status != "queued" {
        return Err(delivery_invalid_transition(&locked.status));
    }
    repository::record_delivery_attempt(
        &mut tx,
        &caller.center_id,
        delivery_id,
        &caller.user_id,
        outcome,
        status_code,
        error.as_deref(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "webhook_delivery.attempt_recorded",
        "webhook_delivery",
        delivery_id,
        serde_json::json!({
            "outcome": outcome,
            "statusCode": status_code,
            "attemptCount": locked.attempt_count + 1,
        }),
    )
    .await?;
    tx.commit().await?;
    get_delivery(pool, caller, delivery_id).await
}

/// Cancels a queued delivery or retries a failed
/// one back to queued.
pub async fn transition_delivery(
    pool: &PgPool,
    caller: &Caller,
    delivery_id: &str,
    target: &str,
) -> Result<WebhookDeliveryRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(delivery_id) {
        return Err(delivery_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_delivery(&mut tx, &caller.center_id, delivery_id)
        .await?
        .ok_or_else(delivery_not_found)?;
    let allowed = matches!(
        (locked.status.as_str(), target),
        ("queued", "cancelled") | ("failed", "queued")
    );
    if !allowed {
        return Err(delivery_invalid_transition(&locked.status));
    }
    repository::set_delivery_status(
        &mut tx,
        &caller.center_id,
        delivery_id,
        &caller.user_id,
        target,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        if target == "cancelled" {
            "webhook_delivery.cancelled"
        } else {
            "webhook_delivery.retried"
        },
        "webhook_delivery",
        delivery_id,
        serde_json::json!({ "status": target }),
    )
    .await?;
    tx.commit().await?;
    get_delivery(pool, caller, delivery_id).await
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

// ---------------------------------------------------------------------
// Public key-authenticated seam
// ---------------------------------------------------------------------

/// An authenticated API key: its center and
/// scopes, resolved from the presented secret.
pub struct KeyCaller {
    pub key_id: String,
    pub center_id: String,
    pub scopes: Vec<String>,
}

/// Authenticates a presented API key. Unknown,
/// malformed, revoked and expired keys all answer
/// the same `API_KEY_INVALID`, and a successful
/// authentication records the usage.
pub async fn authenticate_key(
    pool: &PgPool,
    presented: Option<&str>,
) -> Result<KeyCaller, ApiError> {
    let presented = presented.ok_or_else(invalid_api_key)?;
    let prefix = parse_key_prefix(presented).ok_or_else(invalid_api_key)?;
    let row = repository::fetch_key_auth(pool, &prefix)
        .await?
        .ok_or_else(invalid_api_key)?;
    if row.status != "active" || row.expired {
        return Err(invalid_api_key());
    }
    if !constant_time_eq(&sha256_hex(presented.trim()), &row.key_hash) {
        return Err(invalid_api_key());
    }
    repository::touch_key_usage(pool, &row.id).await?;
    Ok(KeyCaller {
        key_id: row.id,
        center_id: row.center_id,
        scopes: split_csv(&row.scopes),
    })
}

/// Center profile read for keys carrying the
/// `center:read` scope; the key only ever reads
/// its own center.
pub async fn public_center_profile(
    pool: &PgPool,
    key_caller: &KeyCaller,
) -> Result<CenterProfileRow, ApiError> {
    if !key_caller.scopes.iter().any(|scope| scope == "center:read") {
        return Err(scope_denied("center:read"));
    }
    repository::fetch_center_profile(pool, &key_caller.center_id)
        .await?
        .ok_or_else(invalid_api_key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_keys_parse_and_hash() {
        let generated = generate_key();
        assert_eq!(
            parse_key_prefix(&generated.full_key),
            Some(generated.prefix)
        );
        assert_eq!(generated.hash, sha256_hex(&generated.full_key));
        assert_eq!(generated.hash.len(), 64);
        assert!(parse_key_prefix("lms_live_short_x").is_none());
        assert!(parse_key_prefix("not-a-key").is_none());
        assert!(
            parse_key_prefix(&format!("lms_live_{}_{}", "a".repeat(8), "b".repeat(63))).is_none()
        );
    }

    #[test]
    fn scopes_and_events_follow_the_allowlists() {
        let scopes = clean_scopes(&[
            "billing:read".to_string(),
            "center:read".to_string(),
            "center:read".to_string(),
        ])
        .expect("valid scopes");
        assert_eq!(scopes, "center:read,billing:read");
        assert!(clean_scopes(&[]).is_err());
        assert!(clean_scopes(&["admin:all".to_string()]).is_err());
        let events = clean_events(&["test.ping".to_string(), "student.created".to_string()])
            .expect("valid events");
        assert_eq!(events, "student.created,test.ping");
        assert!(clean_events(&[]).is_err());
        assert!(clean_events(&["unknown.event".to_string()]).is_err());
    }

    #[test]
    fn webhook_urls_must_be_https_with_a_host() {
        assert!(clean_webhook_url("https://hooks.example.com/lms").is_ok());
        assert!(clean_webhook_url("http://hooks.example.com/lms").is_err());
        assert!(clean_webhook_url("https://localhost/lms").is_err());
        assert!(clean_webhook_url("https://user:pass@hooks.example.com/lms").is_err());
        assert!(clean_webhook_url("https://hooks.example.com/a b").is_err());
    }

    #[test]
    fn delivery_signatures_are_stable_and_secret_bound() {
        let secret_hash = generate_secret().hash;
        let signature = sign_delivery(&secret_hash, 1_700_000_000, "{\"id\":1}");
        assert!(signature.starts_with("t=1700000000,v1="));
        assert_eq!(
            signature,
            sign_delivery(&secret_hash, 1_700_000_000, "{\"id\":1}")
        );
        assert_ne!(
            signature,
            sign_delivery(&generate_secret().hash, 1_700_000_000, "{\"id\":1}")
        );
        // RFC 4231 test case 2 for the HMAC core.
        assert_eq!(
            hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn expired_keys_read_as_expired() {
        // 2026-12-21 00:00:00 UTC.
        let now = 1_797_811_200;
        assert_eq!(
            effective_key_status("active", Some("2026-12-20 00:00:00+00"), now),
            "expired"
        );
        assert_eq!(
            effective_key_status("active", Some("2027-01-20 00:00:00+00"), now),
            "active"
        );
        assert_eq!(effective_key_status("active", None, now), "active");
        assert_eq!(
            effective_key_status("revoked", Some("2026-12-20 00:00:00+00"), now),
            "revoked"
        );
    }

    #[test]
    fn constant_time_equality_matches_plain_equality() {
        assert!(constant_time_eq("abc", "abc"));
        assert!(!constant_time_eq("abc", "abd"));
        assert!(!constant_time_eq("abc", "abcd"));
    }
}
