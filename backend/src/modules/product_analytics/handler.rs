//! HTTP handlers for product measurement (phase 9,
//! feature 88, issue #58): clients send usage events
//! from the closed catalog in
//! `docs/06-operations-customers/analytics-events.md`
//! (the eleven client-sourced events), the server stamps
//! a pseudonymous id (HMAC of the account, never the raw
//! user id, email or phone) and managers read aggregate
//! usage and funnel drop-off -- never a single event or
//! a pseudonymous id.
//!
//! Boundary: recording and aggregation backend only. No
//! web/desktop/mobile client sends events yet, no
//! server-side business event is emitted, and no
//! external analytics provider is called. Real
//! collection stays off until the owner settles
//! retention, consent wording and a dedicated pseudonym
//! salt (analytics-events.md section 7 checklist); until
//! then the HMAC key is the existing server pepper with
//! a domain-separated message. There is no web UI in
//! this slice.
//!
//! Assumptions pending the owner's word: the eleven
//! client events, the feature/screen code lists, the
//! batch cap of 50, the 30-day backfill window with at
//! most five minutes of clock skew, schema version 1
//! only, the three client-only funnels below (the
//! activation and payment funnels need server events),
//! and the role grants below.
//!
//! RBAC: `product-analytics:record` goes to all eight
//! center roles (own events only; the role on each event
//! must be one of the caller's own roles);
//! `product-analytics:read` (catalog, summary, funnels)
//! goes to `SUPER_ADMIN` and `ACADEMIC_MANAGER` only.
//! Every handler additionally requires a matrix role plus
//! a center scope, so a custom role holding a permission
//! alone and a platform-level account reach nothing.
//! Audit carries batch counts only -- never an event
//! body, session id or pseudonymous id.

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Closed client event catalog, in display order: the
/// client-sourced rows of analytics-events.md section 4.
const EVENT_NAMES: [&str; 11] = [
    "app_opened",
    "feature_used",
    "search_performed",
    "lesson_started",
    "lesson_completed",
    "course_viewed",
    "checkout_started",
    "notification_opened",
    "update_prompt_shown",
    "update_completed",
    "client_error",
];
/// Surfaces an event can come from.
const PLATFORMS: [&str; 3] = ["web", "desktop", "mobile"];
/// OS families; never a device serial or fingerprint.
const OS_FAMILIES: [&str; 6] = ["windows", "macos", "linux", "ios", "android", "web"];
/// Closed feature/screen codes (never a URL with ids).
const FEATURE_CODES: [&str; 12] = [
    "dashboard",
    "classes",
    "attendance",
    "assignments",
    "exams",
    "billing",
    "notifications",
    "documents",
    "search",
    "support",
    "analytics",
    "other",
];
/// Search result buckets; the query text is never sent.
const RESULT_BUCKETS: [&str; 4] = ["0", "1_5", "6_20", "21_plus"];
/// Interface locales accepted in this slice.
const LOCALES: [&str; 2] = ["vi-VN", "en-US"];
/// Roles that send their own usage events.
const RECORDER_ROLES: [&str; 8] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "EXAMINER",
    "STUDENT",
    "PARENT",
];
/// Roles that read aggregates.
const READER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Largest batch one request may carry.
const MAX_BATCH_EVENTS: usize = 50;
/// How far back an offline client may backfill, seconds.
const MAX_BACKFILL_SECONDS: i64 = 30 * 24 * 60 * 60;
/// Clock skew tolerated on a client timestamp, seconds.
const MAX_FUTURE_SKEW_SECONDS: i64 = 5 * 60;
/// Client-only funnels buildable from this catalog: the
/// activation and paid-enrollment funnels of
/// analytics-events.md section 5 also need server events
/// and are not claimed here.
const FUNNELS: [(&str, &[&str]); 3] = [
    (
        "learning_completion",
        &["lesson_started", "lesson_completed"],
    ),
    (
        "paid_enrollment_client_steps",
        &["course_viewed", "checkout_started"],
    ),
    ("app_update", &["update_prompt_shown", "update_completed"]),
];

/// Allowed property keys per event, for the catalog
/// endpoint clients contract-test against.
fn event_properties(event_name: &str) -> &'static [&'static str] {
    match event_name {
        "feature_used" => &["featureCode"],
        "search_performed" => &["resultCountBucket"],
        "client_error" => &["errorCode", "screenCode"],
        _ => &[],
    }
}

