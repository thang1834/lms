//! HTTP handlers for the notification
//! channel configuration, routing and
//! internal test registry (feature 35):
//! managers configure Zalo OA / SMS / email
//! channels, map notification categories to
//! them and run internal dry-run tests
//! against the existing outbox; coordinators
//! read. The service layer owns validation
//! and the lifecycle; these handlers
//! authenticate, check the permission plus a
//! matrix role and center scope, and map
//! DTOs.
//!
//! RBAC: `notification_channels:read` for
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`;
//! `notification_channels:manage` for
//! `SUPER_ADMIN` and `ACADEMIC_MANAGER`. The
//! registry calls no provider, sends nothing
//! externally and stores only a configuration
//! reference name, never a secret value.
//! Audit rows carry kinds, categories,
//! statuses and counts only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::notification_channels::repository::{
    ChannelRow, RouteRow, SummaryRow, TestRunRow,
};
use crate::modules::notification_channels::service::{
    self, Caller, ChannelInput, RouteInput, TestInput,
};

/// Roles that may read the registry; the
/// service narrows management writes to
/// `SUPER_ADMIN` and `ACADEMIC_MANAGER`.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One configured notification channel with
/// its route and test rollups. Only the
/// configuration reference name is registered,
/// never a secret value.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotificationChannelConfig {
    pub id: String,
    pub code: String,
    pub display_name: String,
    /// `zalo_oa`, `sms` or `email`.
    pub channel_kind: String,
    /// `draft`, `ready` or `disabled`.
    pub status: String,
    pub sender_label: Option<String>,
    /// Name of an environment variable or
    /// vault key holding the credentials;
    /// never the credential value itself.
    pub config_reference: Option<String>,
    /// Quiet-hours window start (`HH:MM`,
    /// `Asia/Ho_Chi_Minh`), with `quietHoursEnd`.
    pub quiet_hours_start: Option<String>,
    pub quiet_hours_end: Option<String>,
    pub daily_message_limit: Option<i32>,
    pub per_minute_limit: Option<i32>,
    pub description: Option<String>,
    pub routes_total: i64,
    pub routes_enabled: i64,
    pub test_runs_total: i64,
    pub last_tested_at: Option<String>,
    /// `passed` or `blocked`.
    pub last_test_outcome: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<ChannelRow> for NotificationChannelConfig {
    fn from(row: ChannelRow) -> Self {
        Self {
            id: row.id,
            code: row.code,
            display_name: row.display_name,
            channel_kind: row.channel_kind,
            status: row.status,
            sender_label: row.sender_label,
            config_reference: row.config_reference,
            quiet_hours_start: row.quiet_hours_start,
            quiet_hours_end: row.quiet_hours_end,
            daily_message_limit: row.daily_message_limit,
            per_minute_limit: row.per_minute_limit,
            description: row.description,
            routes_total: row.routes_total,
            routes_enabled: row.routes_enabled,
            test_runs_total: row.test_runs_total,
            last_tested_at: row.last_tested_at,
            last_test_outcome: row.last_test_outcome,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one channel
/// configuration. `configReference` is the
/// uppercase name of an environment variable
/// or vault key; never state a secret value.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotificationChannelRequest {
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

impl From<NotificationChannelRequest> for ChannelInput {
    fn from(request: NotificationChannelRequest) -> Self {
        Self {
            code: request.code,
            display_name: request.display_name,
            channel_kind: request.channel_kind,
            sender_label: request.sender_label,
            config_reference: request.config_reference,
            quiet_hours_start: request.quiet_hours_start,
            quiet_hours_end: request.quiet_hours_end,
            daily_message_limit: request.daily_message_limit,
            per_minute_limit: request.per_minute_limit,
            description: request.description,
        }
    }
}

/// One routing rule mapping a notification
/// category to a configured channel.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotificationChannelRoute {
    pub id: String,
    pub channel_config_id: String,
    pub channel_code: Option<String>,
    pub channel_display_name: Option<String>,
    /// `zalo_oa`, `sms` or `email`.
    pub channel_kind: String,
    /// `draft`, `ready` or `disabled`.
    pub channel_status: Option<String>,
    /// `GENERAL`, `SCHEDULE`, `ATTENDANCE`,
    /// `LEARNING`, `BILLING` or `SYSTEM`.
    pub category: String,
    /// Lower wins among competing routes.
    pub priority: i32,
    pub is_enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl From<RouteRow> for NotificationChannelRoute {
    fn from(row: RouteRow) -> Self {
        Self {
            id: row.id,
            channel_config_id: row.channel_config_id,
            channel_code: row.channel_code,
            channel_display_name: row.channel_display_name,
            channel_kind: row.channel_kind,
            channel_status: row.channel_status,
            category: row.category,
            priority: row.priority,
            is_enabled: row.is_enabled,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one routing rule.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotificationChannelRouteRequest {
    pub channel_config_id: String,
    pub category: Option<String>,
    pub priority: Option<i32>,
    pub is_enabled: Option<bool>,
}

impl From<NotificationChannelRouteRequest> for RouteInput {
    fn from(request: NotificationChannelRouteRequest) -> Self {
        Self {
            channel_config_id: request.channel_config_id,
            category: request.category,
            priority: request.priority,
            is_enabled: request.is_enabled,
        }
    }
}

/// One internal dry-run test record. Nothing
/// was sent: the record holds the routing
/// decision and its reason codes only.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotificationChannelTestRun {
    pub id: String,
    pub channel_config_id: String,
    pub channel_code: Option<String>,
    pub channel_display_name: Option<String>,
    /// `zalo_oa`, `sms` or `email`.
    pub channel_kind: String,
    pub outbox_id: Option<String>,
    /// `GENERAL`, `SCHEDULE`, `ATTENDANCE`,
    /// `LEARNING`, `BILLING` or `SYSTEM`.
    pub category: String,
    /// `passed` or `blocked`.
    pub outcome: String,
    /// Empty when passed; otherwise the
    /// blocking reasons (`channel_not_ready`,
    /// `route_missing_or_disabled`,
    /// `quiet_hours_active`,
    /// `daily_limit_reached`,
    /// `per_minute_limit_reached`,
    /// `outbox_channel_mismatch`,
    /// `outbox_not_queued`).
    pub reason_codes: Vec<String>,
    pub quiet_hours_active: bool,
    pub daily_outbox_count: i32,
    pub per_minute_outbox_count: i32,
    pub evaluated_at: String,
    pub created_by_name: Option<String>,
    pub created_at: String,
}

impl From<TestRunRow> for NotificationChannelTestRun {
    fn from(row: TestRunRow) -> Self {
        Self {
            id: row.id,
            channel_config_id: row.channel_config_id,
            channel_code: row.channel_code,
            channel_display_name: row.channel_display_name,
            channel_kind: row.channel_kind,
            outbox_id: row.outbox_id,
            category: row.category,
            outcome: row.outcome,
            reason_codes: row.reason_codes,
            quiet_hours_active: row.quiet_hours_active,
            daily_outbox_count: row.daily_outbox_count,
            per_minute_outbox_count: row.per_minute_outbox_count,
            evaluated_at: row.evaluated_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
        }
    }
}

/// Run one internal dry-run test: state a
/// `category`, or an `outboxId` whose
/// category is read from its notification.
/// Nothing is sent and the outbox row is
/// left untouched.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotificationChannelTestRequest {
    pub category: Option<String>,
    pub outbox_id: Option<String>,
}

impl From<NotificationChannelTestRequest> for TestInput {
    fn from(request: NotificationChannelTestRequest) -> Self {
        Self {
            category: request.category,
            outbox_id: request.outbox_id,
        }
    }
}

/// Registry counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotificationChannelsSummary {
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
    /// Queued Zalo/SMS/email outbox rows of
    /// the center waiting for a provider worker.
    pub outbox_queued: i64,
}

impl From<SummaryRow> for NotificationChannelsSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            channels_total: row.channels_total,
            channels_draft: row.channels_draft,
            channels_ready: row.channels_ready,
            channels_disabled: row.channels_disabled,
            channels_zalo_oa_ready: row.channels_zalo_oa_ready,
            channels_sms_ready: row.channels_sms_ready,
            channels_email_ready: row.channels_email_ready,
            routes_total: row.routes_total,
            routes_enabled: row.routes_enabled,
            test_runs_total: row.test_runs_total,
            test_runs_passed: row.test_runs_passed,
            test_runs_blocked: row.test_runs_blocked,
            outbox_queued: row.outbox_queued,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct NotificationChannelListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub channel_kind: Option<String>,
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct NotificationChannelRouteListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub category: Option<String>,
    pub channel_kind: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct NotificationChannelTestRunListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub outcome: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct NotificationChannelPageQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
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

// ---------------------------------------------------------------------
// Channels
// ---------------------------------------------------------------------

/// `GET /api/v1/notification-channels`.
#[utoipa::path(
    get,
    path = "/api/v1/notification-channels",
    tag = "notification-channels",
    description = "List configured Zalo OA/SMS/email channels, ready first, optionally filtered by channel kind and status. Only the configuration reference name is registered, never a secret value. Requires permission notification_channels:read.",
    params(NotificationChannelListQuery),
    responses((status = 200, description = "Channel page", body = Envelope<Vec<NotificationChannelConfig>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_channels(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<NotificationChannelListQuery>,
) -> Result<Json<Envelope<Vec<NotificationChannelConfig>>>, ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (channels, total) = service::list_channels(
        &state.pool,
        &caller,
        query.channel_kind.as_deref(),
        query.status.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        channels
            .into_iter()
            .map(NotificationChannelConfig::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/notification-channels`.
