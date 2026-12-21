//! HTTP handlers for the offline/PWA,
//! multilingual and accessibility foundation
//! (feature 80): every center role reads the
//! center settings, keeps its own locale and
//! accessibility preferences and registers its
//! own offline sync batches; managers edit the
//! center settings and read every batch. The
//! service layer owns validation, the batch
//! lifecycle and the idempotent registration;
//! these handlers authenticate, check the
//! permission plus a matrix role and center
//! scope, and map DTOs.
//!
//! RBAC: `client_experience:use` for every
//! center role; `client_experience:manage` for
//! `SUPER_ADMIN` and `ACADEMIC_MANAGER`. Audit
//! rows carry flags, locale, percentages and
//! counts only -- never the accessibility
//! statement, device label or queued payloads
//! (payloads are never stored at all).

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::offline_pwa::repository::{
    PreferencesRow, SettingsRow, SummaryRow, SyncBatchRow,
};
use crate::modules::offline_pwa::service::{
    self, BatchInput, BatchListQuery, Caller, PreferencesInput, SettingsInput,
};

/// Roles that may use the client experience
/// surface; the service narrows center settings
/// writes and center-wide batch reads to the
/// manager roles.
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

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Center PWA/offline/locale settings. A center
/// that never saved settings reads the defaults
/// with `isConfigured` false.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent client-experience switches in the API contract"
)]
pub struct ClientSettings {
    pub is_configured: bool,
    pub pwa_enabled: bool,
    pub offline_cache_enabled: bool,
    /// `vi` or `en`.
    pub default_locale: String,
    pub allow_english: bool,
    /// Static shell cache lifetime, 1-168 hours.
    pub cache_ttl_hours: i32,
    /// Offline queue ceiling per user device,
    /// 10-1000 items; also caps one sync batch.
    pub max_offline_queue_items: i32,
    pub accessibility_statement: Option<String>,
    pub updated_by_name: Option<String>,
    pub updated_at: Option<String>,
}

impl From<SettingsRow> for ClientSettings {
    fn from(row: SettingsRow) -> Self {
        Self {
            is_configured: row.is_configured,
            pwa_enabled: row.pwa_enabled,
            offline_cache_enabled: row.offline_cache_enabled,
            default_locale: row.default_locale,
            allow_english: row.allow_english,
            cache_ttl_hours: row.cache_ttl_hours,
            max_offline_queue_items: row.max_offline_queue_items,
            accessibility_statement: row.accessibility_statement,
            updated_by_name: row.updated_by_name,
            updated_at: row.updated_at,
        }
    }
}

/// Replace the center settings; omitted fields
/// take the documented defaults.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClientSettingsRequest {
    pub pwa_enabled: Option<bool>,
    pub offline_cache_enabled: Option<bool>,
    /// `vi` (default) or `en`.
    pub default_locale: Option<String>,
    pub allow_english: Option<bool>,
    pub cache_ttl_hours: Option<i32>,
    pub max_offline_queue_items: Option<i32>,
    pub accessibility_statement: Option<String>,
}

/// The caller's own locale and accessibility
/// preferences; unconfigured users read defaults
/// derived from the center settings.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent client-experience switches in the API contract"
)]
pub struct ClientPreferences {
    pub is_configured: bool,
    /// `vi` or `en`.
    pub locale: String,
    /// 90, 100, 110, 125 or 150.
    pub text_scale_percent: i32,
    pub reduced_motion: bool,
    pub high_contrast: bool,
    pub offline_enabled: bool,
    pub updated_at: Option<String>,
}

impl From<PreferencesRow> for ClientPreferences {
    fn from(row: PreferencesRow) -> Self {
        Self {
            is_configured: row.is_configured,
            locale: row.locale,
            text_scale_percent: row.text_scale_percent,
            reduced_motion: row.reduced_motion,
            high_contrast: row.high_contrast,
            offline_enabled: row.offline_enabled,
            updated_at: row.updated_at,
        }
    }
}

