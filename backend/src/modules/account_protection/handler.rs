//! HTTP handlers for account sharing
//! protection (feature 67): managers state the
//! per-center device and concurrent-session
//! caps, anomaly thresholds, enforcement mode
//! and watermark; staff record or evaluate
//! sharing anomalies and work the cases, and
//! record enforcement actions. The service
//! layer owns validation, lifecycles and risk
//! scoring; these handlers authenticate, check
//! the permission plus a matrix role and center
//! scope, and map DTOs.
//!
//! RBAC: `account_protection:read` for
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`; `account_protection:manage`
//! for `SUPER_ADMIN` and `ACADEMIC_MANAGER`.
//! Nothing here locks an account or revokes a
//! real session in this slice. Audit rows carry
//! kinds, statuses and counts only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::account_protection::repository::{
    ActionRow, EventRow, SettingsRow, SummaryRow,
};
use crate::modules::account_protection::service::{
    self, ActionInput, Caller, EvaluateInput, EventInput, SettingsInput,
};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that may read the protection registry;
/// the service narrows management writes to
/// `SUPER_ADMIN` and `ACADEMIC_MANAGER`.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// The center sharing policy. Defaults are
/// served with `isConfigured` false until a
/// manager saves the policy once.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the policy toggles are independent center settings"
)]
pub struct AccountProtectionSettings {
    pub is_configured: bool,
    pub enabled: bool,
    pub max_mobile_devices: i32,
    pub max_tablet_devices: i32,
    pub max_pc_devices: i32,
    pub max_concurrent_sessions: i32,
    pub anomaly_window_hours: i32,
    pub anomaly_threshold: i32,
    /// `observe`, `warn` or `restrict`.
    pub enforcement_mode: String,
    pub watermark_enabled: bool,
    pub watermark_show_name: bool,
    pub watermark_show_code: bool,
    pub watermark_opacity_percent: i32,
    /// `diagonal`, `grid` or `corner`.
    pub watermark_pattern: String,
    pub updated_at: Option<String>,
}

impl From<SettingsRow> for AccountProtectionSettings {
    fn from(row: SettingsRow) -> Self {
        Self {
            is_configured: row.is_configured,
            enabled: row.enabled,
            max_mobile_devices: row.max_mobile_devices,
            max_tablet_devices: row.max_tablet_devices,
            max_pc_devices: row.max_pc_devices,
            max_concurrent_sessions: row.max_concurrent_sessions,
            anomaly_window_hours: row.anomaly_window_hours,
            anomaly_threshold: row.anomaly_threshold,
            enforcement_mode: row.enforcement_mode,
            watermark_enabled: row.watermark_enabled,
            watermark_show_name: row.watermark_show_name,
            watermark_show_code: row.watermark_show_code,
            watermark_opacity_percent: row.watermark_opacity_percent,
            watermark_pattern: row.watermark_pattern,
            updated_at: row.updated_at,
        }
    }
}

/// Replace the center sharing policy. Omitted
/// fields take the defaults (1 device per type,
/// 3 concurrent sessions, 24-hour window,
/// threshold 5, observe mode, watermark on at
/// 18 percent diagonal).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountProtectionSettingsRequest {
    pub enabled: Option<bool>,
    pub max_mobile_devices: Option<i32>,
    pub max_tablet_devices: Option<i32>,
    pub max_pc_devices: Option<i32>,
    pub max_concurrent_sessions: Option<i32>,
    pub anomaly_window_hours: Option<i32>,
    pub anomaly_threshold: Option<i32>,
    pub enforcement_mode: Option<String>,
    pub watermark_enabled: Option<bool>,
    pub watermark_show_name: Option<bool>,
    pub watermark_show_code: Option<bool>,
    pub watermark_opacity_percent: Option<i32>,
    pub watermark_pattern: Option<String>,
}

impl From<AccountProtectionSettingsRequest> for SettingsInput {
    fn from(request: AccountProtectionSettingsRequest) -> Self {
        Self {
            enabled: request.enabled,
            max_mobile_devices: request.max_mobile_devices,
            max_tablet_devices: request.max_tablet_devices,
            max_pc_devices: request.max_pc_devices,
            max_concurrent_sessions: request.max_concurrent_sessions,
            anomaly_window_hours: request.anomaly_window_hours,
            anomaly_threshold: request.anomaly_threshold,
            enforcement_mode: request.enforcement_mode,
            watermark_enabled: request.watermark_enabled,
            watermark_show_name: request.watermark_show_name,
            watermark_show_code: request.watermark_show_code,
            watermark_opacity_percent: request.watermark_opacity_percent,
            watermark_pattern: request.watermark_pattern,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct WatermarkQuery {
    pub member_label: String,
    pub member_code: Option<String>,
}

/// Effective watermark for one member.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WatermarkPreview {
    pub enabled: bool,
    pub opacity_percent: i32,
    pub pattern: String,
    pub lines: Vec<String>,
}

/// One sharing anomaly case.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SharingEvent {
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
    /// `open`, `reviewing`, `confirmed` or
    /// `dismissed`.
    pub status: String,
    pub note: Option<String>,
    pub actions_total: i64,
    pub detected_at: String,
    pub reviewed_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<EventRow> for SharingEvent {
    fn from(row: EventRow) -> Self {
        Self {
            id: row.id,
            member_label: row.member_label,
            member_code: row.member_code,
            user_id: row.user_id,
            kind: row.kind,
            severity: row.severity,
            device_type: row.device_type,
            observed_count: row.observed_count,
            threshold_count: row.threshold_count,
            risk_score: row.risk_score,
            status: row.status,
            note: row.note,
            actions_total: row.actions_total,
            detected_at: row.detected_at,
            reviewed_at: row.reviewed_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Record one sharing anomaly case by hand.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SharingEventRequest {
    pub member_label: String,
    pub member_code: Option<String>,
    pub user_id: Option<String>,
    pub kind: String,
    pub severity: Option<String>,
    pub device_type: Option<String>,
    pub observed_count: Option<i32>,
    pub threshold_count: Option<i32>,
    pub note: Option<String>,
}

impl From<SharingEventRequest> for EventInput {
    fn from(request: SharingEventRequest) -> Self {
        Self {
            member_label: request.member_label,
            member_code: request.member_code,
            user_id: request.user_id,
            kind: request.kind,
            severity: request.severity,
            device_type: request.device_type,
            observed_count: request.observed_count,
            threshold_count: request.threshold_count,
            note: request.note,
        }
    }
}

/// Signals for one deterministic evaluation.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EvaluateRequest {
    pub member_label: String,
    pub member_code: Option<String>,
    pub user_id: Option<String>,
    pub active_sessions: i32,
    pub distinct_devices: i32,
    pub distinct_locations: i32,
    pub revoked_session_reuses: i32,
    /// Record a case when anomalous (default
    /// true).
    pub record_event: Option<bool>,
}

impl From<EvaluateRequest> for EvaluateInput {
    fn from(request: EvaluateRequest) -> Self {
        Self {
            member_label: request.member_label,
            member_code: request.member_code,
            user_id: request.user_id,
            active_sessions: request.active_sessions,
            distinct_devices: request.distinct_devices,
            distinct_locations: request.distinct_locations,
            revoked_session_reuses: request.revoked_session_reuses,
            record_event: request.record_event,
        }
    }
}

/// Result of one evaluation.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EvaluationResult {
    pub risk_score: i32,
    pub severity: String,
    pub is_anomalous: bool,
    pub suggested_action: String,
    pub reasons: Vec<String>,
    pub event: Option<SharingEvent>,
}

/// One enforcement action.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EnforcementAction {
    pub id: String,
    pub event_id: Option<String>,
    pub member_label: String,
    pub member_code: Option<String>,
    pub user_id: Option<String>,
    /// `warn`, `restrict_content`,
    /// `revoke_sessions` or `monitor`.
    pub action: String,
    /// `recorded`, `applied` or `cancelled`.
    pub status: String,
    pub reason: Option<String>,
    pub applied_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<ActionRow> for EnforcementAction {
    fn from(row: ActionRow) -> Self {
        Self {
            id: row.id,
            event_id: row.event_id,
            member_label: row.member_label,
            member_code: row.member_code,
            user_id: row.user_id,
            action: row.action,
            status: row.status,
            reason: row.reason,
            applied_at: row.applied_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Record one enforcement action. Applying it
/// later only stamps the registry in this
/// slice; no account is locked and no real
/// session is revoked.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EnforcementActionRequest {
    pub event_id: Option<String>,
    pub member_label: String,
    pub member_code: Option<String>,
    pub user_id: Option<String>,
    pub action: String,
    pub reason: Option<String>,
}

impl From<EnforcementActionRequest> for ActionInput {
    fn from(request: EnforcementActionRequest) -> Self {
        Self {
            event_id: request.event_id,
            member_label: request.member_label,
            member_code: request.member_code,
            user_id: request.user_id,
            action: request.action,
            reason: request.reason,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
}

/// Registry counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountProtectionSummary {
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

impl From<SummaryRow> for AccountProtectionSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            events_total: row.events_total,
            events_open: row.events_open,
            events_reviewing: row.events_reviewing,
            events_confirmed: row.events_confirmed,
            events_dismissed: row.events_dismissed,
            events_high_severity_open: row.events_high_severity_open,
            actions_total: row.actions_total,
            actions_recorded: row.actions_recorded,
            actions_applied: row.actions_applied,
            latest_event_at: row.latest_event_at,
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

/// `GET /api/v1/account-protection/settings`.
#[utoipa::path(
    get,
    path = "/api/v1/account-protection/settings",
    tag = "account-protection",
    description = "Read the center sharing policy; defaults are served with isConfigured false until saved once. Requires permission account_protection:read.",
    responses((status = 200, description = "Sharing policy", body = Envelope<AccountProtectionSettings>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<AccountProtectionSettings>>, ApiError> {
    let caller = authorize(&state, &headers, "account_protection:read").await?;
    let settings = service::get_settings(&state.pool, &caller).await?;
    Ok(Envelope::ok(AccountProtectionSettings::from(settings)))
}

/// `PUT /api/v1/account-protection/settings`.
#[utoipa::path(
    put,
    path = "/api/v1/account-protection/settings",
    tag = "account-protection",
    description = "Replace the center sharing policy: device and concurrent-session caps, anomaly window and threshold, enforcement mode and watermark. Requires permission account_protection:manage.",
    request_body = AccountProtectionSettingsRequest,
    responses((status = 200, description = "Updated sharing policy", body = Envelope<AccountProtectionSettings>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AccountProtectionSettingsRequest>,
) -> Result<Json<Envelope<AccountProtectionSettings>>, ApiError> {
    let caller = authorize(&state, &headers, "account_protection:manage").await?;
    let settings =
        service::update_settings(&state.pool, &caller, SettingsInput::from(request)).await?;
    Ok(Envelope::ok(AccountProtectionSettings::from(settings)))
}

/// `GET /api/v1/account-protection/watermark`.
#[utoipa::path(
    get,
    path = "/api/v1/account-protection/watermark",
    tag = "account-protection",
    description = "Effective watermark lines for one member under the center policy. Requires permission account_protection:read.",
    params(WatermarkQuery),
    responses((status = 200, description = "Watermark preview", body = Envelope<WatermarkPreview>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_watermark(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<WatermarkQuery>,
) -> Result<Json<Envelope<WatermarkPreview>>, ApiError> {
    let caller = authorize(&state, &headers, "account_protection:read").await?;
    let watermark = service::get_watermark(
        &state.pool,
        &caller,
        &query.member_label,
        query.member_code.as_deref(),
    )
    .await?;
    Ok(Envelope::ok(WatermarkPreview {
        enabled: watermark.enabled,
        opacity_percent: watermark.opacity_percent,
        pattern: watermark.pattern,
        lines: watermark.lines,
    }))
}

/// `POST /api/v1/account-protection/evaluate`.
#[utoipa::path(
    post,
    path = "/api/v1/account-protection/evaluate",
    tag = "account-protection",
    description = "Score stated sharing signals against the policy deterministically and record a case when anomalous. A disabled policy answers 422 ACCOUNT_PROTECTION_DISABLED. Requires permission account_protection:manage.",
    request_body = EvaluateRequest,
    responses((status = 200, description = "Evaluation result", body = Envelope<EvaluationResult>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn evaluate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<EvaluateRequest>,
) -> Result<Json<Envelope<EvaluationResult>>, ApiError> {
    let caller = authorize(&state, &headers, "account_protection:manage").await?;
    let result = service::evaluate(&state.pool, &caller, EvaluateInput::from(request)).await?;
    Ok(Envelope::ok(EvaluationResult {
        risk_score: result.risk_score,
        severity: result.severity,
        is_anomalous: result.is_anomalous,
        suggested_action: result.suggested_action,
        reasons: result.reasons,
        event: result.event.map(SharingEvent::from),
    }))
}

/// `GET /api/v1/account-protection/events`.
#[utoipa::path(
    get,
    path = "/api/v1/account-protection/events",
    tag = "account-protection",
    description = "List sharing anomaly cases, newest first, optionally filtered by status. Requires permission account_protection:read.",
    params(ListQuery),
    responses((status = 200, description = "Sharing event page", body = Envelope<Vec<SharingEvent>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Json<Envelope<Vec<SharingEvent>>>, ApiError> {
    let caller = authorize(&state, &headers, "account_protection:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (events, total) = service::list_events(
        &state.pool,
        &caller,
        query.status.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        events.into_iter().map(SharingEvent::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/account-protection/events`.