#[utoipa::path(
    post,
    path = "/api/v1/notification-channels",
    tag = "notification-channels",
    description = "Create one draft channel configuration. configReference is the uppercase name of an environment variable or vault key, never a secret value. A taken code answers 409 NOTIFICATION_CHANNEL_CODE_ALREADY_EXISTS. Requires permission notification_channels:manage.",
    request_body = NotificationChannelRequest,
    responses((status = 201, description = "Created channel", body = Envelope<NotificationChannelConfig>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<NotificationChannelRequest>,
) -> Result<(StatusCode, Json<Envelope<NotificationChannelConfig>>), ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:manage").await?;
    let channel =
        service::create_channel(&state.pool, &caller, ChannelInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(NotificationChannelConfig::from(channel)),
    ))
}

/// `GET /api/v1/notification-channels/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/notification-channels/{id}",
    tag = "notification-channels",
    description = "Get one configured channel; another center channel answers NOTIFICATION_CHANNEL_NOT_FOUND. Requires permission notification_channels:read.",
    params(("id" = String, Path, description = "Channel id")),
    responses((status = 200, description = "Channel", body = Envelope<NotificationChannelConfig>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
) -> Result<Json<Envelope<NotificationChannelConfig>>, ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:read").await?;
    let channel = service::get_channel(&state.pool, &caller, &channel_id).await?;
    Ok(Envelope::ok(NotificationChannelConfig::from(channel)))
}

