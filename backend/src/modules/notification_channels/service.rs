//! Service layer for the notification
//! channel configuration, routing and
//! internal test registry (feature 35):
//! per-center Zalo OA / SMS / email channel
//! configurations, routing rules by
//! notification category and internal dry-run
//! tests evaluated against the existing
//! outbox. Handlers authenticate and check
//! the permission; this layer re-checks the
//! matrix role from the caller's roles, so a
//! custom role holding a permission alone
//! reaches nothing.
//!
//! Boundary: the registry calls no provider,
//! sends nothing externally and asserts no
//! provider. Only a configuration reference
//! name (environment variable or vault key
//! name) is stored, never a token, password
//! or secret value. Templates, inbox,
//! preferences, the outbox queue, triggers,
//! the scheduler and realtime push stay in
//! the `notifications` module; a test run
//! reads one queued outbox row (or a stated
//! category) and records whether this channel
//! could take it -- readiness, enabled route,
//! quiet hours and configured limits --
//! without changing the outbox or consuming
//! quota.
//!
//! Assumptions pending the owner's word: the
//! three channel kinds, the draft / `ready` /
//! disabled lifecycle, the reference-name
//! pattern, quiet hours evaluated in
//! `Asia/Ho_Chi_Minh`, routing by category with
//! priority, the limit model and the roles.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::notification_channels::repository::{
    self, ChannelFields, ChannelRow, RouteFields, RouteRow, SummaryRow, TestRunFields, TestRunRow,
};

pub const CHANNEL_KINDS: [&str; 3] = ["zalo_oa", "sms", "email"];
pub const CHANNEL_STATUSES: [&str; 3] = ["draft", "ready", "disabled"];
pub const CATEGORIES: [&str; 6] = [
    "GENERAL",
    "SCHEDULE",
    "ATTENDANCE",
    "LEARNING",
    "BILLING",
    "SYSTEM",
];
pub const TEST_OUTCOMES: [&str; 2] = ["passed", "blocked"];

/// Roles that may read the registry.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage channels and routes
/// and run internal tests.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

/// Authenticated caller with matrix roles, built
/// by the handler after the permission check.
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

fn channel_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOTIFICATION_CHANNEL_NOT_FOUND",
        "The requested notification channel does not exist.",
    )
}

fn route_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOTIFICATION_CHANNEL_ROUTE_NOT_FOUND",
        "The requested notification channel route does not exist.",
    )
}

fn test_run_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOTIFICATION_CHANNEL_TEST_RUN_NOT_FOUND",
        "The requested notification channel test run does not exist.",
    )
}

fn outbox_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOTIFICATION_OUTBOX_NOT_FOUND",
        "Notification outbox entry was not found.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "NOTIFICATION_CHANNEL_INVALID_TRANSITION",
        "The notification channel cannot move to that state from its current state.",
    )
}

fn code_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "NOTIFICATION_CHANNEL_CODE_ALREADY_EXISTS",
        "Another notification channel of this center already uses that code.",
    )
}

fn route_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "NOTIFICATION_CHANNEL_ROUTE_ALREADY_EXISTS",
        "Another route already maps that category to this channel.",
    )
}

fn route_priority_taken() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "NOTIFICATION_CHANNEL_ROUTE_PRIORITY_ALREADY_EXISTS",
        "Another route already holds that priority for the category and channel kind.",
    )
}

fn channel_not_ready() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "NOTIFICATION_CHANNEL_NOT_READY",
        "State the sender label and the configuration reference name before activating the channel.",
    )
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

/// One channel configuration stated by staff.
/// `config_reference` is the *name* of an
/// environment variable or vault key; a secret
/// value must never be stated here and the
/// reference pattern rejects anything that
/// does not look like a name.
pub struct ChannelInput {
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

/// One routing rule stated by staff.
pub struct RouteInput {
    pub channel_config_id: String,
    pub category: Option<String>,
    pub priority: Option<i32>,
    pub is_enabled: Option<bool>,
}

/// One internal dry-run test: evaluate this
/// channel for a stated category, or for one
/// queued outbox row whose category is read
/// from its parent notification.
pub struct TestInput {
    pub category: Option<String>,
    pub outbox_id: Option<String>,
}

// ---------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------

fn clean_label(value: &str, max: usize, message: &'static str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if cleaned.is_empty() || cleaned.chars().count() > max {
        return Err(ApiError::validation(message));
    }
    Ok(cleaned)
}

fn clean_optional(
    value: Option<String>,
    max: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if cleaned.is_empty() {
                Ok(None)
            } else if cleaned.chars().count() > max {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(cleaned))
            }
        }
    }
}

fn clean_choice(
    value: Option<String>,
    allowed: &[&str],
    default: &str,
    message: &'static str,
) -> Result<String, ApiError> {
    match value {
        None => Ok(default.to_string()),
        Some(raw) => clean_required_choice(&raw, allowed, message),
    }
}

fn clean_required_choice(
    value: &str,
    allowed: &[&str],
    message: &'static str,
) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if allowed.contains(&cleaned.as_str()) {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(message))
    }
}

fn parse_id(value: &str) -> Result<String, ApiError> {
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation("The id must be a UUID."))
    }
}

/// Channel codes are stable registry slugs:
/// lowercase letters, digits, underscores and
/// dashes, starting with a letter or digit.
pub fn clean_code(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_ascii_lowercase();
    let valid = (2..=80).contains(&cleaned.chars().count())
        && cleaned
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
        && cleaned
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric());
    if valid {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "code must be 2-80 lowercase letters, digits, underscores or dashes.",
        ))
    }
}

