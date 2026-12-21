//! HTTP handlers for public API keys and
//! outbound webhooks (feature 49): managers issue,
//! rotate and revoke center API keys, register
//! HTTPS webhook endpoints and queue signed
//! deliveries; readers list the registry; and
//! integrations authenticate with an API key on
//! the public read seam. The service layer owns
//! validation, lifecycles and signing; these
//! handlers authenticate, check the permission
//! plus a matrix role and center scope, and map
//! DTOs.
//!
//! RBAC: `public_api:read` for `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER`; `public_api:manage` for
//! `SUPER_ADMIN` only. Full keys and signing
//! secrets appear exactly once, in the create and
//! rotate responses; audit rows carry scopes,
//! events, statuses and counts only -- never key
//! material, secrets, endpoint URLs or payloads.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::public_api::repository::{
    ApiKeyRow, CenterProfileRow, SummaryRow, WebhookDeliveryRow, WebhookEndpointRow,
};
use crate::modules::public_api::service::{
    self, Caller, DeliveryInput, DeliveryListQuery, EndpointInput, EndpointListQuery, KeyInput,
    KeyListQuery,
};

/// Roles that may read the public API registry;
/// the service narrows management writes to
/// `SUPER_ADMIN`.
const READER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One issued API key: prefix and metadata only.
/// The full key is shown once at creation and
/// rotation and never stored.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApiKey {
    pub id: String,
    pub name: String,
    /// Public lookup prefix of the key.
    pub key_prefix: String,
    /// Scopes from the fixed allowlist.
    pub scopes: Vec<String>,
    /// `active`, `revoked` or `expired`.
    pub status: String,
    pub expires_at: Option<String>,
    pub revoked_at: Option<String>,
    pub last_used_at: Option<String>,
    pub usage_count: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<ApiKeyRow> for ApiKey {
    fn from(row: ApiKeyRow) -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
            });
        Self {
            status: service::effective_key_status(&row.status, row.expires_at.as_deref(), now),
            scopes: row
                .scopes
                .split(',')
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect(),
            id: row.id,
            name: row.name,
            key_prefix: row.key_prefix,
            expires_at: row.expires_at,
            revoked_at: row.revoked_at,
            last_used_at: row.last_used_at,
            usage_count: row.usage_count,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Issue one API key for an integration of the
/// center.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateApiKeyRequest {
    pub name: String,
    /// At least one of `center:read`,
    /// `students:read`, `classes:read`,
    /// `enrollments:read`, `billing:read`.
    pub scopes: Vec<String>,
    /// Optional lifetime, 1-365 days; omitted
    /// keys never expire.
    pub expires_in_days: Option<i32>,
}

/// The issued key with its full secret, shown
/// exactly once.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct IssuedApiKey {
    pub api_key: ApiKey,
    /// Full key value; store it now, it cannot be
    /// read again.
    pub secret: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListApiKeysQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `active`, `revoked` or `expired`.
    pub status: Option<String>,
}