/// `PUT /api/v1/notification-channels/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/notification-channels/{id}",
    tag = "notification-channels",
    description = "Replace one channel configuration. The channel kind cannot change, and a ready channel must keep its sender label and configuration reference (otherwise 422 NOTIFICATION_CHANNEL_NOT_READY). Requires permission notification_channels:manage.",
    params(("id" = String, Path, description = "Channel id")),
    request_body = NotificationChannelRequest,
    responses((status = 200, description = "Updated channel", body = Envelope<NotificationChannelConfig>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
    Json(request): Json<NotificationChannelRequest>,
) -> Result<Json<Envelope<NotificationChannelConfig>>, ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:manage").await?;
    let channel = service::update_channel(
        &state.pool,
        &caller,
        &channel_id,
        ChannelInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(NotificationChannelConfig::from(channel)))
}

/// `POST /api/v1/notification-channels/{id}/activate`.
#[utoipa::path(
    post,
    path = "/api/v1/notification-channels/{id}/activate",
    tag = "notification-channels",
    description = "Activate one draft or disabled channel. It needs a sender label and a configuration reference name, otherwise 422 NOTIFICATION_CHANNEL_NOT_READY. Activation calls no provider and proves no credential. Requires permission notification_channels:manage.",
    params(("id" = String, Path, description = "Channel id")),
    responses((status = 200, description = "Updated channel", body = Envelope<NotificationChannelConfig>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn activate_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
) -> Result<Json<Envelope<NotificationChannelConfig>>, ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:manage").await?;
    let channel = service::activate_channel(&state.pool, &caller, &channel_id).await?;
    Ok(Envelope::ok(NotificationChannelConfig::from(channel)))
}