/// A configuration reference is a *name* --
/// an environment variable or vault key name
/// in uppercase snake case -- never a secret
/// value. The pattern rejects tokens,
/// passwords and URLs by shape.
pub fn clean_config_reference(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    let valid = (3..=80).contains(&cleaned.chars().count())
        && cleaned
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
        && cleaned
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_uppercase());
    if valid {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "configReference must be the uppercase name of an environment variable or vault key (for example ZALO_OA_CREDENTIALS), never a secret value.",
        ))
    }
}

/// Minutes since midnight for an `HH:MM`
/// wall-clock time, when the shape is real.
pub fn parse_hhmm(value: &str) -> Option<i32> {
    let bytes = value.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return None;
    }
    let hour: i32 = value[0..2].parse().ok()?;
    let minute: i32 = value[3..5].parse().ok()?;
    if (0..=23).contains(&hour) && (0..=59).contains(&minute) {
        Some(hour * 60 + minute)
    } else {
        None
    }
}

/// Whether `now` (`HH:MM`) falls inside the
/// quiet window. The window may wrap past
/// midnight (for example 22:00-06:00); the
/// start is inclusive and the end exclusive.
pub fn is_quiet_hours(start: &str, end: &str, now: &str) -> bool {
    let (Some(start), Some(end), Some(now)) = (parse_hhmm(start), parse_hhmm(end), parse_hhmm(now))
    else {
        return false;
    };
    if start < end {
        now >= start && now < end
    } else {
        now >= start || now < end
    }
}

/// The outbox channel value a configured kind
/// would drain. Push and in-app deliveries
/// are not part of this registry.
pub fn outbox_channel_for(kind: &str) -> &'static str {
    match kind {
        "zalo_oa" => "ZALO",
        "sms" => "SMS",
        _ => "EMAIL",
    }
}

fn clean_quiet_hours(
    start: Option<String>,
    end: Option<String>,
) -> Result<(Option<String>, Option<String>), ApiError> {
    let start = clean_optional(start, 5, "quietHoursStart must be an HH:MM time.")?;
    let end = clean_optional(end, 5, "quietHoursEnd must be an HH:MM time.")?;
    match (start, end) {
        (None, None) => Ok((None, None)),
        (Some(start), Some(end)) => {
            if parse_hhmm(&start).is_none() || parse_hhmm(&end).is_none() {
                return Err(ApiError::validation(
                    "quietHoursStart and quietHoursEnd must be real HH:MM times.",
                ));
            }
            if start == end {
                return Err(ApiError::validation(
                    "quietHoursStart and quietHoursEnd must differ.",
                ));
            }
            Ok((Some(start), Some(end)))
        }
        _ => Err(ApiError::validation(
            "quietHoursStart and quietHoursEnd must be stated together.",
        )),
    }
}

async fn validate_channel_fields(
    pool: &PgPool,
    caller: &Caller,
    input: ChannelInput,
    except_id: Option<&str>,
) -> Result<ChannelFields, ApiError> {
    let code = clean_code(&input.code)?;
    if repository::code_taken(pool, &caller.center_id, &code, except_id).await? {
        return Err(code_already_exists());
    }
    let config_reference = match clean_optional(
        input.config_reference,
        80,
        "configReference must be at most 80 characters.",
    )? {
        None => None,
        Some(raw) => Some(clean_config_reference(&raw)?),
    };
    let (quiet_hours_start, quiet_hours_end) =
        clean_quiet_hours(input.quiet_hours_start, input.quiet_hours_end)?;
    if let Some(limit) = input.daily_message_limit {
        if !(1..=1_000_000).contains(&limit) {
            return Err(ApiError::validation(
                "dailyMessageLimit must be between 1 and 1000000.",
            ));
        }
    }
    if let Some(limit) = input.per_minute_limit {
        if !(1..=100_000).contains(&limit) {
            return Err(ApiError::validation(
                "perMinuteLimit must be between 1 and 100000.",
            ));
        }
    }
    if let (Some(daily), Some(per_minute)) = (input.daily_message_limit, input.per_minute_limit) {
        if per_minute > daily {
            return Err(ApiError::validation(
                "perMinuteLimit must not exceed dailyMessageLimit.",
            ));
        }
    }
    Ok(ChannelFields {
        code,
        display_name: clean_label(
            &input.display_name,
            160,
            "displayName must be 1-160 characters.",
        )?,
        channel_kind: clean_required_choice(
            &input.channel_kind,
            &CHANNEL_KINDS,
            "channelKind must be zalo_oa, sms or email.",
        )?,
        sender_label: clean_optional(
            input.sender_label,
            160,
            "senderLabel must be at most 160 characters.",
        )?,
        config_reference,
        quiet_hours_start,
        quiet_hours_end,
        daily_message_limit: input.daily_message_limit,
        per_minute_limit: input.per_minute_limit,
        description: clean_optional(
            input.description,
            500,
            "description must be at most 500 characters.",
        )?,
    })
}