/// One registered webhook endpoint; the signing
/// secret is shown once at registration and
/// rotation and never stored.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebhookEndpoint {
    pub id: String,
    pub name: String,
    pub url: String,
    /// Subscribed events from the fixed catalog.
    pub events: Vec<String>,
    /// `active` or `paused`.
    pub status: String,
    pub deliveries_total: i64,
    pub deliveries_queued: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<WebhookEndpointRow> for WebhookEndpoint {
    fn from(row: WebhookEndpointRow) -> Self {
        Self {
            events: row
                .events
                .split(',')
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect(),
            id: row.id,
            name: row.name,
            url: row.url,
            status: row.status,
            deliveries_total: row.deliveries_total,
            deliveries_queued: row.deliveries_queued,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Register one HTTPS webhook endpoint.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateWebhookEndpointRequest {
    pub name: String,
    /// HTTPS URL without credentials.
    pub url: String,
    /// At least one event from the fixed catalog.
    pub events: Vec<String>,
}

/// The registered endpoint with its signing
/// secret, shown exactly once.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegisteredWebhookEndpoint {
    pub endpoint: WebhookEndpoint,
    /// Signing secret; store it now, it cannot be
    /// read again.
    pub secret: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListWebhookEndpointsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `active` or `paused`.
    pub status: Option<String>,
}

/// One queued webhook delivery with its signed
/// payload and signature header value.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebhookDelivery {
    pub id: String,
    pub endpoint_id: String,
    pub endpoint_name: Option<String>,
    pub event_type: String,
    pub payload: serde_json::Value,
    /// `t=<unix>,v1=<hmac-sha256 hex>` over
    /// `{timestamp}.{payload}`.
    pub signature: String,
    /// `queued`, `delivered`, `failed` or
    /// `cancelled`.
    pub status: String,
    pub attempt_count: i32,
    pub last_status_code: Option<i32>,
    pub last_error: Option<String>,
    pub delivered_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<WebhookDeliveryRow> for WebhookDelivery {
    fn from(row: WebhookDeliveryRow) -> Self {
        Self {
            id: row.id,
            endpoint_id: row.endpoint_id,
            endpoint_name: row.endpoint_name,
            event_type: row.event_type,
            payload: row.payload,
            signature: row.signature,
            status: row.status,
            attempt_count: row.attempt_count,
            last_status_code: row.last_status_code,
            last_error: row.last_error,
            delivered_at: row.delivered_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Queue one signed delivery for an active,
/// subscribed endpoint.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EnqueueWebhookDeliveryRequest {
    pub endpoint_id: String,
    /// Event from the fixed catalog.
    pub event_type: String,
    /// JSON object payload, at most 16384 bytes
    /// serialized.
    pub payload: serde_json::Value,
}

/// Record one delivery attempt outcome.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordDeliveryAttemptRequest {
    /// `delivered` or `failed`.
    pub outcome: String,
    pub status_code: Option<i32>,
    pub error: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListWebhookDeliveriesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `queued`, `delivered`, `failed` or
    /// `cancelled`.
    pub status: Option<String>,
    pub endpoint_id: Option<String>,
    pub event_type: Option<String>,
}

/// Key, endpoint and delivery counts for the
/// summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublicApiSummary {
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

impl From<SummaryRow> for PublicApiSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            keys_total: row.keys_total,
            keys_active: row.keys_active,
            keys_revoked: row.keys_revoked,
            keys_expired: row.keys_expired,
            key_usage_total: row.key_usage_total,
            endpoints_total: row.endpoints_total,
            endpoints_active: row.endpoints_active,
            endpoints_paused: row.endpoints_paused,
            deliveries_total: row.deliveries_total,
            deliveries_queued: row.deliveries_queued,
            deliveries_delivered: row.deliveries_delivered,
            deliveries_failed: row.deliveries_failed,
            deliveries_cancelled: row.deliveries_cancelled,
            latest_delivery_at: row.latest_delivery_at,
        }
    }
}

/// Public ping answer for an authenticated API
/// key.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublicPing {
    pub center_id: String,
    pub scopes: Vec<String>,
}

/// Public center profile for keys carrying the
/// `center:read` scope.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublicCenterProfile {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub status: String,
}

impl From<CenterProfileRow> for PublicCenterProfile {
    fn from(row: CenterProfileRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            slug: row.slug,
            status: row.status,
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
    if !roles
        .iter()
        .any(|role| READER_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        user_id: authorized.user_id().to_string(),
        center_id,
        roles,
    })
}

/// The presented API key from the `X-Api-Key`
/// header, or a `Bearer` authorization value.
fn presented_key(headers: &HeaderMap) -> Option<String> {
    if let Some(value) = headers
        .get("x-api-key")
        .and_then(|value| value.to_str().ok())
    {
        return Some(value.to_string());
    }
    let authorization = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())?;
    authorization.strip_prefix("Bearer ").map(str::to_string)
}