/// `POST /api/v1/notification-channels/{id}/disable`.
#[utoipa::path(
    post,
    path = "/api/v1/notification-channels/{id}/disable",
    tag = "notification-channels",
    description = "Disable one ready channel. Other states answer 422 NOTIFICATION_CHANNEL_INVALID_TRANSITION. Requires permission notification_channels:manage.",
    params(("id" = String, Path, description = "Channel id")),
    responses((status = 200, description = "Updated channel", body = Envelope<NotificationChannelConfig>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn disable_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
) -> Result<Json<Envelope<NotificationChannelConfig>>, ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:manage").await?;
    let channel = service::disable_channel(&state.pool, &caller, &channel_id).await?;
    Ok(Envelope::ok(NotificationChannelConfig::from(channel)))
}

/// `DELETE /api/v1/notification-channels/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/notification-channels/{id}",
    tag = "notification-channels",
    description = "Soft-delete one draft or disabled channel together with its routing rules; test runs stay as history. A ready channel must be disabled first. Requires permission notification_channels:manage.",
    params(("id" = String, Path, description = "Channel id")),
    responses((status = 200, description = "Deleted channel", body = Envelope<NotificationChannelConfig>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
) -> Result<Json<Envelope<NotificationChannelConfig>>, ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:manage").await?;
    let channel = service::delete_channel(&state.pool, &caller, &channel_id).await?;
    Ok(Envelope::ok(NotificationChannelConfig::from(channel)))
}

/// `POST /api/v1/notification-channels/{id}/test`.
#[utoipa::path(
    post,
    path = "/api/v1/notification-channels/{id}/test",
    tag = "notification-channels",
    description = "Run one internal dry-run test of the channel for a stated category or one queued outbox row. Nothing is sent, no provider is called, the outbox row is left untouched and no quota is consumed; the recorded outcome is passed only when the channel is ready, an enabled route maps the category to it, quiet hours are not active and the configured limits are not already reached. Requires permission notification_channels:manage.",
    params(("id" = String, Path, description = "Channel id")),
    request_body = NotificationChannelTestRequest,
    responses((status = 201, description = "Recorded test run", body = Envelope<NotificationChannelTestRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn run_channel_test(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
    Json(request): Json<NotificationChannelTestRequest>,
) -> Result<(StatusCode, Json<Envelope<NotificationChannelTestRun>>), ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:manage").await?;
    let run =
        service::run_channel_test(&state.pool, &caller, &channel_id, TestInput::from(request))
            .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(NotificationChannelTestRun::from(run)),
    ))
}

