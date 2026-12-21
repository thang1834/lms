//! Service layer for the offline/PWA,
//! multilingual and accessibility foundation
//! (feature 80): center settings and user
//! preference validation, the idempotent offline
//! sync batch registry with cumulative outcome
//! counts, and the transactions that keep each
//! write together with its audit row. Handlers
//! authenticate and check the permission; this
//! layer re-checks the matrix role from the
//! caller's roles, so a custom role holding a
//! permission alone reaches nothing.
//!
//! Assumptions pending the owner's word: locales
//! are `vi` (default) and `en` (only when the
//! center allows English; turning English off
//! also forces the default locale back to `vi`
//! and existing English preferences read as `vi`
//! until changed), text scale is one of
//! 90/100/110/125/150 percent, shell cache
//! lifetime is 1-168 hours (default 24), the
//! offline queue ceiling is 10-1000 items
//! (default 200) and also caps one sync batch,
//! registering a batch requires PWA and offline
//! cache enabled at the center and offline
//! enabled for the user, a client batch id is
//! unique per user and center (same shape returns
//! the stored batch, different shape conflicts),
//! outcome counts are cumulative, never decrease
//! and never exceed the queued count, a finished
//! batch is final, regular users only ever see
//! their own batches while managers see the whole
//! center, and the roles in the migration. Queued
//! payloads are never stored or replayed here:
//! the client replays them through the normal
//! authenticated APIs and only reports counts.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::offline_pwa::repository::{
    self, BatchFields, BatchFilter, PreferencesFields, PreferencesRow, SettingsFields, SettingsRow,
    SummaryRow, SyncBatchRow,
};

pub const LOCALES: [&str; 2] = ["vi", "en"];
pub const TEXT_SCALES: [i32; 5] = [90, 100, 110, 125, 150];
pub const PLATFORMS: [&str; 3] = ["web", "desktop", "mobile"];
pub const BATCH_STATUSES: [&str; 5] = [
    "received",
    "in_progress",
    "completed",
    "completed_with_errors",
    "failed",
];

/// Every center role may use the client
/// experience surface for itself.
const USER_ROLES: [&str; 8] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "EXAMINER",
    "STUDENT",
    "PARENT",
];
/// Roles that may edit center settings and read
/// every sync batch of the center.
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

    fn is_user(&self) -> bool {
        self.has_role(&USER_ROLES)
    }

    pub fn is_manager(&self) -> bool {
        self.has_role(&MANAGER_ROLES)
    }

    /// Batch scope: managers read the whole center,
    /// everyone else only their own batches.
    fn batch_owner_scope(&self) -> Option<&str> {
        if self.is_manager() {
            None
        } else {
            Some(self.user_id.as_str())
        }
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

fn batch_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "OFFLINE_SYNC_BATCH_NOT_FOUND",
        "The requested offline sync batch does not exist.",
    )
}

fn batch_conflict() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "OFFLINE_SYNC_BATCH_CONFLICT",
        "This client batch id was already registered with a different shape.",
    )
}

fn locale_not_supported() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "CLIENT_LOCALE_NOT_SUPPORTED",
        "This locale is not enabled for the center.",
    )
}

fn offline_disabled() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "OFFLINE_SYNC_DISABLED",
        "Offline sync is disabled for this center or user.",
    )
}

fn batch_invalid_outcome(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "OFFLINE_SYNC_BATCH_INVALID_OUTCOME",
        "The reported outcome counts do not fit this offline sync batch.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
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

/// Client batch ids are opaque client-generated
/// tokens (UUIDs fit) of 8-64 URL-safe characters.
pub fn valid_client_batch_id(raw: &str) -> bool {
    (8..=64).contains(&raw.len())
        && raw
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
}

/// Batch status from cumulative outcome counts:
/// nothing reported yet is `received`, a partial
/// report is `in_progress`, and a full report
/// finishes as `completed`, `failed` (nothing
/// applied) or `completed_with_errors`.
pub fn batch_status(queued: i32, applied: i32, failed: i32) -> &'static str {
    if applied + failed == 0 {
        "received"
    } else if applied + failed < queued {
        "in_progress"
    } else if failed == 0 {
        "completed"
    } else if applied == 0 {
        "failed"
    } else {
        "completed_with_errors"
    }
}

