//! HTTP handlers for the notification center foundation
//! (phase 9, issue #13, features 7 and 35).
//!
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER` manage the message
//! templates of their center (`{{name}}` placeholders are
//! rendered server-side from a flat string map at send time;
//! unknown placeholders stay visible instead of silently
//! blank). Staff with `notifications:send` send one rendered
//! message to up to 200 named recipients of the center, from
//! a template or ad-hoc title/body. `TEACHER` is narrowed to
//! students of classes they teach and parents linked to those
//! students (RBAC matrix 3.8, CLASS scope); the three staff
//! roles send center-wide.
//!
//! Delivery respects each recipient's per-category channel
//! preferences (defaults: in-app/email/Zalo/push on, SMS
//! opt-in). An in-app-enabled recipient gets a visible inbox
//! row; every requested external channel the recipient has
//! enabled queues one outbox row. This slice never calls an
//! external provider — Zalo OA/SMTP/SMS/push workers drain
//! the outbox in a later phase-9 slice once credentials
//! exist — so outbox rows stay `QUEUED` and staff can list
//! and re-queue them. A recipient who disabled every
//! requested channel is counted as skipped, never silently
//! dropped.
//!
//! Every tenant role reads only its own inbox and its own
//! preferences (`notifications:read`, OWN scope); marking
//! read touches only the caller's rows, and another user's
//! notification answers the same `NOTIFICATION_NOT_FOUND` as
//! a missing one. Template create/update/delete and each
//! send write audit entries in the same transaction.
//! `PLATFORM_ADMIN` receives only `notifications:read`
//! (migration 0067) for its own center-less platform inbox
//! — the backup overdue alert lands there — and none of the
//! send/template/outbox permissions, so a platform operator
//! still cannot send into or inspect any center.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::notifications::realtime;
use crate::modules::teacher::handler::{
    audit_tx, caller_roles, has_role, permission_denied, require_center,
};

/// Roles that manage templates (RBAC matrix 3.8).
const TEMPLATE_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Roles that send center-wide and inspect the outbox.
const STAFF_SEND_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may send at all; TEACHER is class-scoped.
const SEND_ROLES: [&str; 4] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
];
/// Every tenant role owns an inbox and preferences.
pub(crate) const READ_ROLES: [&str; 8] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "EXAMINER",
    "STUDENT",
    "PARENT",
];

const CATEGORIES: [&str; 6] = [
    "GENERAL",
    "SCHEDULE",
    "ATTENDANCE",
    "LEARNING",
    "BILLING",
    "SYSTEM",
];
const CHANNELS: [&str; 5] = ["IN_APP", "EMAIL", "ZALO", "SMS", "PUSH"];
const EXTERNAL_CHANNELS: [&str; 4] = ["EMAIL", "ZALO", "SMS", "PUSH"];
const OUTBOX_STATUSES: [&str; 4] = ["QUEUED", "SENDING", "SENT", "FAILED"];
const MAX_RECIPIENTS: usize = 200;
const MAX_NAME_CHARS: usize = 160;
const MAX_TITLE_CHARS: usize = 200;
const MAX_BODY_CHARS: usize = 4000;
const MAX_LINK_CHARS: usize = 500;
const MAX_VARIABLES: usize = 50;
const MAX_VARIABLE_VALUE_CHARS: usize = 500;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One centrally managed message template. `titleTemplate`
/// and `bodyTemplate` may carry `{{name}}` placeholders
/// rendered from the send request's `variables`.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct NotificationTemplate {
    pub id: String,
    /// Code unique among live templates of the center.
    pub code: String,
    pub name: String,
    /// `GENERAL`/`SCHEDULE`/`ATTENDANCE`/`LEARNING`/`BILLING`/`SYSTEM`.
    pub category: String,
    pub title_template: String,
    pub body_template: String,
    /// Channels used when a send does not name its own.
    pub default_channels: Vec<String>,
    pub is_active: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Create or fully update a template. On update the code
/// cannot change (omit it or send the same code).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotificationTemplateRequest {
    pub code: Option<String>,
    pub name: String,
    pub category: Option<String>,
    pub title_template: String,
    pub body_template: String,
    pub default_channels: Option<Vec<String>>,
    pub is_active: Option<bool>,
}

/// One inbox notification of the caller; title/body are the
/// rendered snapshot taken at send time.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    pub id: String,
    pub category: String,
    pub title: String,
    pub body: String,
    /// In-app deep link path, when the sender provided one.
    pub link_path: Option<String>,
    pub is_read: bool,
    pub read_at: Option<String>,
    pub sender_name: Option<String>,
    pub created_at: String,
}

/// Send one message to named recipients, either from a
/// template (`templateId`, optionally overridden title/body
/// are rejected) or ad-hoc (`title` + `body`). `channels`
/// defaults to the template's channels, or `IN_APP` ad-hoc.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SendNotificationRequest {
    pub template_id: Option<String>,
    pub title: Option<String>,
    pub body: Option<String>,
    pub category: Option<String>,
    pub link_path: Option<String>,
    pub channels: Option<Vec<String>>,
    pub recipient_user_ids: Vec<String>,
    /// Flat `{{name}}` placeholder values for templates.
    pub variables: Option<HashMap<String, String>>,
}

/// Outcome of one send: how many recipients got an inbox
/// row, how many external deliveries were queued, and how
/// many recipients were skipped because they disabled every
/// requested channel.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SendNotificationResult {
    pub category: String,
    pub title: String,
    pub recipient_count: i64,
    pub inbox_count: i64,
    pub queued_count: i64,
    pub skipped_count: i64,
}

/// Channel switches for one category. Defaults when the user
/// never saved: in-app/email/Zalo/push on, SMS off.
#[derive(Serialize, Deserialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one independent switch per delivery channel"
)]
pub struct NotificationPreference {
    pub category: String,
    pub in_app_enabled: bool,
    pub email_enabled: bool,
    pub zalo_enabled: bool,
    pub sms_enabled: bool,
    pub push_enabled: bool,
}

/// Replace the caller's preferences; categories not listed
/// keep their current (or default) values.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePreferencesRequest {
    pub preferences: Vec<NotificationPreference>,
}

/// One queued external delivery as staff see it.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct NotificationOutboxEntry {
    pub id: String,
    pub notification_id: String,
    pub recipient_user_id: String,
    pub recipient_name: String,
    /// `EMAIL`/`ZALO`/`SMS`/`PUSH`.
    pub channel: String,
    /// `QUEUED`/`SENDING`/`SENT`/`FAILED`.
    pub status: String,
    pub attempts: i32,
    pub last_error: Option<String>,
    pub title: String,
    pub created_at: String,
    pub sent_at: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListTemplatesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub is_active: Option<bool>,
    pub category: Option<String>,
    /// Case-insensitive substring over code and name.
    pub q: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListNotificationsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub unread_only: Option<bool>,
    pub category: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListOutboxQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub channel: Option<String>,
}

// ---------------------------------------------------------------------
// Pure validation and rendering
// ---------------------------------------------------------------------

fn trimmed_required(
    raw: &str,
    min_chars: usize,
    max_chars: usize,
    field: &'static str,
) -> Result<String, ApiError> {
    let value = raw.trim();
    let count = value.chars().count();
    if count < min_chars || count > max_chars {
        return Err(ApiError::validation(field));
    }
    Ok(value.to_string())
}

fn validate_category(raw: Option<&str>) -> Result<String, ApiError> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        None => Ok("GENERAL".to_string()),
        Some(value) if CATEGORIES.contains(&value) => Ok(value.to_string()),
        Some(_) => Err(ApiError::validation(
            "category must be GENERAL, SCHEDULE, ATTENDANCE, LEARNING, BILLING or SYSTEM.",
        )),
    }
}

/// Normalizes a channel list: upper-cased, de-duplicated in
/// canonical order, at least one known channel.
fn validate_channels(raw: Option<&[String]>) -> Result<Option<Vec<String>>, ApiError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let mut channels: Vec<String> = Vec::new();
    for item in raw {
        let channel = item.trim().to_ascii_uppercase();
        if !CHANNELS.contains(&channel.as_str()) {
            return Err(ApiError::validation(
                "channels may only contain IN_APP, EMAIL, ZALO, SMS or PUSH.",
            ));
        }
        if !channels.contains(&channel) {
            channels.push(channel);
        }
    }
    if channels.is_empty() {
        return Err(ApiError::validation("channels must not be empty."));
    }
    channels.sort_by_key(|channel| {
        CHANNELS
            .iter()
            .position(|known| known == channel)
            .unwrap_or(usize::MAX)
    });
    Ok(Some(channels))
}

/// Normalizes a template code like discount codes.
fn normalize_code(raw: &str) -> Option<String> {
    let code = raw.trim().to_ascii_uppercase();
    let mut chars = code.chars();
    let first_ok = chars.next().is_some_and(|ch| ch.is_ascii_alphanumeric());
    if !first_ok || !(3..=50).contains(&code.len()) {
        return None;
    }
    if code
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        Some(code)
    } else {
        None
    }
}

/// Renders `{{name}}` placeholders from a flat string map.
/// Unknown or malformed placeholders are left untouched so a
/// template typo stays visible in the delivered message.
fn render_template(template: &str, variables: &HashMap<String, String>) -> String {
    let mut rendered = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        rendered.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        if let Some(close) = after.find("}}") {
            let name = after[..close].trim();
            if let Some(value) = variables.get(name) {
                rendered.push_str(value);
            } else {
                rendered.push_str("{{");
                rendered.push_str(&after[..close]);
                rendered.push_str("}}");
            }
            rest = &after[close + 2..];
        } else {
            rendered.push_str("{{");
            rest = after;
        }
    }
    rendered.push_str(rest);
    rendered
}

fn default_preference(category: &str) -> NotificationPreference {
    NotificationPreference {
        category: category.to_string(),
        in_app_enabled: true,
        email_enabled: true,
        zalo_enabled: true,
        sms_enabled: false,
        push_enabled: true,
    }
}

/// Whether one channel is enabled in a preference row.
fn channel_enabled(preference: &NotificationPreference, channel: &str) -> bool {
    match channel {
        "IN_APP" => preference.in_app_enabled,
        "EMAIL" => preference.email_enabled,
        "ZALO" => preference.zalo_enabled,
        "SMS" => preference.sms_enabled,
        "PUSH" => preference.push_enabled,
        _ => false,
    }
}

/// Delivery plan for one recipient: show in inbox, queue
/// these external channels, or skip entirely.
#[derive(PartialEq, Eq, Debug)]
struct DeliveryPlan {
    inbox_visible: bool,
    queued_channels: Vec<String>,
}

fn delivery_plan(channels: &[String], preference: &NotificationPreference) -> DeliveryPlan {
    let inbox_visible =
        channels.iter().any(|channel| channel == "IN_APP") && preference.in_app_enabled;
    let queued_channels = channels
        .iter()
        .filter(|channel| EXTERNAL_CHANNELS.contains(&channel.as_str()))
        .filter(|channel| channel_enabled(preference, channel))
        .cloned()
        .collect();
    DeliveryPlan {
        inbox_visible,
        queued_channels,
    }
}

impl DeliveryPlan {
    fn is_skipped(&self) -> bool {
        !self.inbox_visible && self.queued_channels.is_empty()
    }
}

/// Validated template terms ready to store.
struct TemplateTerms {
    code: String,
    name: String,
    category: String,
    title_template: String,
    body_template: String,
    default_channels: Vec<String>,
    is_active: bool,
}

fn validate_template_terms(
    body: &NotificationTemplateRequest,
    current_code: Option<&str>,
) -> Result<TemplateTerms, ApiError> {
    let code = match (&body.code, current_code) {
        (Some(raw), _) => normalize_code(raw).ok_or_else(|| {
            ApiError::validation(
                "code must be 3-50 characters of A-Z, 0-9, '-' or '_', starting alphanumeric.",
            )
        })?,
        (None, Some(current)) => current.to_string(),
        (None, None) => return Err(ApiError::validation("code is required.")),
    };
    if let Some(current) = current_code {
        if code != current {
            return Err(ApiError::validation(
                "code cannot be changed; create a new template instead.",
            ));
        }
    }
    Ok(TemplateTerms {
        code,
        name: trimmed_required(
            &body.name,
            2,
            MAX_NAME_CHARS,
            "name must be between 2 and 160 characters.",
        )?,
        category: validate_category(body.category.as_deref())?,
        title_template: trimmed_required(
            &body.title_template,
            1,
            MAX_TITLE_CHARS,
            "titleTemplate must be between 1 and 200 characters.",
        )?,
        body_template: trimmed_required(
            &body.body_template,
            1,
            MAX_BODY_CHARS,
            "bodyTemplate must be between 1 and 4000 characters.",
        )?,
        default_channels: validate_channels(body.default_channels.as_deref())?
            .unwrap_or_else(|| vec!["IN_APP".to_string()]),
        is_active: body.is_active.unwrap_or(true),
    })
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn template_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOTIFICATION_TEMPLATE_NOT_FOUND",
        "Notification template was not found.",
    )
}

fn notification_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOTIFICATION_NOT_FOUND",
        "Notification was not found.",
    )
}

fn outbox_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOTIFICATION_OUTBOX_NOT_FOUND",
        "Notification outbox entry was not found.",
    )
}

fn user_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "USER_NOT_FOUND", "User not found.")
}

pub(crate) async fn require_notifications(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<(Authorized, String, Vec<String>), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_role(&roles, allowed_roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id, roles))
}

/// Whether an account may use the own-inbox surfaces
/// (list/mark-read/preferences/WebSocket ticket): a tenant
/// account with any tenant role, or a center-less
/// `PLATFORM_ADMIN` operator reading its platform inbox
/// (migration 0067). A center-less account without the
/// platform role (for example the website-defaults
/// `SUPER_ADMIN`) stays denied, exactly as `require_center`
/// denied it before, and a tenant account never reaches the
/// platform scope because its center scope is its own.
fn own_inbox_allowed(center_id: Option<&str>, roles: &[String]) -> bool {
    match center_id {
        Some(_) => has_role(roles, &READ_ROLES),
        None => has_role(roles, &["PLATFORM_ADMIN"]),
    }
}

/// Own-inbox gate: `notifications:read` plus
/// [`own_inbox_allowed`]. Answers the caller's scope —
/// `Some(center_id)` for tenant accounts, `None` for the
/// platform inbox — so every own-inbox query can scope with
/// `center_id IS NOT DISTINCT FROM $n::uuid` and a caller
/// only ever sees rows addressed to themselves in their own
/// scope.
pub(crate) async fn require_own_notifications(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(Authorized, Option<String>), ApiError> {
    let caller = rbac::require_permission(state, headers, "notifications:read").await?;
    let roles = caller_roles(state, &caller).await?;
    if !own_inbox_allowed(caller.center_id(), &roles) {
        return Err(permission_denied());
    }
    let center_id = caller.center_id().map(ToString::to_string);
    Ok((caller, center_id))
}

const TEMPLATE_COLUMNS: &str = "t.id::text AS id, t.code, t.name, t.category, \
     t.title_template, t.body_template, t.default_channels, t.is_active, \
     t.created_at::text AS created_at, t.updated_at::text AS updated_at";

fn template_from_row(row: &sqlx::postgres::PgRow) -> Result<NotificationTemplate, ApiError> {
    Ok(NotificationTemplate {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        name: row.try_get("name")?,
        category: row.try_get("category")?,
        title_template: row.try_get("title_template")?,
        body_template: row.try_get("body_template")?,
        default_channels: row.try_get("default_channels")?,
        is_active: row.try_get("is_active")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_template(
    state: &AppState,
    center_id: &str,
    template_id: &str,
) -> Result<NotificationTemplate, ApiError> {
    if uuid::Uuid::parse_str(template_id).is_err() {
        return Err(template_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {TEMPLATE_COLUMNS} FROM notification_templates t \
         WHERE t.id = $1::uuid AND t.center_id = $2::uuid \
           AND t.deleted_at IS NULL"
    )))
    .bind(template_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => template_from_row(&row),
        None => Err(template_not_found()),
    }
}

// ---------------------------------------------------------------------
// Endpoints: templates
// ---------------------------------------------------------------------

/// `GET /api/v1/notification-templates` — management list.
#[utoipa::path(
    get,
    path = "/api/v1/notification-templates",
    tag = "notifications",
    description = "List notification message templates of the caller's center, newest first, paginated page/perPage (default 20, max 100), filtered by isActive, category and free-text q over code and name. Requires permission notification-templates:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(ListTemplatesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of templates", body = Envelope<Vec<NotificationTemplate>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_notification_templates(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListTemplatesQuery>,
) -> Result<Json<Envelope<Vec<NotificationTemplate>>>, ApiError> {
    let (_caller, center_id, _roles) = require_notifications(
        &state,
        &headers,
        "notification-templates:manage",
        &TEMPLATE_ROLES,
    )
    .await?;
    let category = match query.category.as_deref() {
        None => None,
        Some(raw) => Some(validate_category(Some(raw))?),
    };
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "t.center_id = $1::uuid AND t.deleted_at IS NULL \
         AND ($2::boolean IS NULL OR t.is_active = $2) \
         AND ($3::text IS NULL OR t.category = $3) \
         AND ($4::text IS NULL \
              OR t.code ILIKE '%' || $4 || '%' \
              OR t.name ILIKE '%' || $4 || '%')";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM notification_templates t WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(query.is_active)
    .bind(category.as_deref())
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {TEMPLATE_COLUMNS} FROM notification_templates t \
         WHERE {scope} \
         ORDER BY t.created_at DESC, t.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(query.is_active)
    .bind(category.as_deref())
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut templates = Vec::with_capacity(rows.len());
    for row in &rows {
        templates.push(template_from_row(row)?);
    }
    Ok(Envelope::paged(templates, page_meta(page, per_page, total)))
}

/// `POST /api/v1/notification-templates` — create one template.
#[utoipa::path(
    post,
    path = "/api/v1/notification-templates",
    tag = "notifications",
    description = "Create a notification message template for the caller's center: code (3-50 characters, normalized to upper-case, unique among live templates of the center, a duplicate answers 409 NOTIFICATION_TEMPLATE_CODE_ALREADY_EXISTS), name, category, titleTemplate/bodyTemplate with {{name}} placeholders, defaultChannels subset of IN_APP/EMAIL/ZALO/SMS/PUSH and the isActive switch. Requires permission notification-templates:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = NotificationTemplateRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created template", body = Envelope<NotificationTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_notification_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<NotificationTemplateRequest>,
) -> Result<(StatusCode, Json<Envelope<NotificationTemplate>>), ApiError> {
    let (caller, center_id, _roles) = require_notifications(
        &state,
        &headers,
        "notification-templates:manage",
        &TEMPLATE_ROLES,
    )
    .await?;
    let terms = validate_template_terms(&body, None)?;
    let mut tx = state.pool.begin().await?;
    let inserted = sqlx::query_scalar(
        "INSERT INTO notification_templates \
             (center_id, code, name, category, title_template, \
              body_template, default_channels, is_active, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, \
                 $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&terms.code)
    .bind(&terms.name)
    .bind(&terms.category)
    .bind(&terms.title_template)
    .bind(&terms.body_template)
    .bind(&terms.default_channels)
    .bind(terms.is_active)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await;
    let template_id: String = match inserted {
        Ok(id) => id,
        Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "NOTIFICATION_TEMPLATE_CODE_ALREADY_EXISTS",
                "A live notification template with this code already exists in the center.",
            ));
        }
        Err(error) => return Err(error.into()),
    };
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "notification_template.created",
        "notification_template",
        &template_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_template(&state, &center_id, &template_id).await?),
    ))
}

/// `GET /api/v1/notification-templates/{id}` — one template.
#[utoipa::path(
    get,
    path = "/api/v1/notification-templates/{id}",
    tag = "notifications",
    description = "One notification template of the caller's center. A template outside the center answers NOTIFICATION_TEMPLATE_NOT_FOUND. Requires permission notification-templates:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Template id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Template", body = Envelope<NotificationTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_notification_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<Json<Envelope<NotificationTemplate>>, ApiError> {
    let (_caller, center_id, _roles) = require_notifications(
        &state,
        &headers,
        "notification-templates:manage",
        &TEMPLATE_ROLES,
    )
    .await?;
    Ok(Envelope::ok(
        load_template(&state, &center_id, &template_id).await?,
    ))
}

/// `PUT /api/v1/notification-templates/{id}` — full update.
#[utoipa::path(
    put,
    path = "/api/v1/notification-templates/{id}",
    tag = "notifications",
    description = "Fully update a notification template, including the isActive switch (deactivating stops new sends from it immediately, delivered history keeps its rendered snapshot). The code itself cannot change. Requires permission notification-templates:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Template id (UUID)")),
    request_body = NotificationTemplateRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated template", body = Envelope<NotificationTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_notification_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    Json(body): Json<NotificationTemplateRequest>,
) -> Result<Json<Envelope<NotificationTemplate>>, ApiError> {
    let (caller, center_id, _roles) = require_notifications(
        &state,
        &headers,
        "notification-templates:manage",
        &TEMPLATE_ROLES,
    )
    .await?;
    let current = load_template(&state, &center_id, &template_id).await?;
    let terms = validate_template_terms(&body, Some(&current.code))?;
    let mut tx = state.pool.begin().await?;
    let updated = sqlx::query(
        "UPDATE notification_templates \
         SET name = $3, category = $4, title_template = $5, \
             body_template = $6, default_channels = $7, \
             is_active = $8, updated_at = now(), \
             updated_by = $9::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&template_id)
    .bind(&center_id)
    .bind(&terms.name)
    .bind(&terms.category)
    .bind(&terms.title_template)
    .bind(&terms.body_template)
    .bind(&terms.default_channels)
    .bind(terms.is_active)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(template_not_found());
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "notification_template.updated",
        "notification_template",
        &template_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_template(&state, &center_id, &template_id).await?,
    ))
}

/// `DELETE /api/v1/notification-templates/{id}` — soft delete.
#[utoipa::path(
    delete,
    path = "/api/v1/notification-templates/{id}",
    tag = "notifications",
    description = "Soft-delete a notification template; it stops being sendable immediately, delivered notifications keep their rendered snapshot, and the same code text may be created again afterwards. Requires permission notification-templates:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Template id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_notification_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let (caller, center_id, _roles) = require_notifications(
        &state,
        &headers,
        "notification-templates:manage",
        &TEMPLATE_ROLES,
    )
    .await?;
    if uuid::Uuid::parse_str(&template_id).is_err() {
        return Err(template_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let deleted = sqlx::query(
        "UPDATE notification_templates \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&template_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if deleted.rows_affected() == 0 {
        return Err(template_not_found());
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "notification_template.deleted",
        "notification_template",
        &template_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------
// Endpoints: send
// ---------------------------------------------------------------------

/// Verifies every recipient exists active in the center; a
/// TEACHER caller may only reach students of classes they
/// teach and parents linked to those students.
async fn verify_recipients(
    state: &AppState,
    center_id: &str,
    caller: &Authorized,
    roles: &[String],
    recipient_ids: &[String],
) -> Result<(), ApiError> {
    let found: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM users \
         WHERE center_id = $1::uuid AND status = 'active' \
           AND id::text = ANY($2)",
    )
    .bind(center_id)
    .bind(recipient_ids)
    .fetch_one(&state.pool)
    .await?;
    if found != i64::try_from(recipient_ids.len()).unwrap_or(-1) {
        return Err(user_not_found());
    }
    if has_role(roles, &STAFF_SEND_ROLES) {
        return Ok(());
    }
    // TEACHER scope (RBAC matrix 3.8): own-class students and
    // their linked parents only.
    let reachable: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM users u \
         WHERE u.center_id = $1::uuid AND u.id::text = ANY($3) \
           AND (EXISTS(SELECT 1 FROM enrollments e \
                   JOIN classes c ON c.id = e.class_id \
                   WHERE e.student_id = u.id \
                     AND e.center_id = $1::uuid \
                     AND e.status = 'active' \
                     AND e.deleted_at IS NULL \
                     AND c.center_id = $1::uuid \
                     AND c.deleted_at IS NULL \
                     AND c.teacher_id = $2::uuid) \
                OR EXISTS(SELECT 1 FROM parent_student_links l \
                   JOIN enrollments e \
                     ON e.student_id = l.student_user_id \
                   JOIN classes c ON c.id = e.class_id \
                   WHERE l.parent_user_id = u.id \
                     AND l.center_id = $1::uuid \
                     AND l.deleted_at IS NULL \
                     AND e.center_id = $1::uuid \
                     AND e.status = 'active' \
                     AND e.deleted_at IS NULL \
                     AND c.center_id = $1::uuid \
                     AND c.deleted_at IS NULL \
                     AND c.teacher_id = $2::uuid))",
    )
    .bind(center_id)
    .bind(caller.user_id())
    .bind(recipient_ids)
    .fetch_one(&state.pool)
    .await?;
    if reachable != i64::try_from(recipient_ids.len()).unwrap_or(-1) {
        return Err(user_not_found());
    }
    Ok(())
}

/// Loads saved preferences of the recipients for one
/// category; recipients without a row get the defaults.
async fn load_preferences(
    state: &AppState,
    center_id: &str,
    category: &str,
    recipient_ids: &[String],
) -> Result<HashMap<String, NotificationPreference>, ApiError> {
    let rows = sqlx::query(
        "SELECT user_id::text AS user_id, in_app_enabled, \
                email_enabled, zalo_enabled, sms_enabled, \
                push_enabled \
         FROM notification_preferences \
         WHERE center_id = $1::uuid AND category = $2 \
           AND user_id::text = ANY($3) AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(category)
    .bind(recipient_ids)
    .fetch_all(&state.pool)
    .await?;
    let mut preferences: HashMap<String, NotificationPreference> = recipient_ids
        .iter()
        .map(|id| (id.clone(), default_preference(category)))
        .collect();
    for row in &rows {
        let user_id: String = row.try_get("user_id")?;
        preferences.insert(
            user_id,
            NotificationPreference {
                category: category.to_string(),
                in_app_enabled: row.try_get("in_app_enabled")?,
                email_enabled: row.try_get("email_enabled")?,
                zalo_enabled: row.try_get("zalo_enabled")?,
                sms_enabled: row.try_get("sms_enabled")?,
                push_enabled: row.try_get("push_enabled")?,
            },
        );
    }
    Ok(preferences)
}

/// `POST /api/v1/notifications/send` — send one message.
#[utoipa::path(
    post,
    path = "/api/v1/notifications/send",
    tag = "notifications",
    description = "Send one notification to 1-200 named active recipients of the caller's center, either from an active templateId rendered with the variables map (unknown {{placeholders}} stay visible) or ad-hoc title/body with a category. channels defaults to the template channels or IN_APP. Delivery respects each recipient's per-category preferences: in-app-enabled recipients get an inbox row, each enabled external channel (EMAIL/ZALO/SMS/PUSH) queues one outbox row for the provider workers of a later slice (nothing is sent externally by this endpoint), and recipients who disabled every requested channel are counted in skippedCount. TEACHER may only reach students of classes they teach and their linked parents; a recipient outside scope answers USER_NOT_FOUND. Requires permission notifications:send.",
    request_body = SendNotificationRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Send outcome counts", body = Envelope<SendNotificationResult>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn send_notification(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SendNotificationRequest>,
) -> Result<(StatusCode, Json<Envelope<SendNotificationResult>>), ApiError> {
    let (caller, center_id, roles) =
        require_notifications(&state, &headers, "notifications:send", &SEND_ROLES).await?;

    let mut recipient_ids: Vec<String> = Vec::new();
    for raw in &body.recipient_user_ids {
        let recipient_id = raw.trim().to_string();
        if uuid::Uuid::parse_str(&recipient_id).is_err() {
            return Err(user_not_found());
        }
        if !recipient_ids.contains(&recipient_id) {
            recipient_ids.push(recipient_id);
        }
    }
    if recipient_ids.is_empty() || recipient_ids.len() > MAX_RECIPIENTS {
        return Err(ApiError::validation(
            "recipientUserIds must list between 1 and 200 recipients.",
        ));
    }
    let variables = body.variables.clone().unwrap_or_default();
    if variables.len() > MAX_VARIABLES
        || variables
            .values()
            .any(|value| value.chars().count() > MAX_VARIABLE_VALUE_CHARS)
    {
        return Err(ApiError::validation(
            "variables may hold at most 50 values of at most 500 characters.",
        ));
    }
    let link_path = match body
        .link_path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None => None,
        Some(value) if value.starts_with('/') && value.chars().count() <= MAX_LINK_CHARS => {
            Some(value.to_string())
        }
        Some(_) => {
            return Err(ApiError::validation(
                "linkPath must be an in-app path starting with '/' of at most 500 characters.",
            ));
        }
    };

    let requested_template_id = body
        .template_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    let (template_id, category, title, message_body, default_channels) = if let Some(template_id) =
        requested_template_id.as_deref()
    {
        if body.title.is_some() || body.body.is_some() || body.category.is_some() {
            return Err(ApiError::validation(
                        "title, body and category come from the template; omit them when templateId is given.",
                    ));
        }
        let template = load_template(&state, &center_id, template_id).await?;
        if !template.is_active {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "INVALID_STATE_TRANSITION",
                "This notification template is inactive.",
            ));
        }
        let title = render_template(&template.title_template, &variables);
        let message_body = render_template(&template.body_template, &variables);
        (
            Some(template.id),
            template.category,
            title,
            message_body,
            template.default_channels,
        )
    } else {
        let title = trimmed_required(
            body.title.as_deref().unwrap_or_default(),
            1,
            MAX_TITLE_CHARS,
            "title must be between 1 and 200 characters.",
        )?;
        let message_body = trimmed_required(
            body.body.as_deref().unwrap_or_default(),
            1,
            MAX_BODY_CHARS,
            "body must be between 1 and 4000 characters.",
        )?;
        (
            None,
            validate_category(body.category.as_deref())?,
            title,
            message_body,
            vec!["IN_APP".to_string()],
        )
    };
    if title.chars().count() > MAX_TITLE_CHARS || message_body.chars().count() > MAX_BODY_CHARS {
        return Err(ApiError::validation(
            "Rendered title or body exceeds the length limit; shorten the variables.",
        ));
    }
    let channels = validate_channels(body.channels.as_deref())?.unwrap_or(default_channels);

    verify_recipients(&state, &center_id, &caller, &roles, &recipient_ids).await?;
    let preferences = load_preferences(&state, &center_id, &category, &recipient_ids).await?;

    // Sender display name for the real-time event payload,
    // matching what the inbox list joins in.
    let sender_name: Option<String> =
        sqlx::query_scalar("SELECT full_name FROM users WHERE id = $1::uuid")
            .bind(caller.user_id())
            .fetch_optional(&state.pool)
            .await?;
    let mut inbox_count: i64 = 0;
    let mut queued_count: i64 = 0;
    let mut skipped_count: i64 = 0;
    let mut first_notification_id: Option<String> = None;
    // Inbox-visible deliveries, pushed over WebSocket after
    // the transaction commits (feature 98) so a rolled-back
    // send never announces a notification that does not exist.
    let mut realtime_events: Vec<(String, Notification)> = Vec::new();
    let mut tx = state.pool.begin().await?;
    for recipient_id in &recipient_ids {
        let preference = preferences
            .get(recipient_id)
            .cloned()
            .unwrap_or_else(|| default_preference(&category));
        let plan = delivery_plan(&channels, &preference);
        if plan.is_skipped() {
            skipped_count += 1;
            continue;
        }
        let inserted = sqlx::query(
            "INSERT INTO notifications \
                 (center_id, template_id, recipient_user_id, \
                  sender_user_id, category, title, body, \
                  link_path, inbox_visible, created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, \
                     $6, $7, $8, $9, $4::uuid, $4::uuid) \
             RETURNING id::text AS id, created_at::text AS created_at",
        )
        .bind(&center_id)
        .bind(template_id.as_deref())
        .bind(recipient_id)
        .bind(caller.user_id())
        .bind(&category)
        .bind(&title)
        .bind(&message_body)
        .bind(link_path.as_deref())
        .bind(plan.inbox_visible)
        .fetch_one(&mut *tx)
        .await?;
        let notification_id: String = inserted.try_get("id")?;
        if first_notification_id.is_none() {
            first_notification_id = Some(notification_id.clone());
        }
        if plan.inbox_visible {
            inbox_count += 1;
            realtime_events.push((
                recipient_id.clone(),
                Notification {
                    id: notification_id.clone(),
                    category: category.clone(),
                    title: title.clone(),
                    body: message_body.clone(),
                    link_path: link_path.clone(),
                    is_read: false,
                    read_at: None,
                    sender_name: sender_name.clone(),
                    created_at: inserted.try_get("created_at")?,
                },
            ));
        }
        for channel in &plan.queued_channels {
            sqlx::query(
                "INSERT INTO notification_outbox \
                     (center_id, notification_id, recipient_user_id, \
                      channel, created_by, updated_by) \
                 VALUES ($1::uuid, $2::uuid, $3::uuid, $4, \
                         $5::uuid, $5::uuid)",
            )
            .bind(&center_id)
            .bind(&notification_id)
            .bind(recipient_id)
            .bind(channel)
            .bind(caller.user_id())
            .execute(&mut *tx)
            .await?;
            queued_count += 1;
        }
    }
    if let Some(notification_id) = &first_notification_id {
        audit_tx(
            &mut tx,
            &center_id,
            caller.user_id(),
            "notification.sent",
            "notification",
            notification_id,
        )
        .await?;
    }
    tx.commit().await?;
    for (recipient_id, notification) in &realtime_events {
        state.realtime.publish(
            Some(&center_id),
            recipient_id,
            &realtime::notification_created_event(notification),
        );
    }
    Ok((
        StatusCode::CREATED,
        Envelope::ok(SendNotificationResult {
            category,
            title,
            recipient_count: i64::try_from(recipient_ids.len()).unwrap_or(0),
            inbox_count,
            queued_count,
            skipped_count,
        }),
    ))
}

// ---------------------------------------------------------------------
// Endpoints: own inbox and preferences
// ---------------------------------------------------------------------

const NOTIFICATION_COLUMNS: &str = "n.id::text AS id, n.category, n.title, n.body, \
     n.link_path, (n.read_at IS NOT NULL) AS is_read, \
     n.read_at::text AS read_at, su.full_name AS sender_name, \
     n.created_at::text AS created_at";

fn notification_from_row(row: &sqlx::postgres::PgRow) -> Result<Notification, ApiError> {
    Ok(Notification {
        id: row.try_get("id")?,
        category: row.try_get("category")?,
        title: row.try_get("title")?,
        body: row.try_get("body")?,
        link_path: row.try_get("link_path")?,
        is_read: row.try_get("is_read")?,
        read_at: row.try_get("read_at")?,
        sender_name: row.try_get("sender_name")?,
        created_at: row.try_get("created_at")?,
    })
}

/// `GET /api/v1/notifications` — the caller's inbox.
#[utoipa::path(
    get,
    path = "/api/v1/notifications",
    tag = "notifications",
    description = "The caller's own in-app inbox, newest first, paginated page/perPage (default 20, max 100), filtered by unreadOnly and category. Only notifications delivered to the caller are ever returned; a center-less PLATFORM_ADMIN reads its platform inbox (backup overdue alerts) the same way. Requires permission notifications:read.",
    params(ListNotificationsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of own notifications", body = Envelope<Vec<Notification>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_notifications(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListNotificationsQuery>,
) -> Result<Json<Envelope<Vec<Notification>>>, ApiError> {
    let (caller, center_id) = require_own_notifications(&state, &headers).await?;
    let category = match query.category.as_deref() {
        None => None,
        Some(raw) => Some(validate_category(Some(raw))?),
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "n.center_id IS NOT DISTINCT FROM $1::uuid \
         AND n.recipient_user_id = $2::uuid \
         AND n.deleted_at IS NULL AND n.inbox_visible \
         AND ($3::boolean IS NOT TRUE OR n.read_at IS NULL) \
         AND ($4::text IS NULL OR n.category = $4)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM notifications n WHERE {scope}"
    )))
    .bind(center_id.as_deref())
    .bind(caller.user_id())
    .bind(query.unread_only)
    .bind(category.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {NOTIFICATION_COLUMNS} FROM notifications n \
         LEFT JOIN users su ON su.id = n.sender_user_id \
         WHERE {scope} \
         ORDER BY n.created_at DESC, n.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(center_id.as_deref())
    .bind(caller.user_id())
    .bind(query.unread_only)
    .bind(category.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut notifications = Vec::with_capacity(rows.len());
    for row in &rows {
        notifications.push(notification_from_row(row)?);
    }
    Ok(Envelope::paged(
        notifications,
        page_meta(page, per_page, total),
    ))
}

/// `PUT /api/v1/notifications/{id}/read` — mark one read.
#[utoipa::path(
    put,
    path = "/api/v1/notifications/{id}/read",
    tag = "notifications",
    description = "Mark one of the caller's own inbox notifications as read (idempotent: an already-read notification keeps its first read time). Another user's notification answers NOTIFICATION_NOT_FOUND. Requires permission notifications:read.",
    params(("id" = String, Path, description = "Notification id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The notification, now read", body = Envelope<Notification>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn mark_notification_read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(notification_id): Path<String>,
) -> Result<Json<Envelope<Notification>>, ApiError> {
    let (caller, center_id) = require_own_notifications(&state, &headers).await?;
    if uuid::Uuid::parse_str(&notification_id).is_err() {
        return Err(notification_not_found());
    }
    let updated = sqlx::query(
        "UPDATE notifications \
         SET read_at = COALESCE(read_at, now()), \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id IS NOT DISTINCT FROM $2::uuid \
           AND recipient_user_id = $3::uuid \
           AND deleted_at IS NULL AND inbox_visible",
    )
    .bind(&notification_id)
    .bind(center_id.as_deref())
    .bind(caller.user_id())
    .execute(&state.pool)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(notification_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {NOTIFICATION_COLUMNS} FROM notifications n \
         LEFT JOIN users su ON su.id = n.sender_user_id \
         WHERE n.id = $1::uuid AND n.center_id IS NOT DISTINCT FROM $2::uuid \
           AND n.recipient_user_id = $3::uuid \
           AND n.deleted_at IS NULL AND n.inbox_visible"
    )))
    .bind(&notification_id)
    .bind(center_id.as_deref())
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => {
            let notification = notification_from_row(&row)?;
            state.realtime.publish(
                center_id.as_deref(),
                caller.user_id(),
                &realtime::notification_read_event(&notification.id),
            );
            Ok(Envelope::ok(notification))
        }
        None => Err(notification_not_found()),
    }
}

/// `PUT /api/v1/notifications/read-all` — mark all read.
#[utoipa::path(
    put,
    path = "/api/v1/notifications/read-all",
    tag = "notifications",
    description = "Mark every unread notification in the caller's own inbox as read and answer how many were marked. Requires permission notifications:read.",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Marked count in data.markedCount", body = Envelope<serde_json::Value>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn mark_all_notifications_read(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<serde_json::Value>>, ApiError> {
    let (caller, center_id) = require_own_notifications(&state, &headers).await?;
    let updated = sqlx::query(
        "UPDATE notifications \
         SET read_at = now(), updated_at = now(), \
             updated_by = $2::uuid \
         WHERE center_id IS NOT DISTINCT FROM $1::uuid \
           AND recipient_user_id = $2::uuid \
           AND deleted_at IS NULL AND inbox_visible \
           AND read_at IS NULL",
    )
    .bind(center_id.as_deref())
    .bind(caller.user_id())
    .execute(&state.pool)
    .await?;
    let marked_count = i64::try_from(updated.rows_affected()).unwrap_or(0);
    if marked_count > 0 {
        state.realtime.publish(
            center_id.as_deref(),
            caller.user_id(),
            &realtime::notification_read_all_event(marked_count),
        );
    }
    Ok(Envelope::ok(serde_json::json!({
        "markedCount": marked_count,
    })))
}

/// `GET /api/v1/notifications/preferences` — own switches.
#[utoipa::path(
    get,
    path = "/api/v1/notifications/preferences",
    tag = "notifications",
    description = "The caller's channel preferences for every category, with documented defaults filled in where the caller never saved (in-app/email/Zalo/push on, SMS off). Requires permission notifications:read.",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One preference row per category", body = Envelope<Vec<NotificationPreference>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_notification_preferences(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<Vec<NotificationPreference>>>, ApiError> {
    let (caller, center_id) = require_own_notifications(&state, &headers).await?;
    Ok(Envelope::ok(
        own_preferences(&state, center_id.as_deref(), caller.user_id()).await?,
    ))
}

async fn own_preferences(
    state: &AppState,
    center_id: Option<&str>,
    user_id: &str,
) -> Result<Vec<NotificationPreference>, ApiError> {
    let rows = sqlx::query(
        "SELECT category, in_app_enabled, email_enabled, \
                zalo_enabled, sms_enabled, push_enabled \
         FROM notification_preferences \
         WHERE center_id IS NOT DISTINCT FROM $1::uuid AND user_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(user_id)
    .fetch_all(&state.pool)
    .await?;
    let mut saved: HashMap<String, NotificationPreference> = HashMap::new();
    for row in &rows {
        let category: String = row.try_get("category")?;
        saved.insert(
            category.clone(),
            NotificationPreference {
                category,
                in_app_enabled: row.try_get("in_app_enabled")?,
                email_enabled: row.try_get("email_enabled")?,
                zalo_enabled: row.try_get("zalo_enabled")?,
                sms_enabled: row.try_get("sms_enabled")?,
                push_enabled: row.try_get("push_enabled")?,
            },
        );
    }
    Ok(CATEGORIES
        .iter()
        .map(|category| {
            saved
                .get(*category)
                .cloned()
                .unwrap_or_else(|| default_preference(category))
        })
        .collect())
}

/// `PUT /api/v1/notifications/preferences` — save switches.
#[utoipa::path(
    put,
    path = "/api/v1/notifications/preferences",
    tag = "notifications",
    description = "Save the caller's channel preferences for the listed categories (categories not listed keep their current or default values) and answer the full merged set. Preferences take effect from the next send; already queued outbox rows are not recalled. Requires permission notifications:read.",
    request_body = UpdatePreferencesRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One preference row per category", body = Envelope<Vec<NotificationPreference>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_notification_preferences(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<UpdatePreferencesRequest>,
) -> Result<Json<Envelope<Vec<NotificationPreference>>>, ApiError> {
    let (caller, center_id) = require_own_notifications(&state, &headers).await?;
    if body.preferences.is_empty() || body.preferences.len() > CATEGORIES.len() {
        return Err(ApiError::validation(
            "preferences must list between 1 and 6 categories.",
        ));
    }
    let mut seen: Vec<String> = Vec::new();
    for preference in &body.preferences {
        if !CATEGORIES.contains(&preference.category.as_str()) {
            return Err(ApiError::validation(
                "category must be GENERAL, SCHEDULE, ATTENDANCE, LEARNING, BILLING or SYSTEM.",
            ));
        }
        if seen.contains(&preference.category) {
            return Err(ApiError::validation(
                "preferences must not repeat a category.",
            ));
        }
        seen.push(preference.category.clone());
    }
    let mut tx = state.pool.begin().await?;
    for preference in &body.preferences {
        sqlx::query(
            "INSERT INTO notification_preferences \
                 (center_id, user_id, category, in_app_enabled, \
                  email_enabled, zalo_enabled, sms_enabled, \
                  push_enabled, created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $8, \
                     $2::uuid, $2::uuid) \
             ON CONFLICT (center_id, user_id, category) \
                 WHERE deleted_at IS NULL \
             DO UPDATE SET in_app_enabled = EXCLUDED.in_app_enabled, \
                 email_enabled = EXCLUDED.email_enabled, \
                 zalo_enabled = EXCLUDED.zalo_enabled, \
                 sms_enabled = EXCLUDED.sms_enabled, \
                 push_enabled = EXCLUDED.push_enabled, \
                 updated_at = now(), updated_by = EXCLUDED.updated_by",
        )
        .bind(center_id.as_deref())
        .bind(caller.user_id())
        .bind(&preference.category)
        .bind(preference.in_app_enabled)
        .bind(preference.email_enabled)
        .bind(preference.zalo_enabled)
        .bind(preference.sms_enabled)
        .bind(preference.push_enabled)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Envelope::ok(
        own_preferences(&state, center_id.as_deref(), caller.user_id()).await?,
    ))
}

// ---------------------------------------------------------------------
// Endpoints: delivery outbox (staff inspection)
// ---------------------------------------------------------------------

const OUTBOX_COLUMNS: &str = "o.id::text AS id, \
     o.notification_id::text AS notification_id, \
     o.recipient_user_id::text AS recipient_user_id, \
     ru.full_name AS recipient_name, o.channel, o.status, \
     o.attempts, o.last_error, n.title, \
     o.created_at::text AS created_at, \
     o.sent_at::text AS sent_at";

fn outbox_from_row(row: &sqlx::postgres::PgRow) -> Result<NotificationOutboxEntry, ApiError> {
    Ok(NotificationOutboxEntry {
        id: row.try_get("id")?,
        notification_id: row.try_get("notification_id")?,
        recipient_user_id: row.try_get("recipient_user_id")?,
        recipient_name: row.try_get("recipient_name")?,
        channel: row.try_get("channel")?,
        status: row.try_get("status")?,
        attempts: row.try_get("attempts")?,
        last_error: row.try_get("last_error")?,
        title: row.try_get("title")?,
        created_at: row.try_get("created_at")?,
        sent_at: row.try_get("sent_at")?,
    })
}

/// `GET /api/v1/notifications/outbox` — queued deliveries.
#[utoipa::path(
    get,
    path = "/api/v1/notifications/outbox",
    tag = "notifications",
    description = "External deliveries queued for the caller's center, newest first, paginated page/perPage (default 20, max 100), filtered by status (QUEUED/SENDING/SENT/FAILED) and channel (EMAIL/ZALO/SMS/PUSH). Provider workers that drain this queue land in a later phase-9 slice, so rows stay QUEUED until then. Requires permission notifications:send (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(ListOutboxQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of outbox entries", body = Envelope<Vec<NotificationOutboxEntry>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_notification_outbox(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListOutboxQuery>,
) -> Result<Json<Envelope<Vec<NotificationOutboxEntry>>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_notifications(&state, &headers, "notifications:send", &STAFF_SEND_ROLES).await?;
    if let Some(status) = query.status.as_deref() {
        if !OUTBOX_STATUSES.contains(&status) {
            return Err(ApiError::validation(
                "status must be QUEUED, SENDING, SENT or FAILED.",
            ));
        }
    }
    if let Some(channel) = query.channel.as_deref() {
        if !EXTERNAL_CHANNELS.contains(&channel) {
            return Err(ApiError::validation(
                "channel must be EMAIL, ZALO, SMS or PUSH.",
            ));
        }
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "o.center_id = $1::uuid AND o.deleted_at IS NULL \
         AND ($2::text IS NULL OR o.status = $2) \
         AND ($3::text IS NULL OR o.channel = $3)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM notification_outbox o WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(query.channel.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {OUTBOX_COLUMNS} FROM notification_outbox o \
         JOIN notifications n ON n.id = o.notification_id \
         JOIN users ru ON ru.id = o.recipient_user_id \
         WHERE {scope} \
         ORDER BY o.created_at DESC, o.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(query.channel.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in &rows {
        entries.push(outbox_from_row(row)?);
    }
    Ok(Envelope::paged(entries, page_meta(page, per_page, total)))
}

/// `PUT /api/v1/notifications/outbox/{id}/retry` — re-queue.
#[utoipa::path(
    put,
    path = "/api/v1/notifications/outbox/{id}/retry",
    tag = "notifications",
    description = "Re-queue one FAILED (or already QUEUED) external delivery for the provider workers, clearing its last error. A SENT or SENDING entry answers 422 INVALID_STATE_TRANSITION so a delivered message is never sent twice by hand. Requires permission notifications:send (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "Outbox entry id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The re-queued entry", body = Envelope<NotificationOutboxEntry>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn retry_notification_outbox(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(outbox_id): Path<String>,
) -> Result<Json<Envelope<NotificationOutboxEntry>>, ApiError> {
    let (caller, center_id, _roles) =
        require_notifications(&state, &headers, "notifications:send", &STAFF_SEND_ROLES).await?;
    if uuid::Uuid::parse_str(&outbox_id).is_err() {
        return Err(outbox_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let current = sqlx::query(
        "SELECT status FROM notification_outbox \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&outbox_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(current) = current else {
        return Err(outbox_not_found());
    };
    let status: String = current.try_get("status")?;
    if status != "FAILED" && status != "QUEUED" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Only a failed or queued delivery can be re-queued.",
        ));
    }
    sqlx::query(
        "UPDATE notification_outbox \
         SET status = 'QUEUED', last_error = NULL, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&outbox_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "notification_outbox.requeued",
        "notification_outbox",
        &outbox_id,
    )
    .await?;
    tx.commit().await?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {OUTBOX_COLUMNS} FROM notification_outbox o \
         JOIN notifications n ON n.id = o.notification_id \
         JOIN users ru ON ru.id = o.recipient_user_id \
         WHERE o.id = $1::uuid AND o.center_id = $2::uuid \
           AND o.deleted_at IS NULL"
    )))
    .bind(&outbox_id)
    .bind(&center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => Ok(Envelope::ok(outbox_from_row(&row)?)),
        None => Err(outbox_not_found()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variables(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn renders_known_placeholders_and_keeps_unknown_visible() {
        let rendered = render_template(
            "Xin chào {{ studentName }}, lớp {{classCode}} nghỉ {{missing}}.",
            &variables(&[("studentName", "An"), ("classCode", "WEB01")]),
        );
        assert_eq!(rendered, "Xin chào An, lớp WEB01 nghỉ {{missing}}.");
    }

    #[test]
    fn renders_repeated_and_unclosed_placeholders_safely() {
        assert_eq!(
            render_template("{{a}}-{{a}}-{{", &variables(&[("a", "x")])),
            "x-x-{{"
        );
        assert_eq!(render_template("không biến", &variables(&[])), "không biến");
    }

    #[test]
    fn channels_normalize_dedupe_and_reject_unknown() {
        let channels = validate_channels(Some(&[
            "zalo".to_string(),
            "IN_APP".to_string(),
            "ZALO".to_string(),
        ]))
        .expect("valid channels")
        .expect("some channels");
        assert_eq!(channels, vec!["IN_APP", "ZALO"]);
        assert!(validate_channels(Some(&["FAX".to_string()])).is_err());
        assert!(validate_channels(Some(&[])).is_err());
        assert_eq!(validate_channels(None).expect("none ok"), None);
    }

    #[test]
    fn delivery_plan_respects_preferences_and_defaults() {
        let channels = vec!["IN_APP".to_string(), "EMAIL".to_string(), "SMS".to_string()];
        // Defaults: SMS is opt-in, so it is not queued.
        let plan = delivery_plan(&channels, &default_preference("GENERAL"));
        assert!(plan.inbox_visible);
        assert_eq!(plan.queued_channels, vec!["EMAIL"]);
        assert!(!plan.is_skipped());

        // Everything off: recipient is skipped, not dropped.
        let muted = NotificationPreference {
            category: "GENERAL".to_string(),
            in_app_enabled: false,
            email_enabled: false,
            zalo_enabled: false,
            sms_enabled: false,
            push_enabled: false,
        };
        assert!(delivery_plan(&channels, &muted).is_skipped());

        // In-app off but email on: hidden inbox parent row
        // plus one queued delivery.
        let email_only = NotificationPreference {
            in_app_enabled: false,
            ..default_preference("GENERAL")
        };
        let plan = delivery_plan(&channels, &email_only);
        assert!(!plan.inbox_visible);
        assert_eq!(plan.queued_channels, vec!["EMAIL"]);
        assert!(!plan.is_skipped());
    }

    #[test]
    fn template_terms_validate_code_category_and_channels() {
        let request = NotificationTemplateRequest {
            code: Some(" lich-hoc ".to_string()),
            name: "Nhắc lịch học".to_string(),
            category: Some("SCHEDULE".to_string()),
            title_template: "Nhắc lịch {{classCode}}".to_string(),
            body_template: "Buổi học bắt đầu lúc {{startTime}}.".to_string(),
            default_channels: Some(vec!["IN_APP".to_string(), "ZALO".to_string()]),
            is_active: None,
        };
        let terms = validate_template_terms(&request, None).expect("valid terms");
        assert_eq!(terms.code, "LICH-HOC");
        assert_eq!(terms.category, "SCHEDULE");
        assert!(terms.is_active);
        // Code is immutable on update.
        assert!(validate_template_terms(&request, Some("OTHER")).is_err());
        let bad_category = NotificationTemplateRequest {
            category: Some("MARKETING".to_string()),
            ..NotificationTemplateRequest {
                code: Some("LICH-HOC".to_string()),
                name: "Nhắc lịch học".to_string(),
                category: None,
                title_template: "x".to_string(),
                body_template: "y".to_string(),
                default_channels: None,
                is_active: None,
            }
        };
        assert!(validate_template_terms(&bad_category, None).is_err());
    }

    #[test]
    fn own_inbox_scope_admits_tenant_roles_and_platform_operator_only() {
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        // Tenant account with a tenant role: own center inbox.
        assert!(own_inbox_allowed(Some("c1"), &roles(&["STUDENT"])));
        assert!(own_inbox_allowed(Some("c1"), &roles(&["SUPER_ADMIN"])));
        // Center-less platform operator: platform inbox.
        assert!(own_inbox_allowed(None, &roles(&["PLATFORM_ADMIN"])));
        // Center-less non-platform account stays denied, and
        // a platform role inside a center does not open the
        // tenant inbox either.
        assert!(!own_inbox_allowed(None, &roles(&["SUPER_ADMIN"])));
        assert!(!own_inbox_allowed(None, &roles(&[])));
        assert!(!own_inbox_allowed(Some("c1"), &roles(&["PLATFORM_ADMIN"])));
    }
}