/// Conversion in basis points (10000 = 100%), `None`
/// when the previous step has no events yet.
fn conversion_bp(step: i64, previous: i64) -> Option<i64> {
    if previous <= 0 {
        None
    } else {
        Some(step * 10_000 / previous)
    }
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One client usage event. Closed fields only: there is
/// deliberately no free-text property bag.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProductAnalyticsEventInput {
    /// Client-generated idempotency key (UUID); a retried
    /// batch never double-counts.
    pub client_event_id: String,
    /// One of the eleven catalog events.
    pub event_name: String,
    /// App usage session token, 8-64 characters of
    /// letters, digits, `-` and `_` (not the login
    /// session, no personal data).
    pub session_id: String,
    /// `web`, `desktop` or `mobile`.
    pub platform: String,
    /// App/web build version, 1-32 characters.
    pub app_version: String,
    /// `windows`, `macos`, `linux`, `ios`, `android` or
    /// `web`.
    pub os_family: String,
    /// The matrix role acted as; must be one of the
    /// caller's own roles.
    pub role: String,
    /// `vi-VN` or `en-US`; defaults to `vi-VN`.
    pub locale: Option<String>,
    /// Event schema version; only 1 is accepted.
    pub schema_version: Option<i64>,
    /// Required for `feature_used`, closed code list.
    pub feature_code: Option<String>,
    /// For `client_error`, closed code list.
    pub screen_code: Option<String>,
    /// For `client_error`: stable machine code, uppercase
    /// letters, digits and `_`, never a message.
    pub error_code: Option<String>,
    /// For `search_performed`: `0`, `1_5`, `6_20` or
    /// `21_plus`; the query text is never sent.
    pub result_count_bucket: Option<String>,
    /// When it happened, ISO-8601 with offset; defaults
    /// to server now, at most 30 days back.
    pub occurred_at: Option<String>,
}

/// One batch of usage events, 1-50 rows.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordProductAnalyticsEventsRequest {
    pub events: Vec<ProductAnalyticsEventInput>,
}

/// Outcome of one batch: rows stored vs idempotent
/// retries skipped.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RecordProductAnalyticsEventsResult {
    pub accepted: i64,
    pub duplicates: i64,
}

/// One catalog event and its allowed property keys.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProductAnalyticsCatalogEvent {
    pub event_name: String,
    pub properties: Vec<String>,
}

/// The closed event catalog clients contract-test
/// against.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProductAnalyticsCatalog {
    pub schema_version: i64,
    pub max_batch_events: i64,
    pub events: Vec<ProductAnalyticsCatalogEvent>,
    pub platforms: Vec<String>,
    pub os_families: Vec<String>,
    pub feature_codes: Vec<String>,
    pub result_count_buckets: Vec<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ProductAnalyticsWindowQuery {
    /// Aggregation window in days, 1-366, default 30.
    pub window_days: Option<i64>,
}

/// Count of one event/platform/role/feature bucket.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProductAnalyticsCount {
    pub key: String,
    pub count: i64,
}

/// Aggregate usage of the caller's center over the
/// window; no single event or pseudonymous id is ever
/// returned.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProductAnalyticsSummary {
    pub window_days: i64,
    pub total_events: i64,
    pub unique_users: i64,
    pub unique_sessions: i64,
    /// Zero-filled counts for all eleven catalog events.
    pub by_event: Vec<ProductAnalyticsCount>,
    /// Zero-filled counts for web/desktop/mobile.
    pub by_platform: Vec<ProductAnalyticsCount>,
    /// Zero-filled counts for the eight center roles.
    pub by_role: Vec<ProductAnalyticsCount>,
    /// `feature_used` counts per feature code, busiest
    /// first, only codes with events.
    pub by_feature: Vec<ProductAnalyticsCount>,
    pub generated_at: String,
}

/// One funnel step with conversion from the previous
/// step in basis points.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProductAnalyticsFunnelStep {
    pub event_name: String,
    pub count: i64,
    pub conversion_from_previous_bp: Option<i64>,
    pub conversion_from_first_bp: Option<i64>,
}

/// One client-only funnel over the window.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProductAnalyticsFunnel {
    pub key: String,
    pub steps: Vec<ProductAnalyticsFunnelStep>,
}

/// The three client-only funnels; activation and payment
/// completion need server events and are not claimed.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProductAnalyticsFunnels {
    pub window_days: i64,
    pub funnels: Vec<ProductAnalyticsFunnel>,
    pub generated_at: String,
}