/// Whether a batch status is final.
pub fn batch_is_final(status: &str) -> bool {
    matches!(status, "completed" | "completed_with_errors" | "failed")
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

fn clean_locale(raw: Option<&str>, default: &str) -> Result<String, ApiError> {
    let locale = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(default);
    if LOCALES.contains(&locale) {
        Ok(locale.to_string())
    } else {
        Err(ApiError::validation("locale must be vi or en."))
    }
}

fn require_user(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_user() {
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
// Center settings
// ---------------------------------------------------------------------

/// Center settings input from the handler DTO.
/// Omitted fields keep the documented defaults on
/// first save and the stored values afterwards is
/// deliberately not supported: the form always
/// sends the full settings shape.
pub struct SettingsInput {
    pub pwa_enabled: Option<bool>,
    pub offline_cache_enabled: Option<bool>,
    pub default_locale: Option<String>,
    pub allow_english: Option<bool>,
    pub cache_ttl_hours: Option<i32>,
    pub max_offline_queue_items: Option<i32>,
    pub accessibility_statement: Option<String>,
}

pub async fn get_settings(pool: &PgPool, caller: &Caller) -> Result<SettingsRow, ApiError> {
    require_user(caller)?;
    repository::fetch_settings(pool, &caller.center_id).await
}

pub async fn update_settings(
    pool: &PgPool,
    caller: &Caller,
    input: SettingsInput,
) -> Result<SettingsRow, ApiError> {
    require_manager(caller)?;
    let allow_english = input.allow_english.unwrap_or(true);
    let default_locale = clean_locale(input.default_locale.as_deref(), "vi")?;
    if default_locale == "en" && !allow_english {
        return Err(locale_not_supported());
    }
    let cache_ttl_hours = input.cache_ttl_hours.unwrap_or(24);
    if !(1..=168).contains(&cache_ttl_hours) {
        return Err(ApiError::validation(
            "cacheTtlHours must be between 1 and 168.",
        ));
    }
    let max_offline_queue_items = input.max_offline_queue_items.unwrap_or(200);
    if !(10..=1000).contains(&max_offline_queue_items) {
        return Err(ApiError::validation(
            "maxOfflineQueueItems must be between 10 and 1000.",
        ));
    }
    let accessibility_statement = clean_optional(
        input.accessibility_statement,
        2000,
        "accessibilityStatement must be at most 2000 characters.",
    )?;
    let fields = SettingsFields {
        pwa_enabled: input.pwa_enabled.unwrap_or(true),
        offline_cache_enabled: input.offline_cache_enabled.unwrap_or(true),
        default_locale: &default_locale,
        allow_english,
        cache_ttl_hours,
        max_offline_queue_items,
        accessibility_statement: accessibility_statement.as_deref(),
    };
    let mut tx = pool.begin().await?;
    let settings_id =
        repository::upsert_settings(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "client_settings.updated",
        "center_client_settings",
        &settings_id,
        serde_json::json!({
            "pwaEnabled": fields.pwa_enabled,
            "offlineCacheEnabled": fields.offline_cache_enabled,
            "defaultLocale": default_locale,
            "allowEnglish": allow_english,
            "cacheTtlHours": cache_ttl_hours,
            "maxOfflineQueueItems": max_offline_queue_items,
        }),
    )
    .await?;
    tx.commit().await?;
    repository::fetch_settings(pool, &caller.center_id).await
}

// ---------------------------------------------------------------------
// Own preferences
// ---------------------------------------------------------------------

/// Preference input from the handler DTO.
pub struct PreferencesInput {
    pub locale: Option<String>,
    pub text_scale_percent: Option<i32>,
    pub reduced_motion: Option<bool>,
    pub high_contrast: Option<bool>,
    pub offline_enabled: Option<bool>,
}

/// Effective preferences: the stored row when one
/// exists, otherwise defaults derived from the
/// center settings. An English preference reads
/// as Vietnamese while the center disallows
/// English, without rewriting the stored row.
fn effective_preferences(stored: Option<PreferencesRow>, settings: &SettingsRow) -> PreferencesRow {
    let mut preferences = stored.unwrap_or(PreferencesRow {
        is_configured: false,
        locale: settings.default_locale.clone(),
        text_scale_percent: 100,
        reduced_motion: false,
        high_contrast: false,
        offline_enabled: true,
        updated_at: None,
    });
    if preferences.locale == "en" && !settings.allow_english {
        preferences.locale = "vi".to_string();
    }
    preferences
}

pub async fn get_preferences(pool: &PgPool, caller: &Caller) -> Result<PreferencesRow, ApiError> {
    require_user(caller)?;
    let settings = repository::fetch_settings(pool, &caller.center_id).await?;
    let stored = repository::fetch_preferences(pool, &caller.center_id, &caller.user_id).await?;
    Ok(effective_preferences(stored, &settings))
}

pub async fn update_preferences(
    pool: &PgPool,
    caller: &Caller,
    input: PreferencesInput,
) -> Result<PreferencesRow, ApiError> {
    require_user(caller)?;
    let settings = repository::fetch_settings(pool, &caller.center_id).await?;
    let locale = clean_locale(input.locale.as_deref(), &settings.default_locale)?;
    if locale == "en" && !settings.allow_english {
        return Err(locale_not_supported());
    }
    let text_scale_percent = input.text_scale_percent.unwrap_or(100);
    if !TEXT_SCALES.contains(&text_scale_percent) {
        return Err(ApiError::validation(
            "textScalePercent must be 90, 100, 110, 125 or 150.",
        ));
    }
    let fields = PreferencesFields {
        locale: &locale,
        text_scale_percent,
        reduced_motion: input.reduced_motion.unwrap_or(false),
        high_contrast: input.high_contrast.unwrap_or(false),
        offline_enabled: input.offline_enabled.unwrap_or(true),
    };
    let mut tx = pool.begin().await?;
    let preferences_id =
        repository::upsert_preferences(&mut tx, &caller.center_id, &caller.user_id, &fields)
            .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "client_preferences.updated",
        "user_client_preferences",
        &preferences_id,
        serde_json::json!({
            "locale": locale,
            "textScalePercent": text_scale_percent,
            "reducedMotion": fields.reduced_motion,
            "highContrast": fields.high_contrast,
            "offlineEnabled": fields.offline_enabled,
        }),
    )
    .await?;
    tx.commit().await?;
    get_preferences(pool, caller).await
}

// ---------------------------------------------------------------------
// Offline sync batches
// ---------------------------------------------------------------------

/// Batch registration input from the handler DTO.
pub struct BatchInput {
    pub client_batch_id: String,
    pub platform: Option<String>,
    pub device_label: Option<String>,
    pub app_version: Option<String>,
    pub queued_count: i32,
}

pub struct BatchListQuery<'a> {
    pub status: Option<&'a str>,
}

pub async fn list_batches(
    pool: &PgPool,
    caller: &Caller,
    query: BatchListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SyncBatchRow>, i64), ApiError> {
    require_user(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if BATCH_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be received, in_progress, completed, completed_with_errors or failed.",
            ));
        }
    };
    repository::list_batches(
        pool,
        &caller.center_id,
        &BatchFilter {
            status,
            owner_user_id: caller.batch_owner_scope(),
        },
        limit,
        offset,
    )
    .await
}