async fn validate_route_fields(
    pool: &PgPool,
    caller: &Caller,
    input: RouteInput,
    except_id: Option<&str>,
) -> Result<RouteFields, ApiError> {
    let channel_config_id = parse_id(&input.channel_config_id).map_err(|_| channel_not_found())?;
    let channel_kind = repository::channel_kind_of(pool, &caller.center_id, &channel_config_id)
        .await?
        .ok_or_else(channel_not_found)?;
    let category = clean_choice(
        input.category,
        &CATEGORIES,
        "GENERAL",
        "category must be GENERAL, SCHEDULE, ATTENDANCE, LEARNING, BILLING or SYSTEM.",
    )?;
    let priority = input.priority.unwrap_or(100);
    if !(1..=1000).contains(&priority) {
        return Err(ApiError::validation("priority must be between 1 and 1000."));
    }
    if repository::route_channel_taken(
        pool,
        &caller.center_id,
        &category,
        &channel_config_id,
        except_id,
    )
    .await?
    {
        return Err(route_already_exists());
    }
    if repository::route_priority_taken(
        pool,
        &caller.center_id,
        &category,
        &channel_kind,
        priority,
        except_id,
    )
    .await?
    {
        return Err(route_priority_taken());
    }
    Ok(RouteFields {
        channel_config_id,
        channel_kind,
        category,
        priority,
        is_enabled: input.is_enabled.unwrap_or(true),
    })
}

// ---------------------------------------------------------------------
// Channels
// ---------------------------------------------------------------------

pub async fn list_channels(
    pool: &PgPool,
    caller: &Caller,
    channel_kind: Option<&str>,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ChannelRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(channel_kind) = channel_kind {
        clean_required_choice(
            channel_kind,
            &CHANNEL_KINDS,
            "channelKind must be zalo_oa, sms or email.",
        )?;
    }
    if let Some(status) = status {
        clean_required_choice(
            status,
            &CHANNEL_STATUSES,
            "status must be draft, ready or disabled.",
        )?;
    }
    repository::list_channels(pool, &caller.center_id, channel_kind, status, limit, offset).await
}

pub async fn get_channel(
    pool: &PgPool,
    caller: &Caller,
    channel_id: &str,
) -> Result<ChannelRow, ApiError> {
    require_reader(caller)?;
    let channel_id = parse_id(channel_id).map_err(|_| channel_not_found())?;
    repository::get_channel(pool, &caller.center_id, &channel_id)
        .await?
        .ok_or_else(channel_not_found)
}