/// `GET /api/v1/notification-channels/{id}/test-runs`.
#[utoipa::path(
    get,
    path = "/api/v1/notification-channels/{id}/test-runs",
    tag = "notification-channels",
    description = "List internal dry-run test records of one channel, newest first. Requires permission notification_channels:read.",
    params(("id" = String, Path, description = "Channel id"), NotificationChannelPageQuery),
    responses((status = 200, description = "Test run page", body = Envelope<Vec<NotificationChannelTestRun>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_channel_test_runs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
    Query(query): Query<NotificationChannelPageQuery>,
) -> Result<Json<Envelope<Vec<NotificationChannelTestRun>>>, ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (runs, total) = service::list_channel_test_runs(
        &state.pool,
        &caller,
        &channel_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        runs.into_iter()
            .map(NotificationChannelTestRun::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/notification-channels/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/notification-channels/summary",
    tag = "notification-channels",
    description = "Registry counts for the summary cards, including queued Zalo/SMS/email outbox rows. Requires permission notification_channels:read.",
    responses((status = 200, description = "Notification channels summary", body = Envelope<NotificationChannelsSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn notification_channels_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<NotificationChannelsSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(NotificationChannelsSummary::from(summary)))
}

// ---------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------

/// `GET /api/v1/notification-channel-routes`.
#[utoipa::path(
    get,
    path = "/api/v1/notification-channel-routes",
    tag = "notification-channels",
    description = "List routing rules by category, channel kind and priority, optionally filtered by category and channel kind. Requires permission notification_channels:read.",
    params(NotificationChannelRouteListQuery),
    responses((status = 200, description = "Route page", body = Envelope<Vec<NotificationChannelRoute>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_routes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<NotificationChannelRouteListQuery>,
) -> Result<Json<Envelope<Vec<NotificationChannelRoute>>>, ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (routes, total) = service::list_routes(
        &state.pool,
        &caller,
        query.category.as_deref(),
        query.channel_kind.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        routes
            .into_iter()
            .map(NotificationChannelRoute::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/notification-channel-routes`.
#[utoipa::path(
    post,
    path = "/api/v1/notification-channel-routes",
    tag = "notification-channels",
    description = "Create one routing rule mapping a notification category to a configured channel. A duplicate category/channel answers 409 NOTIFICATION_CHANNEL_ROUTE_ALREADY_EXISTS and a taken priority 409 NOTIFICATION_CHANNEL_ROUTE_PRIORITY_ALREADY_EXISTS. Requires permission notification_channels:manage.",
    request_body = NotificationChannelRouteRequest,
    responses((status = 201, description = "Created route", body = Envelope<NotificationChannelRoute>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<NotificationChannelRouteRequest>,
) -> Result<(StatusCode, Json<Envelope<NotificationChannelRoute>>), ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:manage").await?;
    let route = service::create_route(&state.pool, &caller, RouteInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(NotificationChannelRoute::from(route)),
    ))
}

/// `PUT /api/v1/notification-channel-routes/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/notification-channel-routes/{id}",
    tag = "notification-channels",
    description = "Replace one routing rule. Requires permission notification_channels:manage.",
    params(("id" = String, Path, description = "Route id")),
    request_body = NotificationChannelRouteRequest,
    responses((status = 200, description = "Updated route", body = Envelope<NotificationChannelRoute>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
    Json(request): Json<NotificationChannelRouteRequest>,
) -> Result<Json<Envelope<NotificationChannelRoute>>, ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:manage").await?;
    let route =
        service::update_route(&state.pool, &caller, &route_id, RouteInput::from(request)).await?;
    Ok(Envelope::ok(NotificationChannelRoute::from(route)))
}

/// `DELETE /api/v1/notification-channel-routes/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/notification-channel-routes/{id}",
    tag = "notification-channels",
    description = "Soft-delete one routing rule. Requires permission notification_channels:manage.",
    params(("id" = String, Path, description = "Route id")),
    responses((status = 200, description = "Deleted route", body = Envelope<NotificationChannelRoute>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
) -> Result<Json<Envelope<NotificationChannelRoute>>, ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:manage").await?;
    let route = service::delete_route(&state.pool, &caller, &route_id).await?;
    Ok(Envelope::ok(NotificationChannelRoute::from(route)))
}

// ---------------------------------------------------------------------
// Test runs
// ---------------------------------------------------------------------

/// `GET /api/v1/notification-channel-test-runs`.
#[utoipa::path(
    get,
    path = "/api/v1/notification-channel-test-runs",
    tag = "notification-channels",
    description = "List internal dry-run test records across channels, newest first, optionally filtered by outcome. Requires permission notification_channels:read.",
    params(NotificationChannelTestRunListQuery),
    responses((status = 200, description = "Test run page", body = Envelope<Vec<NotificationChannelTestRun>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_test_runs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<NotificationChannelTestRunListQuery>,
) -> Result<Json<Envelope<Vec<NotificationChannelTestRun>>>, ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (runs, total) = service::list_test_runs(
        &state.pool,
        &caller,
        query.outcome.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        runs.into_iter()
            .map(NotificationChannelTestRun::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/notification-channel-test-runs/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/notification-channel-test-runs/{id}",
    tag = "notification-channels",
    description = "Get one internal dry-run test record; another center record answers NOTIFICATION_CHANNEL_TEST_RUN_NOT_FOUND. Requires permission notification_channels:read.",
    params(("id" = String, Path, description = "Test run id")),
    responses((status = 200, description = "Test run", body = Envelope<NotificationChannelTestRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_test_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(test_run_id): Path<String>,
) -> Result<Json<Envelope<NotificationChannelTestRun>>, ApiError> {
    let caller = authorize(&state, &headers, "notification_channels:read").await?;
    let run = service::get_test_run(&state.pool, &caller, &test_run_id).await?;
    Ok(Envelope::ok(NotificationChannelTestRun::from(run)))
}