pub async fn get_batch(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
) -> Result<SyncBatchRow, ApiError> {
    require_user(caller)?;
    if !valid_uuid(batch_id) {
        return Err(batch_not_found());
    }
    repository::fetch_batch(
        pool,
        &caller.center_id,
        batch_id,
        caller.batch_owner_scope(),
    )
    .await?
    .ok_or_else(batch_not_found)
}

/// Registers one offline sync batch idempotently:
/// the same client batch id with the same shape
/// returns the stored batch (created flag false),
/// a different shape conflicts. Registration is
/// refused while offline sync is disabled at the
/// center or for the user, except that re-reading
/// an already registered batch stays possible so
/// a client can always learn its outcome.
pub async fn register_batch(
    pool: &PgPool,
    caller: &Caller,
    input: BatchInput,
) -> Result<(SyncBatchRow, bool), ApiError> {
    require_user(caller)?;
    let client_batch_id = input.client_batch_id.trim().to_string();
    if !valid_client_batch_id(&client_batch_id) {
        return Err(ApiError::validation(
            "clientBatchId must be 8-64 letters, digits, underscores or hyphens.",
        ));
    }
    let platform = input
        .platform
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or("web")
        .to_string();
    if !PLATFORMS.contains(&platform.as_str()) {
        return Err(ApiError::validation(
            "platform must be web, desktop or mobile.",
        ));
    }
    let device_label = clean_optional(
        input.device_label,
        80,
        "deviceLabel must be at most 80 characters.",
    )?;
    let app_version = clean_optional(
        input.app_version,
        40,
        "appVersion must be at most 40 characters.",
    )?;
    if let Some(existing) = repository::fetch_batch_by_client_id(
        pool,
        &caller.center_id,
        &caller.user_id,
        &client_batch_id,
    )
    .await?
    {
        if existing.platform == platform && existing.queued_count == input.queued_count {
            return Ok((existing, false));
        }
        return Err(batch_conflict());
    }
    let settings = repository::fetch_settings(pool, &caller.center_id).await?;
    let preferences = get_preferences(pool, caller).await?;
    if !settings.pwa_enabled || !settings.offline_cache_enabled || !preferences.offline_enabled {
        return Err(offline_disabled());
    }
    if input.queued_count < 1 || input.queued_count > settings.max_offline_queue_items {
        return Err(ApiError::validation(
            "queuedCount must be between 1 and the center offline queue ceiling.",
        ));
    }
    let fields = BatchFields {
        client_batch_id: &client_batch_id,
        platform: &platform,
        device_label: device_label.as_deref(),
        app_version: app_version.as_deref(),
        queued_count: input.queued_count,
    };
    let mut tx = pool.begin().await?;
    let batch_id = match repository::insert_batch(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &fields,
    )
    .await
    {
        Ok(id) => id,
        Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
            // A concurrent registration won the race:
            // answer with the stored batch when the
            // shape matches, conflict otherwise.
            drop(tx);
            let existing = repository::fetch_batch_by_client_id(
                pool,
                &caller.center_id,
                &caller.user_id,
                &client_batch_id,
            )
            .await?
            .ok_or_else(batch_conflict)?;
            if existing.platform == platform && existing.queued_count == input.queued_count {
                return Ok((existing, false));
            }
            return Err(batch_conflict());
        }
        Err(other) => return Err(ApiError::from(other)),
    };
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "offline_sync_batch.registered",
        "offline_sync_batch",
        &batch_id,
        serde_json::json!({
            "platform": platform,
            "queuedCount": input.queued_count,
            "status": "received",
        }),
    )
    .await?;
    tx.commit().await?;
    let batch = get_batch(pool, caller, &batch_id).await?;
    Ok((batch, true))
}