/// Replace the caller's own preferences; omitted
/// fields take the documented defaults.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClientPreferencesRequest {
    pub locale: Option<String>,
    pub text_scale_percent: Option<i32>,
    pub reduced_motion: Option<bool>,
    pub high_contrast: Option<bool>,
    pub offline_enabled: Option<bool>,
}

/// One registered offline sync batch: counts and
/// outcomes only, never queued payloads.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfflineSyncBatch {
    pub id: String,
    pub client_batch_id: String,
    /// `web`, `desktop` or `mobile`.
    pub platform: String,
    pub device_label: Option<String>,
    pub app_version: Option<String>,
    pub queued_count: i32,
    pub applied_count: i32,
    pub failed_count: i32,
    /// `received`, `in_progress`, `completed`,
    /// `completed_with_errors` or `failed`.
    pub status: String,
    pub user_name: Option<String>,
    pub completed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<SyncBatchRow> for OfflineSyncBatch {
    fn from(row: SyncBatchRow) -> Self {
        Self {
            id: row.id,
            client_batch_id: row.client_batch_id,
            platform: row.platform,
            device_label: row.device_label,
            app_version: row.app_version,
            queued_count: row.queued_count,
            applied_count: row.applied_count,
            failed_count: row.failed_count,
            status: row.status,
            user_name: row.user_name,
            completed_at: row.completed_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Register one offline sync batch before or
/// while replaying the queued mutations through
/// the normal APIs.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegisterSyncBatchRequest {
    /// Client-generated id, 8-64 URL-safe
    /// characters, unique per user and center.
    pub client_batch_id: String,
    /// `web` (default), `desktop` or `mobile`.
    pub platform: Option<String>,
    pub device_label: Option<String>,
    pub app_version: Option<String>,
    /// Queued items in this batch, 1 up to the
    /// center offline queue ceiling.
    pub queued_count: i32,
}

/// Cumulative outcome counts after replaying
/// queued mutations through the normal APIs.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SyncBatchOutcomeRequest {
    pub applied_count: i32,
    pub failed_count: i32,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListSyncBatchesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
}

/// Sync batch counts for the summary cards,
/// scoped to the caller (managers: whole center).
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClientExperienceSummary {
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

impl From<SummaryRow> for ClientExperienceSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            batches_total: row.batches_total,
            batches_open: row.batches_open,
            batches_completed: row.batches_completed,
            batches_completed_with_errors: row.batches_completed_with_errors,
            batches_failed: row.batches_failed,
            queued_total: row.queued_total,
            applied_total: row.applied_total,
            failed_total: row.failed_total,
            preferences_configured: row.preferences_configured,
            latest_batch_at: row.latest_batch_at,
        }
    }
}

// ---------------------------------------------------------------------
// Authorization
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

/// Permission plus matrix role plus center scope:
/// the permission alone (custom role) reaches
/// nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<Caller, ApiError> {
    let authorized: Authorized = rbac::require_permission(state, headers, permission).await?;
    let center_id = authorized
        .center_id()
        .map(str::to_string)
        .ok_or_else(permission_denied)?;
    let roles = sqlx::query_scalar::<_, String>(
        "SELECT r.code FROM user_roles ur \
         JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1::uuid",
    )
    .bind(authorized.user_id())
    .fetch_all(&state.pool)
    .await?;
    if !roles.iter().any(|role| USER_ROLES.contains(&role.as_str())) {
        return Err(permission_denied());
    }
    Ok(Caller {
        user_id: authorized.user_id().to_string(),
        center_id,
        roles,
    })
}