// ---------------------------------------------------------------------
// API key handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/public-api/api-keys`.
#[utoipa::path(
    get,
    path = "/api/v1/public-api/api-keys",
    tag = "public-api",
    description = "List the center API keys newest first, optionally filtered by status (active excludes expired keys); only prefixes and metadata are returned, never key material. Requires permission public_api:read.",
    params(ListApiKeysQuery),
    responses((status = 200, description = "API key page", body = Envelope<Vec<ApiKey>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_api_keys(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListApiKeysQuery>,
) -> Result<Json<Envelope<Vec<ApiKey>>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (keys, total) = service::list_keys(
        &state.pool,
        &caller,
        KeyListQuery {
            status: query.status.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        keys.into_iter().map(ApiKey::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/public-api/api-keys`.
#[utoipa::path(
    post,
    path = "/api/v1/public-api/api-keys",
    tag = "public-api",
    description = "Issue one API key with scopes from the fixed allowlist and an optional 1-365 day lifetime; the full key is returned exactly once and only its SHA-256 hash is stored. Requires permission public_api:manage.",
    request_body = CreateApiKeyRequest,
    responses((status = 201, description = "Issued API key with shown-once secret", body = Envelope<IssuedApiKey>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_api_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateApiKeyRequest>,
) -> Result<(StatusCode, Json<Envelope<IssuedApiKey>>), ApiError> {
    let caller = authorize(&state, &headers, "public_api:manage").await?;
    let (key, secret) = service::create_key(
        &state.pool,
        &caller,
        KeyInput {
            name: request.name,
            scopes: request.scopes,
            expires_in_days: request.expires_in_days,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(IssuedApiKey {
            api_key: ApiKey::from(key),
            secret,
        }),
    ))
}

/// `GET /api/v1/public-api/api-keys/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/public-api/api-keys/{id}",
    tag = "public-api",
    description = "Get one API key of the center; another center's key answers API_KEY_NOT_FOUND. Requires permission public_api:read.",
    params(("id" = String, Path, description = "API key id")),
    responses((status = 200, description = "API key", body = Envelope<ApiKey>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_api_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key_id): Path<String>,
) -> Result<Json<Envelope<ApiKey>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:read").await?;
    let key = service::get_key(&state.pool, &caller, &key_id).await?;
    Ok(Envelope::ok(ApiKey::from(key)))
}

/// `POST /api/v1/public-api/api-keys/{id}/revoke`.
#[utoipa::path(
    post,
    path = "/api/v1/public-api/api-keys/{id}/revoke",
    tag = "public-api",
    description = "Revoke one active API key; it stops authenticating immediately. Revoked or expired keys answer 422 API_KEY_INVALID_TRANSITION. Requires permission public_api:manage.",
    params(("id" = String, Path, description = "API key id")),
    responses((status = 200, description = "Revoked API key", body = Envelope<ApiKey>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn revoke_api_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key_id): Path<String>,
) -> Result<Json<Envelope<ApiKey>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:manage").await?;
    let key = service::revoke_key(&state.pool, &caller, &key_id).await?;
    Ok(Envelope::ok(ApiKey::from(key)))
}

/// `POST /api/v1/public-api/api-keys/{id}/rotate`.
#[utoipa::path(
    post,
    path = "/api/v1/public-api/api-keys/{id}/rotate",
    tag = "public-api",
    description = "Rotate one active API key: a new secret replaces the old one immediately and is returned exactly once. Revoked or expired keys answer 422 API_KEY_INVALID_TRANSITION. Requires permission public_api:manage.",
    params(("id" = String, Path, description = "API key id")),
    responses((status = 200, description = "Rotated API key with shown-once secret", body = Envelope<IssuedApiKey>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn rotate_api_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key_id): Path<String>,
) -> Result<Json<Envelope<IssuedApiKey>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:manage").await?;
    let (key, secret) = service::rotate_key(&state.pool, &caller, &key_id).await?;
    Ok(Envelope::ok(IssuedApiKey {
        api_key: ApiKey::from(key),
        secret,
    }))
}

// ---------------------------------------------------------------------
// Webhook endpoint handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/public-api/webhook-endpoints`.
#[utoipa::path(
    get,
    path = "/api/v1/public-api/webhook-endpoints",
    tag = "public-api",
    description = "List the center webhook endpoints newest first, optionally filtered by status, with delivery counts; signing secrets are never returned. Requires permission public_api:read.",
    params(ListWebhookEndpointsQuery),
    responses((status = 200, description = "Webhook endpoint page", body = Envelope<Vec<WebhookEndpoint>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_webhook_endpoints(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListWebhookEndpointsQuery>,
) -> Result<Json<Envelope<Vec<WebhookEndpoint>>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (endpoints, total) = service::list_endpoints(
        &state.pool,
        &caller,
        EndpointListQuery {
            status: query.status.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        endpoints.into_iter().map(WebhookEndpoint::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/public-api/webhook-endpoints`.
#[utoipa::path(
    post,
    path = "/api/v1/public-api/webhook-endpoints",
    tag = "public-api",
    description = "Register one HTTPS webhook endpoint subscribed to events from the fixed catalog; the signing secret is returned exactly once and only its SHA-256 hash is stored. Requires permission public_api:manage.",
    request_body = CreateWebhookEndpointRequest,
    responses((status = 201, description = "Registered webhook endpoint with shown-once secret", body = Envelope<RegisteredWebhookEndpoint>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_webhook_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateWebhookEndpointRequest>,
) -> Result<(StatusCode, Json<Envelope<RegisteredWebhookEndpoint>>), ApiError> {
    let caller = authorize(&state, &headers, "public_api:manage").await?;
    let (endpoint, secret) = service::create_endpoint(
        &state.pool,
        &caller,
        EndpointInput {
            name: request.name,
            url: request.url,
            events: request.events,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(RegisteredWebhookEndpoint {
            endpoint: WebhookEndpoint::from(endpoint),
            secret,
        }),
    ))
}

/// `GET /api/v1/public-api/webhook-endpoints/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/public-api/webhook-endpoints/{id}",
    tag = "public-api",
    description = "Get one webhook endpoint of the center; another center's endpoint answers WEBHOOK_ENDPOINT_NOT_FOUND. Requires permission public_api:read.",
    params(("id" = String, Path, description = "Webhook endpoint id")),
    responses((status = 200, description = "Webhook endpoint", body = Envelope<WebhookEndpoint>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_webhook_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(endpoint_id): Path<String>,
) -> Result<Json<Envelope<WebhookEndpoint>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:read").await?;
    let endpoint = service::get_endpoint(&state.pool, &caller, &endpoint_id).await?;
    Ok(Envelope::ok(WebhookEndpoint::from(endpoint)))
}

/// `POST /api/v1/public-api/webhook-endpoints/{id}/pause`.
#[utoipa::path(
    post,
    path = "/api/v1/public-api/webhook-endpoints/{id}/pause",
    tag = "public-api",
    description = "Pause one active webhook endpoint; it refuses new deliveries while queued ones stay queued. Pausing a paused endpoint answers 422 WEBHOOK_ENDPOINT_INVALID_TRANSITION. Requires permission public_api:manage.",
    params(("id" = String, Path, description = "Webhook endpoint id")),
    responses((status = 200, description = "Paused webhook endpoint", body = Envelope<WebhookEndpoint>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn pause_webhook_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(endpoint_id): Path<String>,
) -> Result<Json<Envelope<WebhookEndpoint>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:manage").await?;
    let endpoint =
        service::set_endpoint_status(&state.pool, &caller, &endpoint_id, "paused").await?;
    Ok(Envelope::ok(WebhookEndpoint::from(endpoint)))
}

/// `POST /api/v1/public-api/webhook-endpoints/{id}/resume`.
#[utoipa::path(
    post,
    path = "/api/v1/public-api/webhook-endpoints/{id}/resume",
    tag = "public-api",
    description = "Resume one paused webhook endpoint. Resuming an active endpoint answers 422 WEBHOOK_ENDPOINT_INVALID_TRANSITION. Requires permission public_api:manage.",
    params(("id" = String, Path, description = "Webhook endpoint id")),
    responses((status = 200, description = "Resumed webhook endpoint", body = Envelope<WebhookEndpoint>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn resume_webhook_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(endpoint_id): Path<String>,
) -> Result<Json<Envelope<WebhookEndpoint>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:manage").await?;
    let endpoint =
        service::set_endpoint_status(&state.pool, &caller, &endpoint_id, "active").await?;
    Ok(Envelope::ok(WebhookEndpoint::from(endpoint)))
}

/// `POST /api/v1/public-api/webhook-endpoints/{id}/rotate-secret`.
#[utoipa::path(
    post,
    path = "/api/v1/public-api/webhook-endpoints/{id}/rotate-secret",
    tag = "public-api",
    description = "Rotate one endpoint signing secret; the new secret is returned exactly once and signs future deliveries. Requires permission public_api:manage.",
    params(("id" = String, Path, description = "Webhook endpoint id")),
    responses((status = 200, description = "Webhook endpoint with shown-once secret", body = Envelope<RegisteredWebhookEndpoint>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn rotate_webhook_secret(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(endpoint_id): Path<String>,
) -> Result<Json<Envelope<RegisteredWebhookEndpoint>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:manage").await?;
    let (endpoint, secret) =
        service::rotate_endpoint_secret(&state.pool, &caller, &endpoint_id).await?;
    Ok(Envelope::ok(RegisteredWebhookEndpoint {
        endpoint: WebhookEndpoint::from(endpoint),
        secret,
    }))
}

// ---------------------------------------------------------------------
// Webhook delivery handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/public-api/webhook-deliveries`.
#[utoipa::path(
    get,
    path = "/api/v1/public-api/webhook-deliveries",
    tag = "public-api",
    description = "List webhook deliveries newest first, optionally filtered by status, endpoint and event type. Requires permission public_api:read.",
    params(ListWebhookDeliveriesQuery),
    responses((status = 200, description = "Webhook delivery page", body = Envelope<Vec<WebhookDelivery>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_webhook_deliveries(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListWebhookDeliveriesQuery>,
) -> Result<Json<Envelope<Vec<WebhookDelivery>>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (deliveries, total) = service::list_deliveries(
        &state.pool,
        &caller,
        DeliveryListQuery {
            status: query.status.as_deref(),
            endpoint_id: query.endpoint_id.as_deref(),
            event_type: query.event_type.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        deliveries.into_iter().map(WebhookDelivery::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/public-api/webhook-deliveries`.
#[utoipa::path(
    post,
    path = "/api/v1/public-api/webhook-deliveries",
    tag = "public-api",
    description = "Queue one signed webhook delivery for an active, subscribed endpoint; the payload (a JSON object up to 16384 bytes) is stored exactly as signed and nothing is sent by this registry. A paused endpoint answers 422 WEBHOOK_ENDPOINT_DISABLED and an unsubscribed event 422 WEBHOOK_EVENT_NOT_SUBSCRIBED. Requires permission public_api:manage.",
    request_body = EnqueueWebhookDeliveryRequest,
    responses((status = 201, description = "Queued webhook delivery", body = Envelope<WebhookDelivery>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn enqueue_webhook_delivery(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<EnqueueWebhookDeliveryRequest>,
) -> Result<(StatusCode, Json<Envelope<WebhookDelivery>>), ApiError> {
    let caller = authorize(&state, &headers, "public_api:manage").await?;
    let delivery = service::enqueue_delivery(
        &state.pool,
        &caller,
        DeliveryInput {
            endpoint_id: request.endpoint_id,
            event_type: request.event_type,
            payload: request.payload,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(WebhookDelivery::from(delivery)),
    ))
}

/// `GET /api/v1/public-api/webhook-deliveries/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/public-api/webhook-deliveries/{id}",
    tag = "public-api",
    description = "Get one webhook delivery of the center; another center's delivery answers WEBHOOK_DELIVERY_NOT_FOUND. Requires permission public_api:read.",
    params(("id" = String, Path, description = "Webhook delivery id")),
    responses((status = 200, description = "Webhook delivery", body = Envelope<WebhookDelivery>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_webhook_delivery(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(delivery_id): Path<String>,
) -> Result<Json<Envelope<WebhookDelivery>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:read").await?;
    let delivery = service::get_delivery(&state.pool, &caller, &delivery_id).await?;
    Ok(Envelope::ok(WebhookDelivery::from(delivery)))
}

/// `POST /api/v1/public-api/webhook-deliveries/{id}/attempt`.
#[utoipa::path(
    post,
    path = "/api/v1/public-api/webhook-deliveries/{id}/attempt",
    tag = "public-api",
    description = "Record one attempt outcome (delivered or failed, with optional HTTP status code and error) for a queued delivery; delivered is final and failed stays retryable. Other states answer 422 WEBHOOK_DELIVERY_INVALID_TRANSITION. Requires permission public_api:manage.",
    params(("id" = String, Path, description = "Webhook delivery id")),
    request_body = RecordDeliveryAttemptRequest,
    responses((status = 200, description = "Webhook delivery with recorded attempt", body = Envelope<WebhookDelivery>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn record_webhook_delivery_attempt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(delivery_id): Path<String>,
    Json(request): Json<RecordDeliveryAttemptRequest>,
) -> Result<Json<Envelope<WebhookDelivery>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:manage").await?;
    let delivery = service::record_delivery_attempt(
        &state.pool,
        &caller,
        &delivery_id,
        &request.outcome,
        request.status_code,
        request.error,
    )
    .await?;
    Ok(Envelope::ok(WebhookDelivery::from(delivery)))
}

/// `POST /api/v1/public-api/webhook-deliveries/{id}/cancel`.
#[utoipa::path(
    post,
    path = "/api/v1/public-api/webhook-deliveries/{id}/cancel",
    tag = "public-api",
    description = "Cancel one queued webhook delivery. Other states answer 422 WEBHOOK_DELIVERY_INVALID_TRANSITION. Requires permission public_api:manage.",
    params(("id" = String, Path, description = "Webhook delivery id")),
    responses((status = 200, description = "Cancelled webhook delivery", body = Envelope<WebhookDelivery>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_webhook_delivery(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(delivery_id): Path<String>,
) -> Result<Json<Envelope<WebhookDelivery>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:manage").await?;
    let delivery =
        service::transition_delivery(&state.pool, &caller, &delivery_id, "cancelled").await?;
    Ok(Envelope::ok(WebhookDelivery::from(delivery)))
}

/// `POST /api/v1/public-api/webhook-deliveries/{id}/retry`.
#[utoipa::path(
    post,
    path = "/api/v1/public-api/webhook-deliveries/{id}/retry",
    tag = "public-api",
    description = "Retry one failed webhook delivery back to queued, clearing the last attempt outcome. Other states answer 422 WEBHOOK_DELIVERY_INVALID_TRANSITION. Requires permission public_api:manage.",
    params(("id" = String, Path, description = "Webhook delivery id")),
    responses((status = 200, description = "Re-queued webhook delivery", body = Envelope<WebhookDelivery>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn retry_webhook_delivery(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(delivery_id): Path<String>,
) -> Result<Json<Envelope<WebhookDelivery>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:manage").await?;
    let delivery =
        service::transition_delivery(&state.pool, &caller, &delivery_id, "queued").await?;
    Ok(Envelope::ok(WebhookDelivery::from(delivery)))
}

/// `GET /api/v1/public-api/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/public-api/summary",
    tag = "public-api",
    description = "Count API keys, webhook endpoints and deliveries by status for the center, with total key usage. Requires permission public_api:read.",
    responses((status = 200, description = "Public API summary", body = Envelope<PublicApiSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn public_api_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<PublicApiSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "public_api:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(PublicApiSummary::from(summary)))
}

// ---------------------------------------------------------------------
// Public key-authenticated seam
// ---------------------------------------------------------------------

/// `GET /api/v1/public/ping`.
#[utoipa::path(
    get,
    path = "/api/v1/public/ping",
    tag = "public-api",
    description = "Authenticate an API key (X-Api-Key header or Bearer value) and answer its center and scopes; unknown, revoked and expired keys answer 401 API_KEY_INVALID. Each successful call records key usage.",
    responses((status = 200, description = "Authenticated key center and scopes", body = Envelope<PublicPing>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn public_ping(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<PublicPing>>, ApiError> {
    let presented = presented_key(&headers);
    let key_caller = service::authenticate_key(&state.pool, presented.as_deref()).await?;
    Ok(Envelope::ok(PublicPing {
        center_id: key_caller.center_id,
        scopes: key_caller.scopes,
    }))
}

/// `GET /api/v1/public/center`.
#[utoipa::path(
    get,
    path = "/api/v1/public/center",
    tag = "public-api",
    description = "Read the profile of the center the API key belongs to; requires the center:read scope, otherwise 403 API_KEY_SCOPE_DENIED. The key only ever reads its own center.",
    responses((status = 200, description = "Center profile", body = Envelope<PublicCenterProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn public_center(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<PublicCenterProfile>>, ApiError> {
    let presented = presented_key(&headers);
    let key_caller = service::authenticate_key(&state.pool, presented.as_deref()).await?;
    let profile = service::public_center_profile(&state.pool, &key_caller).await?;
    Ok(Envelope::ok(PublicCenterProfile::from(profile)))
}