/// Reports cumulative applied/failed counts after
/// the client replayed queued mutations through
/// the normal APIs. Counts never decrease, never
/// exceed the queued count, and a finished batch
/// only accepts an identical repeat report.
pub async fn report_batch_outcome(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
    applied_count: i32,
    failed_count: i32,
) -> Result<SyncBatchRow, ApiError> {
    require_user(caller)?;
    if applied_count < 0 || failed_count < 0 {
        return Err(ApiError::validation(
            "appliedCount and failedCount must not be negative.",
        ));
    }
    if !valid_uuid(batch_id) {
        return Err(batch_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_batch(
        &mut tx,
        &caller.center_id,
        batch_id,
        caller.batch_owner_scope(),
    )
    .await?
    .ok_or_else(batch_not_found)?;
    if batch_is_final(&locked.status) {
        if locked.applied_count == applied_count && locked.failed_count == failed_count {
            drop(tx);
            return get_batch(pool, caller, batch_id).await;
        }
        return Err(batch_invalid_outcome(&locked.status));
    }
    if applied_count < locked.applied_count
        || failed_count < locked.failed_count
        || applied_count + failed_count > locked.queued_count
    {
        return Err(batch_invalid_outcome(&locked.status));
    }
    let status = batch_status(locked.queued_count, applied_count, failed_count);
    repository::set_batch_outcome(
        &mut tx,
        &caller.center_id,
        batch_id,
        &caller.user_id,
        applied_count,
        failed_count,
        status,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "offline_sync_batch.outcome_reported",
        "offline_sync_batch",
        batch_id,
        serde_json::json!({
            "queuedCount": locked.queued_count,
            "appliedCount": applied_count,
            "failedCount": failed_count,
            "status": status,
        }),
    )
    .await?;
    tx.commit().await?;
    get_batch(pool, caller, batch_id).await
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_user(caller)?;
    repository::summary(pool, &caller.center_id, caller.batch_owner_scope()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_status_covers_the_lifecycle() {
        assert_eq!(batch_status(10, 0, 0), "received");
        assert_eq!(batch_status(10, 3, 1), "in_progress");
        assert_eq!(batch_status(10, 10, 0), "completed");
        assert_eq!(batch_status(10, 0, 10), "failed");
        assert_eq!(batch_status(10, 8, 2), "completed_with_errors");
        assert!(batch_is_final("completed"));
        assert!(batch_is_final("completed_with_errors"));
        assert!(batch_is_final("failed"));
        assert!(!batch_is_final("received"));
        assert!(!batch_is_final("in_progress"));
    }

    #[test]
    fn client_batch_ids_are_url_safe_tokens() {
        assert!(valid_client_batch_id("batch-2026_0001"));
        assert!(valid_client_batch_id(
            "550e8400-e29b-41d4-a716-446655440000"
        ));
        assert!(!valid_client_batch_id("short"));
        assert!(!valid_client_batch_id("has space in it"));
        assert!(!valid_client_batch_id("slash/inside-batch"));
        assert!(!valid_client_batch_id(&"a".repeat(65)));
    }

    #[test]
    fn english_preference_reads_as_vietnamese_when_disallowed() {
        let settings = SettingsRow {
            allow_english: false,
            ..SettingsRow::default()
        };
        let stored = PreferencesRow {
            is_configured: true,
            locale: "en".to_string(),
            text_scale_percent: 125,
            reduced_motion: true,
            high_contrast: false,
            offline_enabled: true,
            updated_at: None,
        };
        let effective = effective_preferences(Some(stored), &settings);
        assert_eq!(effective.locale, "vi");
        assert_eq!(effective.text_scale_percent, 125);
        assert!(effective.reduced_motion);
    }

    #[test]
    fn unconfigured_preferences_follow_center_defaults() {
        let settings = SettingsRow {
            default_locale: "en".to_string(),
            ..SettingsRow::default()
        };
        let effective = effective_preferences(None, &settings);
        assert!(!effective.is_configured);
        assert_eq!(effective.locale, "en");
        assert_eq!(effective.text_scale_percent, 100);
        assert!(effective.offline_enabled);
    }
}