pub async fn create_channel(
    pool: &PgPool,
    caller: &Caller,
    input: ChannelInput,
) -> Result<ChannelRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_channel_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let channel_id =
        repository::insert_channel_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "notification_channels.channel_created",
        "notification_channel_config",
        &channel_id,
        serde_json::json!({
            "channelKind": fields.channel_kind,
            "status": "draft",
            "hasSenderLabel": fields.sender_label.is_some(),
            "hasConfigReference": fields.config_reference.is_some(),
            "hasQuietHours": fields.quiet_hours_start.is_some(),
            "hasDailyLimit": fields.daily_message_limit.is_some(),
            "hasPerMinuteLimit": fields.per_minute_limit.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_channel(pool, caller, &channel_id).await
}

/// Replaces one channel configuration. The
/// channel kind never changes (routes and
/// test history are bound to it), and a ready
/// channel must keep its sender label and
/// configuration reference.
pub async fn update_channel(
    pool: &PgPool,
    caller: &Caller,
    channel_id: &str,
    input: ChannelInput,
) -> Result<ChannelRow, ApiError> {
    require_manager(caller)?;
    let channel_id = parse_id(channel_id).map_err(|_| channel_not_found())?;
    let fields = validate_channel_fields(pool, caller, input, Some(&channel_id)).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_channel_tx(&mut tx, &caller.center_id, &channel_id)
        .await?
        .ok_or_else(channel_not_found)?;
    if fields.channel_kind != locked.channel_kind {
        return Err(ApiError::validation(
            "channelKind cannot change after the channel is created.",
        ));
    }
    if locked.status == "ready"
        && (fields.sender_label.is_none() || fields.config_reference.is_none())
    {
        return Err(channel_not_ready());
    }
    repository::update_channel_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &channel_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "notification_channels.channel_updated",
        "notification_channel_config",
        &channel_id,
        serde_json::json!({
            "channelKind": fields.channel_kind,
            "status": locked.status,
            "hasSenderLabel": fields.sender_label.is_some(),
            "hasConfigReference": fields.config_reference.is_some(),
            "hasQuietHours": fields.quiet_hours_start.is_some(),
            "hasDailyLimit": fields.daily_message_limit.is_some(),
            "hasPerMinuteLimit": fields.per_minute_limit.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_channel(pool, caller, &channel_id).await
}

/// Activates one draft or disabled channel:
/// it needs a sender label and a configuration
/// reference name. Activation calls no
/// provider and proves no credential; it only
/// marks the configuration ready to route to.
pub async fn activate_channel(
    pool: &PgPool,
    caller: &Caller,
    channel_id: &str,
) -> Result<ChannelRow, ApiError> {
    require_manager(caller)?;
    let channel_id = parse_id(channel_id).map_err(|_| channel_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_channel_tx(&mut tx, &caller.center_id, &channel_id)
        .await?
        .ok_or_else(channel_not_found)?;
    if locked.status == "ready" {
        return Err(invalid_transition());
    }
    if !locked.has_sender_label || !locked.has_config_reference {
        return Err(channel_not_ready());
    }
    repository::set_channel_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &channel_id,
        "ready",
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "notification_channels.channel_activated",
        "notification_channel_config",
        &channel_id,
        serde_json::json!({
            "channelKind": locked.channel_kind,
            "status": "ready",
        }),
    )
    .await?;
    tx.commit().await?;
    get_channel(pool, caller, &channel_id).await
}

/// Disables one ready channel. Its routes
/// stay registered but internal tests report
/// the channel as not ready until it is
/// activated again.
pub async fn disable_channel(
    pool: &PgPool,
    caller: &Caller,
    channel_id: &str,
) -> Result<ChannelRow, ApiError> {
    require_manager(caller)?;
    let channel_id = parse_id(channel_id).map_err(|_| channel_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_channel_tx(&mut tx, &caller.center_id, &channel_id)
        .await?
        .ok_or_else(channel_not_found)?;
    if locked.status != "ready" {
        return Err(invalid_transition());
    }
    repository::set_channel_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &channel_id,
        "disabled",
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "notification_channels.channel_disabled",
        "notification_channel_config",
        &channel_id,
        serde_json::json!({
            "channelKind": locked.channel_kind,
            "status": "disabled",
        }),
    )
    .await?;
    tx.commit().await?;
    get_channel(pool, caller, &channel_id).await
}

/// Soft-deletes one draft or disabled channel
/// together with its routing rules; test runs
/// stay as history. A ready channel must be
/// disabled first.
pub async fn delete_channel(
    pool: &PgPool,
    caller: &Caller,
    channel_id: &str,
) -> Result<ChannelRow, ApiError> {
    require_manager(caller)?;
    let channel_id = parse_id(channel_id).map_err(|_| channel_not_found())?;
    let channel = get_channel(pool, caller, &channel_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_channel_tx(&mut tx, &caller.center_id, &channel_id)
        .await?
        .ok_or_else(channel_not_found)?;
    if locked.status == "ready" {
        return Err(invalid_transition());
    }
    let routes_closed =
        repository::delete_channel_tx(&mut tx, &caller.center_id, &caller.user_id, &channel_id)
            .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "notification_channels.channel_deleted",
        "notification_channel_config",
        &channel_id,
        serde_json::json!({
            "channelKind": locked.channel_kind,
            "status": locked.status,
            "routesClosed": routes_closed,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(channel)
}

// ---------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------

pub async fn list_routes(
    pool: &PgPool,
    caller: &Caller,
    category: Option<&str>,
    channel_kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RouteRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(category) = category {
        clean_required_choice(
            category,
            &CATEGORIES,
            "category must be GENERAL, SCHEDULE, ATTENDANCE, LEARNING, BILLING or SYSTEM.",
        )?;
    }
    if let Some(channel_kind) = channel_kind {
        clean_required_choice(
            channel_kind,
            &CHANNEL_KINDS,
            "channelKind must be zalo_oa, sms or email.",
        )?;
    }
    repository::list_routes(
        pool,
        &caller.center_id,
        category,
        channel_kind,
        limit,
        offset,
    )
    .await
}

pub async fn create_route(
    pool: &PgPool,
    caller: &Caller,
    input: RouteInput,
) -> Result<RouteRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_route_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let route_id =
        repository::insert_route_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "notification_channels.route_created",
        "notification_channel_route",
        &route_id,
        serde_json::json!({
            "channelKind": fields.channel_kind,
            "category": fields.category,
            "priority": fields.priority,
            "isEnabled": fields.is_enabled,
        }),
    )
    .await?;
    tx.commit().await?;
    repository::get_route(pool, &caller.center_id, &route_id)
        .await?
        .ok_or_else(route_not_found)
}

pub async fn update_route(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
    input: RouteInput,
) -> Result<RouteRow, ApiError> {
    require_manager(caller)?;
    let route_id = parse_id(route_id).map_err(|_| route_not_found())?;
    repository::get_route(pool, &caller.center_id, &route_id)
        .await?
        .ok_or_else(route_not_found)?;
    let fields = validate_route_fields(pool, caller, input, Some(&route_id)).await?;
    let mut tx = pool.begin().await?;
    repository::update_route_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &route_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "notification_channels.route_updated",
        "notification_channel_route",
        &route_id,
        serde_json::json!({
            "channelKind": fields.channel_kind,
            "category": fields.category,
            "priority": fields.priority,
            "isEnabled": fields.is_enabled,
        }),
    )
    .await?;
    tx.commit().await?;
    repository::get_route(pool, &caller.center_id, &route_id)
        .await?
        .ok_or_else(route_not_found)
}

pub async fn delete_route(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
) -> Result<RouteRow, ApiError> {
    require_manager(caller)?;
    let route_id = parse_id(route_id).map_err(|_| route_not_found())?;
    let route = repository::get_route(pool, &caller.center_id, &route_id)
        .await?
        .ok_or_else(route_not_found)?;
    let mut tx = pool.begin().await?;
    repository::delete_route_tx(&mut tx, &caller.center_id, &caller.user_id, &route_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "notification_channels.route_deleted",
        "notification_channel_route",
        &route_id,
        serde_json::json!({
            "channelKind": route.channel_kind,
            "category": route.category,
            "priority": route.priority,
            "isEnabled": route.is_enabled,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(route)
}

// ---------------------------------------------------------------------
// Internal test runs
// ---------------------------------------------------------------------

/// Runs one internal dry-run test of a
/// channel. Nothing is sent, no provider is
/// called, the outbox row (when stated) is
/// left untouched and no quota is consumed;
/// the recorded outcome is `passed` only when
/// the channel is ready, an enabled route maps
/// the category to it, quiet hours are not
/// active and the configured limits are not
/// already reached by today's outbox volume.
pub async fn run_channel_test(
    pool: &PgPool,
    caller: &Caller,
    channel_id: &str,
    input: TestInput,
) -> Result<TestRunRow, ApiError> {
    require_manager(caller)?;
    let channel_id = parse_id(channel_id).map_err(|_| channel_not_found())?;
    let stated_category = match input.category {
        None => None,
        Some(raw) => Some(clean_required_choice(
            &raw,
            &CATEGORIES,
            "category must be GENERAL, SCHEDULE, ATTENDANCE, LEARNING, BILLING or SYSTEM.",
        )?),
    };
    let outbox_id = match input.outbox_id {
        None => None,
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if cleaned.is_empty() {
                None
            } else {
                Some(parse_id(&cleaned).map_err(|_| outbox_not_found())?)
            }
        }
    };
    if stated_category.is_none() && outbox_id.is_none() {
        return Err(ApiError::validation(
            "State a category or an outboxId to test the channel against.",
        ));
    }

    let mut tx = pool.begin().await?;
    let locked = repository::lock_channel_tx(&mut tx, &caller.center_id, &channel_id)
        .await?
        .ok_or_else(channel_not_found)?;

    let mut reasons: Vec<String> = Vec::new();
    if locked.status != "ready" {
        reasons.push("channel_not_ready".to_string());
    }

    let mut category = stated_category.unwrap_or_else(|| "GENERAL".to_string());
    if let Some(outbox_id) = &outbox_id {
        let facts = repository::outbox_facts_tx(&mut tx, &caller.center_id, outbox_id)
            .await?
            .ok_or_else(outbox_not_found)?;
        category = facts.category;
        if facts.channel != outbox_channel_for(&locked.channel_kind) {
            reasons.push("outbox_channel_mismatch".to_string());
        }
        if facts.status != "QUEUED" {
            reasons.push("outbox_not_queued".to_string());
        }
    }

    if !repository::enabled_route_exists_tx(&mut tx, &caller.center_id, &category, &channel_id)
        .await?
    {
        reasons.push("route_missing_or_disabled".to_string());
    }

    let volume = repository::outbox_volume_tx(
        &mut tx,
        &caller.center_id,
        outbox_channel_for(&locked.channel_kind),
    )
    .await?;
    let quiet_hours_active = match (&locked.quiet_hours_start, &locked.quiet_hours_end) {
        (Some(start), Some(end)) => is_quiet_hours(start, end, &volume.local_time),
        _ => false,
    };
    if quiet_hours_active {
        reasons.push("quiet_hours_active".to_string());
    }
    if let Some(limit) = locked.daily_message_limit {
        if volume.daily_count >= i64::from(limit) {
            reasons.push("daily_limit_reached".to_string());
        }
    }
    if let Some(limit) = locked.per_minute_limit {
        if volume.per_minute_count >= i64::from(limit) {
            reasons.push("per_minute_limit_reached".to_string());
        }
    }

    let outcome = if reasons.is_empty() {
        "passed"
    } else {
        "blocked"
    }
    .to_string();
    let fields = TestRunFields {
        channel_config_id: channel_id.clone(),
        channel_kind: locked.channel_kind.clone(),
        outbox_id: outbox_id.clone(),
        category: category.clone(),
        outcome: outcome.clone(),
        reason_codes: reasons.clone(),
        quiet_hours_active,
        daily_outbox_count: i32::try_from(volume.daily_count).unwrap_or(i32::MAX),
        per_minute_outbox_count: i32::try_from(volume.per_minute_count).unwrap_or(i32::MAX),
    };
    let test_run_id =
        repository::insert_test_run_tx(&mut tx, &caller.center_id, &caller.user_id, &fields)
            .await?;
    repository::stamp_last_test_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &channel_id,
        &outcome,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "notification_channels.channel_tested",
        "notification_channel_test_run",
        &test_run_id,
        serde_json::json!({
            "channelKind": locked.channel_kind,
            "category": category,
            "outcome": outcome,
            "reasonCount": reasons.len(),
            "hasOutbox": outbox_id.is_some(),
            "quietHoursActive": quiet_hours_active,
        }),
    )
    .await?;
    tx.commit().await?;
    get_test_run(pool, caller, &test_run_id).await
}

pub async fn list_channel_test_runs(
    pool: &PgPool,
    caller: &Caller,
    channel_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<TestRunRow>, i64), ApiError> {
    require_reader(caller)?;
    let channel = get_channel(pool, caller, channel_id).await?;
    repository::list_test_runs(
        pool,
        &caller.center_id,
        Some(&channel.id),
        None,
        limit,
        offset,
    )
    .await
}

pub async fn list_test_runs(
    pool: &PgPool,
    caller: &Caller,
    outcome: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<TestRunRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(outcome) = outcome {
        clean_required_choice(
            outcome,
            &TEST_OUTCOMES,
            "outcome must be passed or blocked.",
        )?;
    }
    repository::list_test_runs(pool, &caller.center_id, None, outcome, limit, offset).await
}

pub async fn get_test_run(
    pool: &PgPool,
    caller: &Caller,
    test_run_id: &str,
) -> Result<TestRunRow, ApiError> {
    require_reader(caller)?;
    let test_run_id = parse_id(test_run_id).map_err(|_| test_run_not_found())?;
    repository::get_test_run(pool, &caller.center_id, &test_run_id)
        .await?
        .ok_or_else(test_run_not_found)
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_validation() {
        assert_eq!(clean_code(" Zalo-OA-Chinh ").unwrap(), "zalo-oa-chinh");
        assert_eq!(clean_code("sms_brand_1").unwrap(), "sms_brand_1");
        assert!(clean_code("-leading").is_err());
        assert!(clean_code("có dấu").is_err());
        assert!(clean_code("x").is_err());
        assert!(clean_code("has space").is_err());
    }

    #[test]
    fn config_reference_is_a_name_never_a_secret() {
        assert_eq!(
            clean_config_reference(" ZALO_OA_CREDENTIALS ").unwrap(),
            "ZALO_OA_CREDENTIALS"
        );
        assert_eq!(
            clean_config_reference("SMTP_ACCOUNT_1").unwrap(),
            "SMTP_ACCOUNT_1"
        );
        // Secret-shaped values are rejected by shape.
        assert!(clean_config_reference("sk-live-abc123").is_err());
        assert!(clean_config_reference("p@ssw0rd!").is_err());
        assert!(clean_config_reference("https://example.com/hook").is_err());
        assert!(clean_config_reference("lowercase_name").is_err());
        assert!(clean_config_reference("AB").is_err());
        assert!(clean_config_reference("1ABC").is_err());
    }

    #[test]
    fn quiet_hours_windows() {
        // Same-day window, start inclusive, end
        // exclusive.
        assert!(is_quiet_hours("12:00", "13:30", "12:00"));
        assert!(is_quiet_hours("12:00", "13:30", "13:29"));
        assert!(!is_quiet_hours("12:00", "13:30", "13:30"));
        assert!(!is_quiet_hours("12:00", "13:30", "11:59"));
        // Overnight window wraps past midnight.
        assert!(is_quiet_hours("22:00", "06:00", "23:15"));
        assert!(is_quiet_hours("22:00", "06:00", "05:59"));
        assert!(!is_quiet_hours("22:00", "06:00", "06:00"));
        assert!(!is_quiet_hours("22:00", "06:00", "12:00"));
        // Malformed input never reads as quiet.
        assert!(!is_quiet_hours("25:00", "06:00", "23:00"));
        assert_eq!(parse_hhmm("23:59"), Some(23 * 60 + 59));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("9:30"), None);
    }

    #[test]
    fn outbox_channel_mapping() {
        assert_eq!(outbox_channel_for("zalo_oa"), "ZALO");
        assert_eq!(outbox_channel_for("sms"), "SMS");
        assert_eq!(outbox_channel_for("email"), "EMAIL");
    }
}

/// Database-backed scenario tests. They are
/// ignored in the plain unit run and executed by
/// the CI `Integration (real PostgreSQL)` job
/// against its ephemeral database
/// (`DATABASE_URL`), where startup has already
/// applied every migration. Each test seeds its
/// own center so tests stay parallel-safe.
#[cfg(test)]
mod integration_tests {
    use super::*;

    #[expect(
        clippy::struct_field_names,
        reason = "every fixture field is the id of the seeded row it names"
    )]
    struct Fixture {
        center_id: String,
        manager_id: String,
        coordinator_id: String,
    }

    async fn pool() -> PgPool {
        let url = std::env::var("DATABASE_URL")
            .expect("DATABASE_URL must point at the CI PostgreSQL service");
        PgPool::connect(&url).await.expect("connect test database")
    }

    async fn insert_id(pool: &PgPool, sql: &str, binds: &[&str]) -> String {
        let mut query = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_string()));
        for bind in binds {
            query = query.bind(*bind);
        }
        query.fetch_one(pool).await.expect("seed insert")
    }

    async fn seed(pool: &PgPool) -> Fixture {
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("notification-channels-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Notification Channels Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [
            ("manager", "ACADEMIC_MANAGER"),
            ("coordinator", "CLASS_COORDINATOR"),
        ] {
            let email = format!("{name}-{suffix}@example.com");
            let user_id = insert_id(
                pool,
                "INSERT INTO users \
                     (center_id, email, password_hash, full_name) \
                 VALUES ($1::uuid, $2, 'test-only', $3) \
                 RETURNING id::text",
                &[&center_id, &email, name],
            )
            .await;
            sqlx::query(
                "INSERT INTO user_roles (user_id, role_id) \
                 SELECT $1::uuid, id FROM roles WHERE code = $2",
            )
            .bind(&user_id)
            .bind(role)
            .execute(pool)
            .await
            .expect("seed role");
            user_ids.push(user_id);
        }
        Fixture {
            center_id,
            manager_id: user_ids[0].clone(),
            coordinator_id: user_ids[1].clone(),
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, role: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec![role.to_string()],
        }
    }

    fn channel_input(code: &str, kind: &str) -> ChannelInput {
        ChannelInput {
            code: code.to_string(),
            display_name: "Kênh chính của trung tâm".to_string(),
            channel_kind: kind.to_string(),
            sender_label: Some("Trung tâm LMS".to_string()),
            config_reference: Some("ZALO_OA_CREDENTIALS".to_string()),
            quiet_hours_start: None,
            quiet_hours_end: None,
            daily_message_limit: None,
            per_minute_limit: None,
            description: None,
        }
    }

    /// Seeds one queued outbox row through the
    /// notification tables the center already
    /// owns, so the dry-run test evaluates a
    /// real queue entry.
    async fn seed_outbox(
        pool: &PgPool,
        fixture: &Fixture,
        channel: &str,
        category: &str,
    ) -> String {
        let notification_id = insert_id(
            pool,
            "INSERT INTO notifications \
                 (center_id, recipient_user_id, category, title, body) \
             VALUES ($1::uuid, $2::uuid, $3, 'Nhắc lịch học', 'Nội dung') \
             RETURNING id::text",
            &[&fixture.center_id, &fixture.manager_id, category],
        )
        .await;
        insert_id(
            pool,
            "INSERT INTO notification_outbox \
                 (center_id, notification_id, recipient_user_id, channel) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4) \
             RETURNING id::text",
            &[
                &fixture.center_id,
                &notification_id,
                &fixture.manager_id,
                channel,
            ],
        )
        .await
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn channel_routing_and_dry_run_flow() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // Coordinators read but never manage.
        let denied = create_channel(&pool, &coordinator, channel_input("zalo-chinh", "zalo_oa"))
            .await
            .expect_err("coordinator cannot manage channels");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        // A secret-shaped reference is rejected.
        let mut secret = channel_input("zalo-secret", "zalo_oa");
        secret.config_reference = Some("sk-live-not-a-name".to_string());
        let rejected = create_channel(&pool, &manager, secret)
            .await
            .expect_err("secret value rejected as reference");
        assert_eq!(rejected.code, "VALIDATION_FAILED");

        let channel = create_channel(&pool, &manager, channel_input("zalo-chinh", "zalo_oa"))
            .await
            .expect("create channel");
        assert_eq!(channel.status, "draft");
        let duplicate = create_channel(&pool, &manager, channel_input("zalo-chinh", "sms"))
            .await
            .expect_err("duplicate code rejected");
        assert_eq!(duplicate.code, "NOTIFICATION_CHANNEL_CODE_ALREADY_EXISTS");

        // A draft channel without a route fails
        // the dry run on both counts, and the
        // failure is recorded, not hidden.
        let blocked = run_channel_test(
            &pool,
            &manager,
            &channel.id,
            TestInput {
                category: Some("SCHEDULE".to_string()),
                outbox_id: None,
            },
        )
        .await
        .expect("dry run recorded");
        assert_eq!(blocked.outcome, "blocked");
        assert!(blocked
            .reason_codes
            .contains(&"channel_not_ready".to_string()));
        assert!(blocked
            .reason_codes
            .contains(&"route_missing_or_disabled".to_string()));

        let route = create_route(
            &pool,
            &manager,
            RouteInput {
                channel_config_id: channel.id.clone(),
                category: Some("SCHEDULE".to_string()),
                priority: Some(10),
                is_enabled: Some(true),
            },
        )
        .await
        .expect("create route");
        assert_eq!(route.channel_kind, "zalo_oa");
        let taken = create_route(
            &pool,
            &manager,
            RouteInput {
                channel_config_id: channel.id.clone(),
                category: Some("SCHEDULE".to_string()),
                priority: Some(20),
                is_enabled: None,
            },
        )
        .await
        .expect_err("duplicate category route rejected");
        assert_eq!(taken.code, "NOTIFICATION_CHANNEL_ROUTE_ALREADY_EXISTS");

        let ready = activate_channel(&pool, &manager, &channel.id)
            .await
            .expect("activate channel");
        assert_eq!(ready.status, "ready");
        let again = activate_channel(&pool, &manager, &channel.id)
            .await
            .expect_err("ready channel cannot activate again");
        assert_eq!(again.code, "NOTIFICATION_CHANNEL_INVALID_TRANSITION");
        let blocked_delete = delete_channel(&pool, &manager, &channel.id)
            .await
            .expect_err("ready channel cannot be deleted");
        assert_eq!(
            blocked_delete.code,
            "NOTIFICATION_CHANNEL_INVALID_TRANSITION"
        );

        // The dry run against a real queued Zalo
        // outbox row passes and leaves the row
        // queued: nothing was sent.
        let outbox_id = seed_outbox(&pool, &fixture, "ZALO", "SCHEDULE").await;
        let passed = run_channel_test(
            &pool,
            &manager,
            &channel.id,
            TestInput {
                category: None,
                outbox_id: Some(outbox_id.clone()),
            },
        )
        .await
        .expect("dry run against outbox");
        assert_eq!(passed.outcome, "passed");
        assert_eq!(passed.category, "SCHEDULE");
        assert_eq!(passed.reason_codes.len(), 0);
        let still_queued: String =
            sqlx::query_scalar("SELECT status FROM notification_outbox WHERE id = $1::uuid")
                .bind(&outbox_id)
                .fetch_one(&pool)
                .await
                .expect("outbox row still there");
        assert_eq!(still_queued, "QUEUED");

        // An email outbox row does not route to a
        // Zalo channel.
        let email_outbox = seed_outbox(&pool, &fixture, "EMAIL", "SCHEDULE").await;
        let mismatch = run_channel_test(
            &pool,
            &manager,
            &channel.id,
            TestInput {
                category: None,
                outbox_id: Some(email_outbox),
            },
        )
        .await
        .expect("mismatch dry run recorded");
        assert_eq!(mismatch.outcome, "blocked");
        assert!(mismatch
            .reason_codes
            .contains(&"outbox_channel_mismatch".to_string()));

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.channels_total, 1);
        assert_eq!(summary.channels_ready, 1);
        assert_eq!(summary.channels_zalo_oa_ready, 1);
        assert_eq!(summary.routes_enabled, 1);
        assert_eq!(summary.test_runs_total, 3);
        assert_eq!(summary.test_runs_passed, 1);
        assert_eq!(summary.test_runs_blocked, 2);
        assert_eq!(summary.outbox_queued, 2);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn limits_quiet_hours_and_disable_block_the_dry_run() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");

        // Activation needs the sender label and
        // the configuration reference name.
        let mut bare = channel_input("sms-chinh", "sms");
        bare.sender_label = None;
        bare.config_reference = None;
        let channel = create_channel(&pool, &manager, bare)
            .await
            .expect("create bare channel");
        let not_ready = activate_channel(&pool, &manager, &channel.id)
            .await
            .expect_err("bare channel cannot activate");
        assert_eq!(not_ready.code, "NOTIFICATION_CHANNEL_NOT_READY");

        // A daily limit of one is already reached
        // once one SMS row is queued today, and
        // an all-day quiet window blocks too. The
        // window is derived from the database
        // clock so the test is time-of-day safe:
        // it starts an hour ago and ends an hour
        // from now, wrapping past midnight when
        // needed.
        let (quiet_start, quiet_end): (String, String) = sqlx::query_as(
            "SELECT to_char(now() AT TIME ZONE 'Asia/Ho_Chi_Minh' \
                            - interval '1 hour', 'HH24:MI'), \
                    to_char(now() AT TIME ZONE 'Asia/Ho_Chi_Minh' \
                            + interval '1 hour', 'HH24:MI')",
        )
        .fetch_one(&pool)
        .await
        .expect("quiet window around now");
        let mut limited = channel_input("sms-chinh", "sms");
        limited.config_reference = Some("SMS_PROVIDER_CREDENTIALS".to_string());
        limited.daily_message_limit = Some(1);
        limited.quiet_hours_start = Some(quiet_start);
        limited.quiet_hours_end = Some(quiet_end);
        update_channel(&pool, &manager, &channel.id, limited)
            .await
            .expect("configure channel");
        create_route(
            &pool,
            &manager,
            RouteInput {
                channel_config_id: channel.id.clone(),
                category: Some("ATTENDANCE".to_string()),
                priority: None,
                is_enabled: None,
            },
        )
        .await
        .expect("create route");
        activate_channel(&pool, &manager, &channel.id)
            .await
            .expect("activate channel");
        seed_outbox(&pool, &fixture, "SMS", "ATTENDANCE").await;

        let blocked = run_channel_test(
            &pool,
            &manager,
            &channel.id,
            TestInput {
                category: Some("ATTENDANCE".to_string()),
                outbox_id: None,
            },
        )
        .await
        .expect("dry run recorded");
        assert_eq!(blocked.outcome, "blocked");
        assert!(blocked.quiet_hours_active);
        assert!(blocked
            .reason_codes
            .contains(&"quiet_hours_active".to_string()));
        assert!(blocked
            .reason_codes
            .contains(&"daily_limit_reached".to_string()));
        assert_eq!(blocked.daily_outbox_count, 1);

        // Disabling blocks again and then allows
        // deletion with its routes.
        let disabled = disable_channel(&pool, &manager, &channel.id)
            .await
            .expect("disable channel");
        assert_eq!(disabled.status, "disabled");
        assert_eq!(disabled.last_test_outcome.as_deref(), Some("blocked"));
        delete_channel(&pool, &manager, &channel.id)
            .await
            .expect("delete disabled channel");
        let gone = get_channel(&pool, &manager, &channel.id)
            .await
            .expect_err("deleted channel hidden");
        assert_eq!(gone.code, "NOTIFICATION_CHANNEL_NOT_FOUND");
        let (routes, total) = list_routes(&pool, &manager, None, None, 20, 0)
            .await
            .expect("routes after delete");
        assert_eq!(total, 0);
        assert_eq!(routes.len(), 0);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn other_center_is_isolated() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let other_manager = caller(&other, &other.manager_id, "ACADEMIC_MANAGER");

        let channel = create_channel(&pool, &manager, channel_input("email-chinh", "email"))
            .await
            .expect("create channel");
        let route = create_route(
            &pool,
            &manager,
            RouteInput {
                channel_config_id: channel.id.clone(),
                category: None,
                priority: None,
                is_enabled: None,
            },
        )
        .await
        .expect("create route");
        let outbox_id = seed_outbox(&pool, &fixture, "EMAIL", "GENERAL").await;

        let hidden = get_channel(&pool, &other_manager, &channel.id)
            .await
            .expect_err("other center cannot see the channel");
        assert_eq!(hidden.code, "NOTIFICATION_CHANNEL_NOT_FOUND");
        let hidden = delete_route(&pool, &other_manager, &route.id)
            .await
            .expect_err("other center cannot delete the route");
        assert_eq!(hidden.code, "NOTIFICATION_CHANNEL_ROUTE_NOT_FOUND");

        // The same code is free in the other
        // center, but this center's outbox row
        // is not testable from there.
        let other_channel =
            create_channel(&pool, &other_manager, channel_input("email-chinh", "email"))
                .await
                .expect("same code in other center");
        let hidden = run_channel_test(
            &pool,
            &other_manager,
            &other_channel.id,
            TestInput {
                category: None,
                outbox_id: Some(outbox_id),
            },
        )
        .await
        .expect_err("other center outbox hidden");
        assert_eq!(hidden.code, "NOTIFICATION_OUTBOX_NOT_FOUND");
    }
}