#[utoipa::path(
    post,
    path = "/api/v1/account-protection/events",
    tag = "account-protection",
    description = "Record one sharing anomaly case by hand; a linked account outside the center answers 422 SHARING_MEMBER_NOT_FOUND. Requires permission account_protection:manage.",
    request_body = SharingEventRequest,
    responses((status = 201, description = "Created sharing event", body = Envelope<SharingEvent>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SharingEventRequest>,
) -> Result<(StatusCode, Json<Envelope<SharingEvent>>), ApiError> {
    let caller = authorize(&state, &headers, "account_protection:manage").await?;
    let event = service::create_event(&state.pool, &caller, EventInput::from(request)).await?;
    Ok((StatusCode::CREATED, Envelope::ok(SharingEvent::from(event))))
}

/// `GET /api/v1/account-protection/events/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/account-protection/events/{id}",
    tag = "account-protection",
    description = "Get one sharing anomaly case; another center case answers SHARING_EVENT_NOT_FOUND. Requires permission account_protection:read.",
    params(("id" = String, Path, description = "Sharing event id")),
    responses((status = 200, description = "Sharing event", body = Envelope<SharingEvent>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(event_id): Path<String>,
) -> Result<Json<Envelope<SharingEvent>>, ApiError> {
    let caller = authorize(&state, &headers, "account_protection:read").await?;
    let event = service::get_event(&state.pool, &caller, &event_id).await?;
    Ok(Envelope::ok(SharingEvent::from(event)))
}

/// `POST /api/v1/account-protection/events/{id}/review`.
#[utoipa::path(
    post,
    path = "/api/v1/account-protection/events/{id}/review",
    tag = "account-protection",
    description = "Move one open case to reviewing. Other states answer 422 SHARING_EVENT_INVALID_TRANSITION. Requires permission account_protection:manage.",
    params(("id" = String, Path, description = "Sharing event id")),
    responses((status = 200, description = "Updated sharing event", body = Envelope<SharingEvent>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn review_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(event_id): Path<String>,
) -> Result<Json<Envelope<SharingEvent>>, ApiError> {
    let caller = authorize(&state, &headers, "account_protection:manage").await?;
    let event = service::set_event_status(&state.pool, &caller, &event_id, "reviewing").await?;
    Ok(Envelope::ok(SharingEvent::from(event)))
}

/// `POST /api/v1/account-protection/events/{id}/confirm`.
#[utoipa::path(
    post,
    path = "/api/v1/account-protection/events/{id}/confirm",
    tag = "account-protection",
    description = "Confirm one open or reviewing case; confirmed is final. Requires permission account_protection:manage.",
    params(("id" = String, Path, description = "Sharing event id")),
    responses((status = 200, description = "Updated sharing event", body = Envelope<SharingEvent>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn confirm_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(event_id): Path<String>,
) -> Result<Json<Envelope<SharingEvent>>, ApiError> {
    let caller = authorize(&state, &headers, "account_protection:manage").await?;
    let event = service::set_event_status(&state.pool, &caller, &event_id, "confirmed").await?;
    Ok(Envelope::ok(SharingEvent::from(event)))
}

/// `POST /api/v1/account-protection/events/{id}/dismiss`.
#[utoipa::path(
    post,
    path = "/api/v1/account-protection/events/{id}/dismiss",
    tag = "account-protection",
    description = "Dismiss one open or reviewing case; dismissed is final. Requires permission account_protection:manage.",
    params(("id" = String, Path, description = "Sharing event id")),
    responses((status = 200, description = "Updated sharing event", body = Envelope<SharingEvent>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn dismiss_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(event_id): Path<String>,
) -> Result<Json<Envelope<SharingEvent>>, ApiError> {
    let caller = authorize(&state, &headers, "account_protection:manage").await?;
    let event = service::set_event_status(&state.pool, &caller, &event_id, "dismissed").await?;
    Ok(Envelope::ok(SharingEvent::from(event)))
}

/// `GET /api/v1/account-protection/actions`.
#[utoipa::path(
    get,
    path = "/api/v1/account-protection/actions",
    tag = "account-protection",
    description = "List enforcement actions, newest first, optionally filtered by status. Requires permission account_protection:read.",
    params(ListQuery),
    responses((status = 200, description = "Enforcement action page", body = Envelope<Vec<EnforcementAction>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_actions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Json<Envelope<Vec<EnforcementAction>>>, ApiError> {
    let caller = authorize(&state, &headers, "account_protection:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (actions, total) = service::list_actions(
        &state.pool,
        &caller,
        query.status.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        actions.into_iter().map(EnforcementAction::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/account-protection/actions`.
#[utoipa::path(
    post,
    path = "/api/v1/account-protection/actions",
    tag = "account-protection",
    description = "Record one enforcement action, optionally linked to a case of the center. Requires permission account_protection:manage.",
    request_body = EnforcementActionRequest,
    responses((status = 201, description = "Created enforcement action", body = Envelope<EnforcementAction>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_action(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<EnforcementActionRequest>,
) -> Result<(StatusCode, Json<Envelope<EnforcementAction>>), ApiError> {
    let caller = authorize(&state, &headers, "account_protection:manage").await?;
    let action = service::create_action(&state.pool, &caller, ActionInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(EnforcementAction::from(action)),
    ))
}

/// `POST /api/v1/account-protection/actions/{id}/apply`.
#[utoipa::path(
    post,
    path = "/api/v1/account-protection/actions/{id}/apply",
    tag = "account-protection",
    description = "Apply one recorded enforcement action; in this slice applying only stamps the registry, no account is locked and no real session is revoked. Other states answer 422 ENFORCEMENT_ACTION_INVALID_TRANSITION. Requires permission account_protection:manage.",
    params(("id" = String, Path, description = "Enforcement action id")),
    responses((status = 200, description = "Updated enforcement action", body = Envelope<EnforcementAction>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn apply_action(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(action_id): Path<String>,
) -> Result<Json<Envelope<EnforcementAction>>, ApiError> {
    let caller = authorize(&state, &headers, "account_protection:manage").await?;
    let action = service::set_action_status(&state.pool, &caller, &action_id, "applied").await?;
    Ok(Envelope::ok(EnforcementAction::from(action)))
}

/// `POST /api/v1/account-protection/actions/{id}/cancel`.
#[utoipa::path(
    post,
    path = "/api/v1/account-protection/actions/{id}/cancel",
    tag = "account-protection",
    description = "Cancel one recorded enforcement action. Other states answer 422 ENFORCEMENT_ACTION_INVALID_TRANSITION. Requires permission account_protection:manage.",
    params(("id" = String, Path, description = "Enforcement action id")),
    responses((status = 200, description = "Updated enforcement action", body = Envelope<EnforcementAction>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_action(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(action_id): Path<String>,
) -> Result<Json<Envelope<EnforcementAction>>, ApiError> {
    let caller = authorize(&state, &headers, "account_protection:manage").await?;
    let action = service::set_action_status(&state.pool, &caller, &action_id, "cancelled").await?;
    Ok(Envelope::ok(EnforcementAction::from(action)))
}

/// `GET /api/v1/account-protection/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/account-protection/summary",
    tag = "account-protection",
    description = "Registry counts for the summary cards. Requires permission account_protection:read.",
    responses((status = 200, description = "Account protection summary", body = Envelope<AccountProtectionSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn account_protection_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<AccountProtectionSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "account_protection:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(AccountProtectionSummary::from(summary)))
}