// ---------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/client-experience/settings`.
#[utoipa::path(
    get,
    path = "/api/v1/client-experience/settings",
    tag = "client-experience",
    description = "Read the center PWA/offline/locale settings (feature 80); a center that never saved settings reads the defaults with isConfigured false. Requires permission client_experience:use.",
    responses((status = 200, description = "Center client settings", body = Envelope<ClientSettings>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<ClientSettings>>, ApiError> {
    let caller = authorize(&state, &headers, "client_experience:use").await?;
    let settings = service::get_settings(&state.pool, &caller).await?;
    Ok(Envelope::ok(ClientSettings::from(settings)))
}

/// `PUT /api/v1/client-experience/settings`.
#[utoipa::path(
    put,
    path = "/api/v1/client-experience/settings",
    tag = "client-experience",
    description = "Replace the center PWA/offline/locale settings: PWA and offline shell cache switches, default locale vi/en, English allowance, shell cache lifetime 1-168 hours, offline queue ceiling 10-1000 and an accessibility statement. An English default while English is disallowed answers 422 CLIENT_LOCALE_NOT_SUPPORTED. Requires permission client_experience:manage.",
    request_body = ClientSettingsRequest,
    responses((status = 200, description = "Updated center client settings", body = Envelope<ClientSettings>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ClientSettingsRequest>,
) -> Result<Json<Envelope<ClientSettings>>, ApiError> {
    let caller = authorize(&state, &headers, "client_experience:manage").await?;
    let settings = service::update_settings(
        &state.pool,
        &caller,
        SettingsInput {
            pwa_enabled: request.pwa_enabled,
            offline_cache_enabled: request.offline_cache_enabled,
            default_locale: request.default_locale,
            allow_english: request.allow_english,
            cache_ttl_hours: request.cache_ttl_hours,
            max_offline_queue_items: request.max_offline_queue_items,
            accessibility_statement: request.accessibility_statement,
        },
    )
    .await?;
    Ok(Envelope::ok(ClientSettings::from(settings)))
}

/// `GET /api/v1/client-experience/preferences/me`.
#[utoipa::path(
    get,
    path = "/api/v1/client-experience/preferences/me",
    tag = "client-experience",
    description = "Read the caller's own locale and accessibility preferences; unconfigured users read defaults derived from the center settings, and an English preference reads as Vietnamese while the center disallows English. Requires permission client_experience:use.",
    responses((status = 200, description = "Own client preferences", body = Envelope<ClientPreferences>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_preferences(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<ClientPreferences>>, ApiError> {
    let caller = authorize(&state, &headers, "client_experience:use").await?;
    let preferences = service::get_preferences(&state.pool, &caller).await?;
    Ok(Envelope::ok(ClientPreferences::from(preferences)))
}

/// `PUT /api/v1/client-experience/preferences/me`.
#[utoipa::path(
    put,
    path = "/api/v1/client-experience/preferences/me",
    tag = "client-experience",
    description = "Replace the caller's own locale and accessibility preferences: locale vi/en, text scale 90/100/110/125/150 percent, reduced motion, high contrast and the offline opt-in. English while the center disallows it answers 422 CLIENT_LOCALE_NOT_SUPPORTED. Requires permission client_experience:use.",
    request_body = ClientPreferencesRequest,
    responses((status = 200, description = "Updated own client preferences", body = Envelope<ClientPreferences>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_preferences(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ClientPreferencesRequest>,
) -> Result<Json<Envelope<ClientPreferences>>, ApiError> {
    let caller = authorize(&state, &headers, "client_experience:use").await?;
    let preferences = service::update_preferences(
        &state.pool,
        &caller,
        PreferencesInput {
            locale: request.locale,
            text_scale_percent: request.text_scale_percent,
            reduced_motion: request.reduced_motion,
            high_contrast: request.high_contrast,
            offline_enabled: request.offline_enabled,
        },
    )
    .await?;
    Ok(Envelope::ok(ClientPreferences::from(preferences)))
}

/// `GET /api/v1/client-experience/sync-batches`.
#[utoipa::path(
    get,
    path = "/api/v1/client-experience/sync-batches",
    tag = "client-experience",
    description = "List offline sync batches newest first, optionally filtered by status; regular users see only their own batches, managers the whole center. Requires permission client_experience:use.",
    params(ListSyncBatchesQuery),
    responses((status = 200, description = "Offline sync batch page", body = Envelope<Vec<OfflineSyncBatch>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_sync_batches(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListSyncBatchesQuery>,
) -> Result<Json<Envelope<Vec<OfflineSyncBatch>>>, ApiError> {
    let caller = authorize(&state, &headers, "client_experience:use").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (batches, total) = service::list_batches(
        &state.pool,
        &caller,
        BatchListQuery {
            status: query.status.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        batches.into_iter().map(OfflineSyncBatch::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/client-experience/sync-batches`.
#[utoipa::path(
    post,
    path = "/api/v1/client-experience/sync-batches",
    tag = "client-experience",
    description = "Register one offline sync batch idempotently by clientBatchId: the same id with the same platform and queued count returns the stored batch with 200, a different shape answers 409 OFFLINE_SYNC_BATCH_CONFLICT, and registration while offline sync is disabled for the center or user answers 422 OFFLINE_SYNC_DISABLED. Queued payloads are never stored; the client replays them through the normal APIs and reports counts. Requires permission client_experience:use.",
    request_body = RegisterSyncBatchRequest,
    responses((status = 201, description = "Registered offline sync batch", body = Envelope<OfflineSyncBatch>), (status = 200, description = "Already registered offline sync batch", body = Envelope<OfflineSyncBatch>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn register_sync_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RegisterSyncBatchRequest>,
) -> Result<(StatusCode, Json<Envelope<OfflineSyncBatch>>), ApiError> {
    let caller = authorize(&state, &headers, "client_experience:use").await?;
    let (batch, created) = service::register_batch(
        &state.pool,
        &caller,
        BatchInput {
            client_batch_id: request.client_batch_id,
            platform: request.platform,
            device_label: request.device_label,
            app_version: request.app_version,
            queued_count: request.queued_count,
        },
    )
    .await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Envelope::ok(OfflineSyncBatch::from(batch))))
}

/// `GET /api/v1/client-experience/sync-batches/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/client-experience/sync-batches/{id}",
    tag = "client-experience",
    description = "Get one offline sync batch; another user's batch (or another center's) answers OFFLINE_SYNC_BATCH_NOT_FOUND unless the caller is a manager of the center. Requires permission client_experience:use.",
    params(("id" = String, Path, description = "Offline sync batch id")),
    responses((status = 200, description = "Offline sync batch", body = Envelope<OfflineSyncBatch>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_sync_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
) -> Result<Json<Envelope<OfflineSyncBatch>>, ApiError> {
    let caller = authorize(&state, &headers, "client_experience:use").await?;
    let batch = service::get_batch(&state.pool, &caller, &batch_id).await?;
    Ok(Envelope::ok(OfflineSyncBatch::from(batch)))
}

/// `POST /api/v1/client-experience/sync-batches/{id}/outcome`.
#[utoipa::path(
    post,
    path = "/api/v1/client-experience/sync-batches/{id}/outcome",
    tag = "client-experience",
    description = "Report cumulative applied/failed counts after replaying queued mutations through the normal APIs; counts never decrease and never exceed the queued count, a full report finishes the batch as completed, completed_with_errors or failed, and a finished batch only accepts an identical repeat report, otherwise 422 OFFLINE_SYNC_BATCH_INVALID_OUTCOME. Requires permission client_experience:use.",
    params(("id" = String, Path, description = "Offline sync batch id")),
    request_body = SyncBatchOutcomeRequest,
    responses((status = 200, description = "Offline sync batch with reported outcome", body = Envelope<OfflineSyncBatch>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn report_sync_batch_outcome(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
    Json(request): Json<SyncBatchOutcomeRequest>,
) -> Result<Json<Envelope<OfflineSyncBatch>>, ApiError> {
    let caller = authorize(&state, &headers, "client_experience:use").await?;
    let batch = service::report_batch_outcome(
        &state.pool,
        &caller,
        &batch_id,
        request.applied_count,
        request.failed_count,
    )
    .await?;
    Ok(Envelope::ok(OfflineSyncBatch::from(batch)))
}

/// `GET /api/v1/client-experience/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/client-experience/summary",
    tag = "client-experience",
    description = "Count offline sync batches by status with queued/applied/failed totals and configured preferences, scoped to the caller (managers: whole center). Requires permission client_experience:use.",
    responses((status = 200, description = "Client experience summary", body = Envelope<ClientExperienceSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn client_experience_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<ClientExperienceSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "client_experience:use").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(ClientExperienceSummary::from(summary)))
}