// ---------------------------------------------------------------------
// Validation (pure, unit-tested without a database)
// ---------------------------------------------------------------------

fn validate_choice(
    message: &'static str,
    raw: Option<String>,
    allowed: &[&str],
    default: &str,
) -> Result<String, ApiError> {
    let Some(value) = raw else {
        return Ok(default.to_string());
    };
    let value = value.trim();
    if allowed.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

fn validate_optional_choice(
    message: &'static str,
    raw: Option<String>,
    allowed: &[&str],
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) => Ok(Some(validate_choice(message, Some(value), allowed, "")?)),
    }
}

fn validate_session_id(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    let valid = (8..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if valid {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(
            "sessionId must be 8-64 characters of letters, digits, '-' and '_'.",
        ))
    }
}

fn validate_app_version(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    let valid = (1..=32).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_'));
    if valid {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(
            "appVersion must be 1-32 characters of letters, digits, '.', '-', '+' and '_'.",
        ))
    }
}

fn validate_error_code(raw: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.trim();
    let valid = (2..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    if valid {
        Ok(Some(value.to_string()))
    } else {
        Err(ApiError::validation(
            "errorCode must be a stable machine code of uppercase letters, digits and '_'.",
        ))
    }
}

/// Days since 1970-01-01 for a civil date (Howard
/// Hinnant's algorithm), so timestamp arithmetic needs
/// no date crate.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// ISO-8601 timestamp with an explicit offset, shape-
/// and calendar-checked; returns the trimmed text and
/// its epoch seconds for the backfill window check.
fn validate_timestamp(raw: &str) -> Result<(String, i64), ApiError> {
    let message = "occurredAt must be an ISO-8601 timestamp with an explicit offset.";
    let value = raw.trim();
    let invalid = || ApiError::validation(message);
    let bytes = value.as_bytes();
    if bytes.len() < 17
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
    {
        return Err(invalid());
    }
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    if !digits(0..4) || !digits(5..7) || !digits(8..10) || !digits(11..13) || !digits(14..16) {
        return Err(invalid());
    }
    let number = |range: std::ops::Range<usize>| -> i64 { value[range].parse().unwrap_or(-1) };
    let year = number(0..4);
    let month = number(5..7);
    let day = number(8..10);
    let hour = number(11..13);
    let minute = number(14..16);
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
    {
        return Err(invalid());
    }
    let rest = &value[16..];
    let (second, offset) = if let Some(after_colon) = rest.strip_prefix(':') {
        if after_colon.len() < 3 || !after_colon.as_bytes()[..2].iter().all(u8::is_ascii_digit) {
            return Err(invalid());
        }
        let second: i64 = after_colon[..2].parse().unwrap_or(99);
        if second > 59 {
            return Err(invalid());
        }
        (second, &after_colon[2..])
    } else {
        (0, rest)
    };
    let offset_seconds = if offset == "Z" {
        0
    } else if offset.len() == 6
        && (offset.starts_with('+') || offset.starts_with('-'))
        && offset.as_bytes()[3] == b':'
        && offset[1..3].bytes().all(|b| b.is_ascii_digit())
        && offset[4..6].bytes().all(|b| b.is_ascii_digit())
    {
        let offset_hour: i64 = offset[1..3].parse().unwrap_or(99);
        let offset_minute: i64 = offset[4..6].parse().unwrap_or(99);
        if offset_hour > 14 || offset_minute > 59 {
            return Err(invalid());
        }
        let magnitude = offset_hour * 3600 + offset_minute * 60;
        if offset.starts_with('-') {
            -magnitude
        } else {
            magnitude
        }
    } else {
        return Err(invalid());
    };
    let epoch = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second
        - offset_seconds;
    Ok((value.to_string(), epoch))
}

struct ValidatedEvent {
    client_event_id: String,
    event_name: String,
    session_id: String,
    platform: String,
    app_version: String,
    os_family: String,
    role: String,
    locale: String,
    feature_code: Option<String>,
    screen_code: Option<String>,
    error_code: Option<String>,
    result_count_bucket: Option<String>,
    occurred_at: Option<String>,
}

/// One event against the closed catalog: properties are
/// only accepted where the catalog allows them, so a
/// client cannot smuggle free text through an unused
/// field. `now_epoch` bounds the backfill window.
fn validate_event(
    input: ProductAnalyticsEventInput,
    caller_roles: &[String],
    now_epoch: i64,
) -> Result<ValidatedEvent, ApiError> {
    let client_event_id = input.client_event_id.trim().to_string();
    if uuid::Uuid::parse_str(&client_event_id).is_err() {
        return Err(ApiError::validation(
            "clientEventId must be a client-generated UUID.",
        ));
    }
    let event_name = validate_choice(
        "eventName must be one of the closed product analytics catalog events.",
        Some(input.event_name),
        &EVENT_NAMES,
        "app_opened",
    )?;
    let role = validate_choice(
        "role must be one center role code.",
        Some(input.role),
        &RECORDER_ROLES,
        "STUDENT",
    )?;
    if !caller_roles.iter().any(|own| own == &role) {
        return Err(ApiError::validation(
            "role must be one of the caller's own roles.",
        ));
    }
    if input.schema_version.unwrap_or(1) != 1 {
        return Err(ApiError::validation(
            "schemaVersion must be 1 in this slice.",
        ));
    }
    let feature_code = validate_optional_choice(
        "featureCode must be one of the closed feature codes.",
        input.feature_code,
        &FEATURE_CODES,
    )?;
    let screen_code = validate_optional_choice(
        "screenCode must be one of the closed screen codes.",
        input.screen_code,
        &FEATURE_CODES,
    )?;
    let error_code = validate_error_code(input.error_code)?;
    let result_count_bucket = validate_optional_choice(
        "resultCountBucket must be one of 0, 1_5, 6_20, 21_plus.",
        input.result_count_bucket,
        &RESULT_BUCKETS,
    )?;
    // Properties only where the catalog allows them.
    let allowed = event_properties(&event_name);
    let present = [
        ("featureCode", feature_code.is_some()),
        ("screenCode", screen_code.is_some()),
        ("errorCode", error_code.is_some()),
        ("resultCountBucket", result_count_bucket.is_some()),
    ];
    for (key, is_present) in present {
        if is_present && !allowed.contains(&key) {
            return Err(ApiError::validation(
                "event properties must match the closed catalog for that event.",
            ));
        }
    }
    if event_name == "feature_used" && feature_code.is_none() {
        return Err(ApiError::validation(
            "featureCode is required for feature_used.",
        ));
    }
    let occurred_at = match input.occurred_at {
        None => None,
        Some(raw) => {
            let (text, epoch) = validate_timestamp(&raw)?;
            if epoch < now_epoch - MAX_BACKFILL_SECONDS
                || epoch > now_epoch + MAX_FUTURE_SKEW_SECONDS
            {
                return Err(ApiError::validation(
                    "occurredAt must be within the last 30 days and not in the future.",
                ));
            }
            Some(text)
        }
    };
    Ok(ValidatedEvent {
        client_event_id,
        event_name,
        session_id: validate_session_id(&input.session_id)?,
        platform: validate_choice(
            "platform must be one of web, desktop, mobile.",
            Some(input.platform),
            &PLATFORMS,
            "web",
        )?,
        app_version: validate_app_version(&input.app_version)?,
        os_family: validate_choice(
            "osFamily must be one of windows, macos, linux, ios, android, web.",
            Some(input.os_family),
            &OS_FAMILIES,
            "web",
        )?,
        role,
        locale: validate_choice(
            "locale must be one of vi-VN, en-US.",
            input.locale,
            &LOCALES,
            "vi-VN",
        )?,
        feature_code,
        screen_code,
        error_code,
        result_count_bucket,
        occurred_at,
    })
}

fn validate_batch(
    request: RecordProductAnalyticsEventsRequest,
    caller_roles: &[String],
    now_epoch: i64,
) -> Result<Vec<ValidatedEvent>, ApiError> {
    if request.events.is_empty() || request.events.len() > MAX_BATCH_EVENTS {
        return Err(ApiError::validation(
            "events must carry between 1 and 50 rows.",
        ));
    }
    request
        .events
        .into_iter()
        .map(|input| validate_event(input, caller_roles, now_epoch))
        .collect()
}

fn validate_window_days(raw: Option<i64>) -> Result<i64, ApiError> {
    let days = raw.unwrap_or(30);
    if (1..=366).contains(&days) {
        Ok(days)
    } else {
        Err(ApiError::validation(
            "windowDays must be between 1 and 366.",
        ))
    }
}

/// Pseudonymous id: HMAC-SHA256 hex over a
/// domain-separated center/user pair. The raw user id is
/// never stored on an event row.
fn pseudonymous_id(pepper: &str, center_id: &str, user_id: &str) -> String {
    // HMAC-SHA256 (RFC 2104) built on the `sha2` digest
    // already in the tree, as in billing: the `hmac`
    // crate version pinned for TOTP does not accept the
    // current `sha2` major.
    const BLOCK: usize = 64;
    let key = pepper.as_bytes();
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        key_block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let message = format!("product-analytics:{center_id}:{user_id}");
    let mut inner = Sha256::new();
    inner.update(key_block.iter().map(|byte| byte ^ 0x36).collect::<Vec<_>>());
    inner.update(message.as_bytes());
    let mut outer = Sha256::new();
    outer.update(key_block.iter().map(|byte| byte ^ 0x5c).collect::<Vec<_>>());
    outer.update(inner.finalize());
    outer
        .finalize()
        .iter()
        .fold(String::new(), |mut hex, byte| {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// Zero-fills one bucket list so the board renders the
/// same shape whether or not a bucket has rows yet.
fn zero_fill(keys: &[&str], rows: &[(String, i64)]) -> Vec<ProductAnalyticsCount> {
    keys.iter()
        .map(|key| ProductAnalyticsCount {
            key: (*key).to_string(),
            count: rows
                .iter()
                .find(|(name, _)| name == key)
                .map_or(0, |(_, count)| *count),
        })
        .collect()
}

fn build_funnels(by_event: &[(String, i64)]) -> Vec<ProductAnalyticsFunnel> {
    let count_of = |event_name: &str| {
        by_event
            .iter()
            .find(|(name, _)| name == event_name)
            .map_or(0, |(_, count)| *count)
    };
    FUNNELS
        .iter()
        .map(|(key, steps)| {
            let first = steps.first().map_or(0, |name| count_of(name));
            let mut previous = None;
            ProductAnalyticsFunnel {
                key: (*key).to_string(),
                steps: steps
                    .iter()
                    .map(|name| {
                        let count = count_of(name);
                        let step = ProductAnalyticsFunnelStep {
                            event_name: (*name).to_string(),
                            count,
                            conversion_from_previous_bp: previous
                                .and_then(|prev| conversion_bp(count, prev)),
                            conversion_from_first_bp: conversion_bp(count, first),
                        };
                        previous = Some(count);
                        step
                    })
                    .collect(),
            }
        })
        .collect()
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

struct Caller {
    authorized: Authorized,
    center_id: String,
    roles: Vec<String>,
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<Caller, ApiError> {
    let authorized = rbac::require_permission(state, headers, permission).await?;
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
        .any(|role| allowed_roles.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        authorized,
        center_id,
        roles,
    })
}

fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
        })
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/product-analytics/events` — record one
/// batch of the caller's own usage events.
#[utoipa::path(
    post,
    path = "/api/v1/product-analytics/events",
    tag = "product-analytics",
    description = "Record one batch of 1-50 client usage events (phase 9, feature 88) from the closed catalog in analytics-events.md: app_opened, feature_used, search_performed, lesson_started, lesson_completed, course_viewed, checkout_started, notification_opened, update_prompt_shown, update_completed, client_error. Closed fields only (platform, appVersion, osFamily, the caller's own role, locale, schemaVersion 1, and only the properties the catalog allows per event -- featureCode for feature_used, resultCountBucket for search_performed, errorCode/screenCode for client_error); no free text is accepted anywhere. Each row carries a client-generated clientEventId UUID and is stored once per center, so a retried batch answers duplicates instead of double-counting. The server stamps a pseudonymous id (HMAC of the account); the raw user id, email and phone are never stored on the event. occurredAt defaults to server now and may backfill at most 30 days. No external analytics provider is called and no client sends events yet in this slice. Requires permission product-analytics:record (all eight center roles, own events only).",
    request_body = RecordProductAnalyticsEventsRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Batch recorded; accepted vs duplicate counts", body = Envelope<RecordProductAnalyticsEventsResult>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn record_product_analytics_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RecordProductAnalyticsEventsRequest>,
) -> Result<
    (
        StatusCode,
        Json<Envelope<RecordProductAnalyticsEventsResult>>,
    ),
    ApiError,
> {
    let caller = authorize(
        &state,
        &headers,
        "product-analytics:record",
        &RECORDER_ROLES,
    )
    .await?;
    let events = validate_batch(request, &caller.roles, now_epoch())?;
    let pseudonymous = pseudonymous_id(
        &state.config.refresh_token_pepper,
        &caller.center_id,
        caller.authorized.user_id(),
    );

    let mut tx = state.pool.begin().await?;
    let mut accepted = 0_i64;
    for event in &events {
        let inserted = sqlx::query_scalar::<_, String>(
            "INSERT INTO product_analytics_events \
                 (center_id, client_event_id, pseudonymous_id, \
                  session_id, event_name, platform, app_version, \
                  os_family, role, locale, schema_version, \
                  feature_code, screen_code, error_code, \
                  result_count_bucket, occurred_at, \
                  created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $8, \
                     $9, $10, 1, $11, $12, $13, $14, \
                     COALESCE($15::timestamptz, now()), \
                     $16::uuid, $16::uuid) \
             ON CONFLICT (center_id, client_event_id) \
                 WHERE deleted_at IS NULL \
             DO NOTHING \
             RETURNING id::text",
        )
        .bind(&caller.center_id)
        .bind(&event.client_event_id)
        .bind(&pseudonymous)
        .bind(&event.session_id)
        .bind(&event.event_name)
        .bind(&event.platform)
        .bind(&event.app_version)
        .bind(&event.os_family)
        .bind(&event.role)
        .bind(&event.locale)
        .bind(event.feature_code.as_deref())
        .bind(event.screen_code.as_deref())
        .bind(event.error_code.as_deref())
        .bind(event.result_count_bucket.as_deref())
        .bind(event.occurred_at.as_deref())
        .bind(caller.authorized.user_id())
        .fetch_optional(&mut *tx)
        .await?;
        if inserted.is_some() {
            accepted += 1;
        }
    }
    let duplicates = i64::try_from(events.len()).unwrap_or(0) - accepted;
    // Audit in the same transaction, counts only -- never
    // an event body, session id or pseudonymous id.
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::jsonb)",
    )
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind("product_analytics.events_recorded")
    .bind("product_analytics_event_batch")
    .bind(&caller.center_id)
    .bind(serde_json::json!({ "accepted": accepted, "duplicates": duplicates }).to_string())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Envelope::ok(RecordProductAnalyticsEventsResult {
            accepted,
            duplicates,
        }),
    ))
}

/// `GET /api/v1/product-analytics/catalog` — the closed
/// event catalog.
#[utoipa::path(
    get,
    path = "/api/v1/product-analytics/catalog",
    tag = "product-analytics",
    description = "The closed product analytics event catalog (phase 9, feature 88): schema version, batch cap, the eleven client events with their allowed property keys, and the platform, OS family, feature code and result bucket lists, so clients can contract-test what the server accepts. Requires permission product-analytics:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The closed event catalog", body = Envelope<ProductAnalyticsCatalog>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn product_analytics_catalog(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<ProductAnalyticsCatalog>>, ApiError> {
    authorize(&state, &headers, "product-analytics:read", &READER_ROLES).await?;
    Ok(Envelope::ok(ProductAnalyticsCatalog {
        schema_version: 1,
        max_batch_events: i64::try_from(MAX_BATCH_EVENTS).unwrap_or(0),
        events: EVENT_NAMES
            .iter()
            .map(|event_name| ProductAnalyticsCatalogEvent {
                event_name: (*event_name).to_string(),
                properties: event_properties(event_name)
                    .iter()
                    .map(|key| (*key).to_string())
                    .collect(),
            })
            .collect(),
        platforms: PLATFORMS.iter().map(|v| (*v).to_string()).collect(),
        os_families: OS_FAMILIES.iter().map(|v| (*v).to_string()).collect(),
        feature_codes: FEATURE_CODES.iter().map(|v| (*v).to_string()).collect(),
        result_count_buckets: RESULT_BUCKETS.iter().map(|v| (*v).to_string()).collect(),
    }))
}

/// Grouped counts of one column over the window.
async fn grouped_counts(
    state: &AppState,
    center_id: &str,
    window_days: i64,
    column: &'static str,
    extra_filter: &'static str,
) -> Result<Vec<(String, i64)>, ApiError> {
    let rows = sqlx::query_as::<_, (String, i64)>(sqlx::AssertSqlSafe(format!(
        "SELECT {column}, count(*) FROM product_analytics_events \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND occurred_at >= now() - ($2::bigint * interval '1 day') \
           {extra_filter} \
         GROUP BY {column}"
    )))
    .bind(center_id)
    .bind(window_days)
    .fetch_all(&state.pool)
    .await?;
    Ok(rows)
}

/// `GET /api/v1/product-analytics/summary` — aggregate
/// usage over the window.
#[utoipa::path(
    get,
    path = "/api/v1/product-analytics/summary",
    tag = "product-analytics",
    description = "Aggregate product usage of the caller's center (phase 9, feature 88) over windowDays (1-366, default 30): total events, unique pseudonymous users and sessions, zero-filled counts by the eleven catalog events, by platform and by the eight center roles, and feature_used counts per feature code busiest first. Aggregates only -- no single event or pseudonymous id is ever returned. Requires permission product-analytics:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(ProductAnalyticsWindowQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The usage summary", body = Envelope<ProductAnalyticsSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn product_analytics_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ProductAnalyticsWindowQuery>,
) -> Result<Json<Envelope<ProductAnalyticsSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "product-analytics:read", &READER_ROLES).await?;
    let window_days = validate_window_days(query.window_days)?;

    let (total_events, unique_users, unique_sessions) = sqlx::query_as::<_, (i64, i64, i64)>(
        "SELECT count(*), count(DISTINCT pseudonymous_id), \
                    count(DISTINCT session_id) \
             FROM product_analytics_events \
             WHERE center_id = $1::uuid AND deleted_at IS NULL \
               AND occurred_at >= now() - ($2::bigint * interval '1 day')",
    )
    .bind(&caller.center_id)
    .bind(window_days)
    .fetch_one(&state.pool)
    .await?;
    let by_event = grouped_counts(&state, &caller.center_id, window_days, "event_name", "").await?;
    let by_platform =
        grouped_counts(&state, &caller.center_id, window_days, "platform", "").await?;
    let by_role = grouped_counts(&state, &caller.center_id, window_days, "role", "").await?;
    let mut by_feature = grouped_counts(
        &state,
        &caller.center_id,
        window_days,
        "feature_code",
        "AND event_name = 'feature_used' AND feature_code IS NOT NULL",
    )
    .await?;
    by_feature.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(ProductAnalyticsSummary {
        window_days,
        total_events,
        unique_users,
        unique_sessions,
        by_event: zero_fill(&EVENT_NAMES, &by_event),
        by_platform: zero_fill(&PLATFORMS, &by_platform),
        by_role: zero_fill(&RECORDER_ROLES, &by_role),
        by_feature: by_feature
            .into_iter()
            .map(|(key, count)| ProductAnalyticsCount { key, count })
            .collect(),
        generated_at,
    }))
}

/// `GET /api/v1/product-analytics/funnels` — client-only
/// funnel drop-off over the window.
#[utoipa::path(
    get,
    path = "/api/v1/product-analytics/funnels",
    tag = "product-analytics",
    description = "Client-only product funnels of the caller's center (phase 9, feature 88) over windowDays (1-366, default 30): learning_completion (lesson_started to lesson_completed), paid_enrollment_client_steps (course_viewed to checkout_started) and app_update (update_prompt_shown to update_completed), each step with its event count and conversion from the previous and first step in basis points (null when the earlier step has no events). The activation and payment-completion funnels need server-side events and are not claimed in this slice. Requires permission product-analytics:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(ProductAnalyticsWindowQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The client-only funnels", body = Envelope<ProductAnalyticsFunnels>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn product_analytics_funnels(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ProductAnalyticsWindowQuery>,
) -> Result<Json<Envelope<ProductAnalyticsFunnels>>, ApiError> {
    let caller = authorize(&state, &headers, "product-analytics:read", &READER_ROLES).await?;
    let window_days = validate_window_days(query.window_days)?;
    let by_event = grouped_counts(&state, &caller.center_id, window_days, "event_name", "").await?;
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(ProductAnalyticsFunnels {
        window_days,
        funnels: build_funnels(&by_event),
        generated_at,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles() -> Vec<String> {
        vec!["TEACHER".to_string()]
    }

    fn event_input() -> ProductAnalyticsEventInput {
        ProductAnalyticsEventInput {
            client_event_id: "11111111-1111-4111-8111-111111111111".to_string(),
            event_name: "feature_used".to_string(),
            session_id: "session-abc_123".to_string(),
            platform: "web".to_string(),
            app_version: "1.0.0".to_string(),
            os_family: "web".to_string(),
            role: "TEACHER".to_string(),
            locale: None,
            schema_version: None,
            feature_code: Some("classes".to_string()),
            screen_code: None,
            error_code: None,
            result_count_bucket: None,
            occurred_at: None,
        }
    }

    #[test]
    fn event_validation_defaults_and_accepts_catalog_row() {
        let validated =
            validate_event(event_input(), &roles(), 1_800_000_000).expect("valid catalog event");
        assert_eq!(validated.locale, "vi-VN");
        assert_eq!(validated.feature_code.as_deref(), Some("classes"));
    }

    #[test]
    fn event_validation_rejects_outside_catalog_and_free_text() {
        let mut unknown = event_input();
        unknown.event_name = "student_named".to_string();
        assert!(validate_event(unknown, &roles(), 0).is_err());
        // A property the catalog does not allow for the
        // event is refused, so free text cannot ride an
        // unused field.
        let mut smuggled = event_input();
        smuggled.error_code = Some("SOME_CODE".to_string());
        assert!(validate_event(smuggled, &roles(), 0).is_err());
        let mut missing_feature = event_input();
        missing_feature.feature_code = None;
        assert!(validate_event(missing_feature, &roles(), 0).is_err());
        let mut bad_error = event_input();
        bad_error.event_name = "client_error".to_string();
        bad_error.feature_code = None;
        bad_error.error_code = Some("Nguyễn Văn A lỗi".to_string());
        assert!(validate_event(bad_error, &roles(), 0).is_err());
    }

    #[test]
    fn event_validation_bounds_role_session_and_time() {
        let mut other_role = event_input();
        other_role.role = "SUPER_ADMIN".to_string();
        assert!(validate_event(other_role, &roles(), 0).is_err());
        let mut bad_session = event_input();
        bad_session.session_id = "a b".to_string();
        assert!(validate_event(bad_session, &roles(), 0).is_err());
        // 2026-12-19T00:00:00Z is epoch 1797638400.
        let mut stale = event_input();
        stale.occurred_at = Some("2026-01-01T00:00:00Z".to_string());
        assert!(validate_event(stale, &roles(), 1_797_638_400).is_err());
        let mut recent = event_input();
        recent.occurred_at = Some("2026-12-18T23:00:00+07:00".to_string());
        assert!(validate_event(recent, &roles(), 1_797_638_400).is_ok());
        let mut future = event_input();
        future.occurred_at = Some("2026-12-20T00:00:00Z".to_string());
        assert!(validate_event(future, &roles(), 1_797_638_400).is_err());
    }

    #[test]
    fn batch_and_window_bounds() {
        let empty = RecordProductAnalyticsEventsRequest { events: vec![] };
        assert!(validate_batch(empty, &roles(), 0).is_err());
        let one = RecordProductAnalyticsEventsRequest {
            events: vec![event_input()],
        };
        assert_eq!(
            validate_batch(one, &roles(), 0).map(|v| v.len()).ok(),
            Some(1)
        );
        assert_eq!(validate_window_days(None).ok(), Some(30));
        assert!(validate_window_days(Some(0)).is_err());
        assert!(validate_window_days(Some(367)).is_err());
    }

    #[test]
    fn pseudonymous_id_is_stable_hex_and_scoped() {
        let first = pseudonymous_id("pepper", "center-a", "user-1");
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(first, pseudonymous_id("pepper", "center-a", "user-1"));
        assert_ne!(first, pseudonymous_id("pepper", "center-b", "user-1"));
        assert_ne!(first, pseudonymous_id("other", "center-a", "user-1"));
    }

    #[test]
    fn funnels_compute_conversion_and_null_on_empty() {
        let funnels = build_funnels(&[
            ("lesson_started".to_string(), 200),
            ("lesson_completed".to_string(), 50),
        ]);
        assert_eq!(funnels.len(), 3);
        let learning = &funnels[0];
        assert_eq!(learning.key, "learning_completion");
        assert_eq!(learning.steps[0].conversion_from_previous_bp, None);
        assert_eq!(learning.steps[0].conversion_from_first_bp, Some(10_000));
        assert_eq!(learning.steps[1].conversion_from_previous_bp, Some(2_500));
        // No app-update events yet: conversion stays null
        // instead of dividing by zero.
        let update = &funnels[2];
        assert_eq!(update.steps[1].count, 0);
        assert_eq!(update.steps[1].conversion_from_previous_bp, None);
    }

    #[test]
    fn summary_zero_fills_every_bucket() {
        let filled = zero_fill(&PLATFORMS, &[("web".to_string(), 7)]);
        assert_eq!(filled.len(), 3);
        assert_eq!(filled[0].count, 7);
        assert_eq!(filled[1].count, 0);
    }
}
