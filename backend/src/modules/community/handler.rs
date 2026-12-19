//! HTTP handlers for the student community, forum and
//! events/workshops (phase 4, feature 58, issue #37):
//! center-wide forum threads in four categories with
//! replies and moderation (lock, pin, hide), plus
//! events/workshops with capacity, a waitlist and
//! attendance marking. The summary rolls threads,
//! replies, events and registrations up for staff.
//!
//! Boundary: backend only, no web UI in this slice. No
//! notifications are sent on a new thread, reply,
//! registration or waitlist promotion, and there are no
//! file attachments, reactions, mentions or direct
//! messages yet. Registering for an event enrolls the
//! user in no class and charges nothing.
//!
//! Assumptions pending the owner's word: the four
//! thread categories, announcements posted only by
//! moderators and event managers, the moderation model
//! (hidden threads/replies are visible to moderators
//! only, authors edit only while the thread is open and
//! the reply visible, moderators change status/pin but
//! never another author's words), waitlist promotion to
//! the earliest waitlisted registration when a seat
//! frees or capacity grows, attendance marking only
//! after the event starts, registration closing when
//! the event ends, and PARENT/EXAMINER receiving
//! nothing yet.
//!
//! RBAC: `community:read` and `community:post` go to
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER`,
//! `CLASS_COORDINATOR`, `TEACHER`, `TA` and `STUDENT`;
//! `community:moderate` is `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER` and `CLASS_COORDINATOR`;
//! `community-events:manage` adds `TEACHER`. Every
//! handler additionally requires a matrix role plus a
//! center scope, so a custom role holding a permission
//! alone and a platform-level account reach nothing. A
//! thread, reply, event or registration outside the
//! caller's center -- or hidden/draft content outside
//! the caller's scope -- answers the matching
//! `*_NOT_FOUND` code, never leaking existence. Audit
//! metadata carries ids, category and status only --
//! never titles, bodies, descriptions or locations.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that may read and post in the community.
const MEMBER_ROLES: [&str; 6] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "STUDENT",
];
/// Roles that moderate threads and replies.
const MODERATOR_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that manage events and attendance.
const EVENT_MANAGER_ROLES: [&str; 4] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
];
/// Staff roles that read the whole-center summary.
const SUMMARY_ROLES: [&str; 4] = EVENT_MANAGER_ROLES;
/// Thread categories in display order.
const THREAD_CATEGORIES: [&str; 4] = ["general", "study", "career", "announcement"];
/// Thread lifecycle states in display order.
const THREAD_STATUSES: [&str; 3] = ["open", "locked", "hidden"];
/// Reply visibility states in display order.
const REPLY_STATUSES: [&str; 2] = ["visible", "hidden"];
/// Event lifecycle states in display order.
const EVENT_STATUSES: [&str; 4] = ["draft", "published", "cancelled", "completed"];
/// Registration states in display order.
const REGISTRATION_STATUSES: [&str; 5] = [
    "registered",
    "waitlisted",
    "cancelled",
    "attended",
    "no_show",
];

/// A thread move is allowed when it stays, locks or
/// hides an open thread, reopens or hides a locked
/// thread, or unhides a hidden thread back to `open`.
/// A hidden thread never goes straight to `locked`.
fn valid_thread_transition(from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    matches!(
        (from, to),
        ("open", "locked" | "hidden") | ("locked", "open" | "hidden") | ("hidden", "open")
    )
}

/// A reply move only toggles visibility.
fn valid_reply_transition(from: &str, to: &str) -> bool {
    from == to || matches!((from, to), ("visible", "hidden") | ("hidden", "visible"))
}

/// An event move is allowed when it stays, publishes or
/// cancels a draft, or cancels/completes a published
/// event. `cancelled` and `completed` are terminal and
/// a published event never returns to `draft`.
fn valid_event_transition(from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    matches!(
        (from, to),
        ("draft", "published" | "cancelled") | ("published", "cancelled" | "completed")
    )
}

/// Seats still free under a capacity cap; `None` means
/// unlimited. Never negative: a capacity cut below the
/// taken seats is rejected before it can happen, and
/// attendance keeps its seat.
fn seats_remaining(capacity: Option<i64>, seats_taken: i64) -> Option<i64> {
    capacity.map(|cap| (cap - seats_taken).max(0))
}

/// Where a new registration lands: `registered` while a
/// seat is free (or capacity is unlimited), otherwise
/// `waitlisted` in registration order.
fn registration_decision(capacity: Option<i64>, seats_taken: i64) -> &'static str {
    match seats_remaining(capacity, seats_taken) {
        None => "registered",
        Some(free) if free > 0 => "registered",
        Some(_) => "waitlisted",
    }
}

/// Registration is open only on a published event that
/// has not ended yet; draft, cancelled, completed and
/// ended events all refuse.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "event status and whether it ended are the two registration facts"
)]
fn registration_open(status: &str, ended: bool) -> bool {
    status == "published" && !ended
}

/// Only moderators and event managers may post (or move
/// a thread into) the announcement category, so a
/// student announcement cannot pose as an official one.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "moderator and event-manager scope are the two announcement facts"
)]
fn announcement_allowed(category: &str, is_moderator: bool, is_event_manager: bool) -> bool {
    category != "announcement" || is_moderator || is_event_manager
}

/// Attendance is marked from `registered` to `attended`
/// or `no_show`, and a mark may be corrected between
/// the two; it needs a published/completed event that
/// has already started. Waitlisted, cancelled and
/// not-yet-started registrations cannot be marked.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "event status and whether it started are the two attendance facts"
)]
fn valid_attendance_transition(
    from: &str,
    to: &str,
    event_status: &str,
    event_started: bool,
) -> bool {
    matches!(to, "attended" | "no_show")
        && matches!(from, "registered" | "attended" | "no_show")
        && matches!(event_status, "published" | "completed")
        && event_started
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Open one forum thread; it always starts `open` and
/// unpinned.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateCommunityThreadRequest {
    /// `general`, `study`, `career` or `announcement`
    /// (announcements: moderators/event managers only).
    pub category: String,
    /// Title, 1-200 characters.
    pub title: String,
    /// Body, 1-10000 characters.
    pub body: String,
}

/// Replace one thread. The author edits
/// category/title/body while the thread is `open`; a
/// moderator changes `status`/`pinned` (lock, hide,
/// unhide, pin) and never another author's words.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCommunityThreadRequest {
    pub category: String,
    pub title: String,
    pub body: String,
    /// `open`, `locked` or `hidden`; see the transition
    /// rule in the endpoint description.
    pub status: String,
    pub pinned: bool,
}

/// One community forum thread.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommunityThread {
    pub id: String,
    pub author_user_id: String,
    pub author_name: String,
    pub category: String,
    pub title: String,
    pub body: String,
    pub status: String,
    pub pinned: bool,
    /// Visible replies; hidden replies are counted only
    /// in the staff summary.
    pub reply_count: i64,
    pub last_activity_at: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCommunityThreadsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional category filter from the closed list.
    pub category: Option<String>,
    /// Optional status filter; `hidden` only ever
    /// returns rows for moderators.
    pub status: Option<String>,
    /// Free-text search over the title.
    pub q: Option<String>,
}

/// Reply to one open thread.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateCommunityReplyRequest {
    /// Body, 1-10000 characters.
    pub body: String,
}

/// Replace one reply. The author edits the body while
/// the reply is `visible` and the thread `open`; a
/// moderator toggles `status` between `visible` and
/// `hidden` and never edits another author's words.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCommunityReplyRequest {
    pub body: String,
    /// `visible` or `hidden`.
    pub status: String,
}

/// One reply on a community thread.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommunityReply {
    pub id: String,
    pub thread_id: String,
    pub author_user_id: String,
    pub author_name: String,
    pub body: String,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCommunityRepliesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// Create one event/workshop; it always starts as
/// `draft` with the caller as organizer.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateCommunityEventRequest {
    /// Title, 1-200 characters.
    pub title: String,
    /// Optional description, 1-5000 characters.
    pub description: Option<String>,
    /// Optional location, 1-500 characters.
    pub location: Option<String>,
    /// ISO 8601 with offset, minute-aligned, e.g.
    /// `2027-01-04T18:00:00+07:00`.
    pub starts_at: String,
    /// ISO 8601 with offset, after `startsAt`.
    pub ends_at: String,
    /// Optional seat cap, 1-100000; omitted means
    /// unlimited.
    pub capacity: Option<i64>,
}

/// Replace one event and move its status. Only the
/// organizer or a moderator-tier manager may edit;
/// `cancelled`/`completed` events no longer change.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCommunityEventRequest {
    pub title: String,
    pub description: Option<String>,
    pub location: Option<String>,
    pub starts_at: String,
    pub ends_at: String,
    pub capacity: Option<i64>,
    /// `draft`, `published`, `cancelled` or
    /// `completed`; see the transition rule in the
    /// endpoint description.
    pub status: String,
}

/// One community event/workshop with its registration
/// counts and the caller's own registration state.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommunityEvent {
    pub id: String,
    pub organizer_user_id: String,
    pub organizer_name: String,
    pub title: String,
    pub description: Option<String>,
    pub location: Option<String>,
    pub starts_at: String,
    pub ends_at: String,
    /// Seat cap; null means unlimited.
    pub capacity: Option<i64>,
    pub status: String,
    pub registered_count: i64,
    pub waitlisted_count: i64,
    pub attended_count: i64,
    pub no_show_count: i64,
    /// Free seats under the cap; null when unlimited.
    pub seats_remaining: Option<i64>,
    /// The caller's live registration id, if any.
    pub my_registration_id: Option<String>,
    /// The caller's live registration status, if any.
    pub my_registration_status: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCommunityEventsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional status filter; `draft` only ever
    /// returns rows for event managers.
    pub status: Option<String>,
    /// Free-text search over the title.
    pub q: Option<String>,
}

/// Mark attendance on one registration.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCommunityRegistrationRequest {
    /// `attended` or `no_show`.
    pub status: String,
}

/// One registration for a community event.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommunityEventRegistration {
    pub id: String,
    pub event_id: String,
    pub user_id: String,
    pub user_name: String,
    pub status: String,
    /// 1-based place in the waitlist; null unless
    /// `waitlisted`.
    pub waitlist_position: Option<i64>,
    pub registered_at: String,
    pub cancelled_at: Option<String>,
    pub attendance_marked_by: Option<String>,
    pub attendance_marked_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCommunityRegistrationsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional registration status filter.
    pub status: Option<String>,
}

/// Count of one status.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommunityStatusCount {
    pub status: String,
    pub count: i64,
}

/// Count of one thread category.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommunityCategoryCount {
    pub category: String,
    pub count: i64,
}

/// Whole-center community roll-up for staff.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommunitySummary {
    pub total_threads: i64,
    /// Zero-filled counts for all three thread
    /// statuses, hidden included (staff only).
    pub threads_by_status: Vec<CommunityStatusCount>,
    /// Zero-filled counts for all four categories.
    pub threads_by_category: Vec<CommunityCategoryCount>,
    pub total_replies: i64,
    pub hidden_reply_count: i64,
    pub total_events: i64,
    /// Zero-filled counts for all four event statuses.
    pub events_by_status: Vec<CommunityStatusCount>,
    /// Published events that have not ended yet.
    pub upcoming_event_count: i64,
    /// Zero-filled counts for all five registration
    /// statuses.
    pub registrations_by_status: Vec<CommunityStatusCount>,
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
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => Ok(Some(validate_choice(message, Some(value), allowed, "")?)),
    }
}

fn validate_required_text(
    message: &'static str,
    raw: &str,
    max_chars: usize,
) -> Result<String, ApiError> {
    let value = raw.trim();
    if value.is_empty() || value.chars().count() > max_chars {
        return Err(ApiError::validation(message));
    }
    Ok(value.to_string())
}

fn validate_optional_text(
    message: &'static str,
    raw: Option<String>,
    max_chars: usize,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => Ok(Some(validate_required_text(message, &value, max_chars)?)),
    }
}

fn validate_uuid(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

/// Days from civil date (Howard Hinnant's algorithm),
/// for ordering checks without a datetime crate.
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

/// Parses an ISO 8601 datetime with `Z` or `±HH:MM`
/// offset into epoch minutes, for ordering checks.
/// Seconds are accepted and must be zero so stored
/// event times stay minute-aligned.
fn parse_datetime_minutes(raw: &str, message: &'static str) -> Result<i64, ApiError> {
    let value = raw.trim();
    let parsed = (|| {
        let (date_part, rest) = value.split_once('T')?;
        let date: Vec<&str> = date_part.split('-').collect();
        if date.len() != 3 || date[0].len() != 4 || date[1].len() != 2 || date[2].len() != 2 {
            return None;
        }
        let year: i64 = date[0].parse().ok()?;
        let month: i64 = date[1].parse().ok()?;
        let day: i64 = date[2].parse().ok()?;
        if !(2000..=2100).contains(&year)
            || !(1..=12).contains(&month)
            || day < 1
            || day > days_in_month(year, month)
        {
            return None;
        }
        let parse_hh_mm = |text: &str| -> Option<i64> {
            let (hour, minute) = text.split_once(':')?;
            if hour.len() != 2 || minute.len() != 2 {
                return None;
            }
            let hour: i64 = hour.parse().ok()?;
            let minute: i64 = minute.parse().ok()?;
            if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) {
                return None;
            }
            Some(hour * 60 + minute)
        };
        let (time_part, offset_minutes) = if let Some(stripped) = rest.strip_suffix('Z') {
            (stripped, 0i64)
        } else {
            let sign_at = rest.rfind(['+', '-'])?;
            let (time, offset) = rest.split_at(sign_at);
            let sign: i64 = if offset.starts_with('-') { -1 } else { 1 };
            let offset = parse_hh_mm(&offset[1..])?;
            if offset > 14 * 60 {
                return None;
            }
            (time, sign * offset)
        };
        let segments: Vec<&str> = time_part.split(':').collect();
        let minutes = match segments.len() {
            2 => parse_hh_mm(time_part)?,
            3 => {
                if segments[2] != "00" {
                    return None;
                }
                parse_hh_mm(&format!("{}:{}", segments[0], segments[1]))?
            }
            _ => return None,
        };
        Some(days_from_civil(year, month, day) * 1440 + minutes - offset_minutes)
    })();
    parsed.ok_or_else(|| ApiError::validation(message))
}

struct ValidatedThread {
    category: String,
    title: String,
    body: String,
}

fn validate_thread_fields(
    category: String,
    title: &str,
    body: &str,
) -> Result<ValidatedThread, ApiError> {
    Ok(ValidatedThread {
        category: validate_choice(
            "category must be general, study, career or announcement.",
            Some(category),
            &THREAD_CATEGORIES,
            "general",
        )?,
        title: validate_required_text("title must be 1-200 characters.", title, 200)?,
        body: validate_required_text("body must be 1-10000 characters.", body, 10_000)?,
    })
}

struct ValidatedEvent {
    title: String,
    description: Option<String>,
    location: Option<String>,
    starts_at: String,
    ends_at: String,
    starts_minutes: i64,
    ends_minutes: i64,
    capacity: Option<i64>,
}

/// The event window is part of validation: ends after
/// starts, at most 31 days, capacity positive when set.
fn validate_event_fields(
    title: &str,
    description: Option<String>,
    location: Option<String>,
    starts_at: &str,
    ends_at: &str,
    capacity: Option<i64>,
) -> Result<ValidatedEvent, ApiError> {
    let starts_minutes = parse_datetime_minutes(
        starts_at,
        "startsAt must be ISO 8601 with offset, e.g. 2027-01-04T18:00:00+07:00.",
    )?;
    let ends_minutes = parse_datetime_minutes(
        ends_at,
        "endsAt must be ISO 8601 with offset, e.g. 2027-01-04T19:30:00+07:00.",
    )?;
    if ends_minutes <= starts_minutes {
        return Err(ApiError::validation("endsAt must be after startsAt."));
    }
    if ends_minutes - starts_minutes > 31 * 1440 {
        return Err(ApiError::validation("An event must last at most 31 days."));
    }
    if let Some(capacity) = capacity {
        if !(1..=100_000).contains(&capacity) {
            return Err(ApiError::validation(
                "capacity must be between 1 and 100000.",
            ));
        }
    }
    Ok(ValidatedEvent {
        title: validate_required_text("title must be 1-200 characters.", title, 200)?,
        description: validate_optional_text(
            "description must be 1-5000 characters.",
            description,
            5000,
        )?,
        location: validate_optional_text("location must be 1-500 characters.", location, 500)?,
        starts_at: starts_at.trim().to_string(),
        ends_at: ends_at.trim().to_string(),
        starts_minutes,
        ends_minutes,
        capacity,
    })
}

/// Zero-fills status counts so the board renders the
/// same shape whether or not a status has rows.
fn zero_fill_statuses(allowed: &[&str], rows: &[(String, i64)]) -> Vec<CommunityStatusCount> {
    allowed
        .iter()
        .map(|status| CommunityStatusCount {
            status: (*status).to_string(),
            count: rows
                .iter()
                .find(|(name, _)| name == status)
                .map_or(0, |(_, count)| *count),
        })
        .collect()
}

fn zero_fill_categories(rows: &[(String, i64)]) -> Vec<CommunityCategoryCount> {
    THREAD_CATEGORIES
        .iter()
        .map(|category| CommunityCategoryCount {
            category: (*category).to_string(),
            count: rows
                .iter()
                .find(|(name, _)| name == category)
                .map_or(0, |(_, count)| *count),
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

fn thread_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "COMMUNITY_THREAD_NOT_FOUND",
        "Community thread not found.",
    )
}

fn thread_locked() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "COMMUNITY_THREAD_LOCKED",
        "This community thread is locked or hidden and accepts no replies or edits.",
    )
}

fn thread_invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "COMMUNITY_THREAD_INVALID_TRANSITION",
        "This community thread cannot move to that status.",
    )
}

fn reply_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "COMMUNITY_REPLY_NOT_FOUND",
        "Community reply not found.",
    )
}

fn event_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "COMMUNITY_EVENT_NOT_FOUND",
        "Community event not found.",
    )
}

fn event_invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "COMMUNITY_EVENT_INVALID_TRANSITION",
        "This community event cannot move to that status.",
    )
}

fn event_not_open() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "COMMUNITY_EVENT_NOT_OPEN",
        "Registration is not open for this community event.",
    )
}

fn event_already_registered() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "COMMUNITY_EVENT_ALREADY_REGISTERED",
        "You already have a live registration for this event.",
    )
}

fn event_capacity_too_small() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "COMMUNITY_EVENT_CAPACITY_TOO_SMALL",
        "Capacity cannot go below the seats already taken.",
    )
}

fn registration_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "COMMUNITY_REGISTRATION_NOT_FOUND",
        "Community event registration not found.",
    )
}

fn registration_invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "COMMUNITY_REGISTRATION_INVALID_TRANSITION",
        "This registration cannot move to that status.",
    )
}

/// Maps a live unique-index race to the same 409 the
/// pre-check returns.
fn map_unique_error(error: sqlx::Error, conflict: fn() -> ApiError) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => conflict(),
        other => ApiError::from(other),
    }
}

struct Caller {
    authorized: Authorized,
    center_id: String,
    roles: Vec<String>,
}

impl Caller {
    fn has_role(&self, allowed: &[&str]) -> bool {
        self.roles
            .iter()
            .any(|role| allowed.contains(&role.as_str()))
    }

    fn is_moderator(&self) -> bool {
        self.has_role(&MODERATOR_ROLES)
    }

    fn is_event_manager(&self) -> bool {
        self.has_role(&EVENT_MANAGER_ROLES)
    }

    fn user_id(&self) -> &str {
        self.authorized.user_id()
    }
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
    let caller = Caller {
        authorized,
        center_id,
        roles,
    };
    if !caller.has_role(allowed_roles) {
        return Err(permission_denied());
    }
    Ok(caller)
}

/// Audit row inside the caller's transaction. Metadata
/// carries ids, category and status only -- never
/// titles, bodies, descriptions or locations.
async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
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
    .bind(actor_user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

const THREAD_SELECT: &str = "SELECT t.id::text AS id, \
    t.author_user_id::text AS author_user_id, \
    u.full_name AS author_name, t.category, t.title, \
    t.body, t.status, t.pinned, \
    (SELECT count(*) FROM community_replies r \
      WHERE r.thread_id = t.id AND r.deleted_at IS NULL \
        AND r.status = 'visible') AS reply_count, \
    t.last_activity_at::text AS last_activity_at, \
    t.created_at::text AS created_at, \
    t.updated_at::text AS updated_at \
    FROM community_threads t \
    JOIN users u ON u.id = t.author_user_id";

fn thread_from_row(row: &sqlx::postgres::PgRow) -> Result<CommunityThread, ApiError> {
    Ok(CommunityThread {
        id: row.try_get("id")?,
        author_user_id: row.try_get("author_user_id")?,
        author_name: row.try_get("author_name")?,
        category: row.try_get("category")?,
        title: row.try_get("title")?,
        body: row.try_get("body")?,
        status: row.try_get("status")?,
        pinned: row.try_get("pinned")?,
        reply_count: row.try_get("reply_count")?,
        last_activity_at: row.try_get("last_activity_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Fetches one thread visible to the caller: a hidden
/// thread exists only for moderators.
async fn fetch_thread(
    pool: &sqlx::PgPool,
    caller: &Caller,
    thread_id: &str,
) -> Result<CommunityThread, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{THREAD_SELECT} WHERE t.id = $1::uuid \
           AND t.center_id = $2::uuid AND t.deleted_at IS NULL \
           AND (t.status <> 'hidden' OR $3)"
    )))
    .bind(thread_id)
    .bind(&caller.center_id)
    .bind(caller.is_moderator())
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => thread_from_row(&row),
        None => Err(thread_not_found()),
    }
}

const REPLY_SELECT: &str = "SELECT r.id::text AS id, \
    r.thread_id::text AS thread_id, \
    r.author_user_id::text AS author_user_id, \
    u.full_name AS author_name, r.body, r.status, \
    r.created_at::text AS created_at, \
    r.updated_at::text AS updated_at \
    FROM community_replies r \
    JOIN users u ON u.id = r.author_user_id \
    JOIN community_threads t ON t.id = r.thread_id";

fn reply_from_row(row: &sqlx::postgres::PgRow) -> Result<CommunityReply, ApiError> {
    Ok(CommunityReply {
        id: row.try_get("id")?,
        thread_id: row.try_get("thread_id")?,
        author_user_id: row.try_get("author_user_id")?,
        author_name: row.try_get("author_name")?,
        body: row.try_get("body")?,
        status: row.try_get("status")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Fetches one reply visible to the caller: a hidden
/// reply, or any reply of a hidden thread, exists only
/// for moderators.
async fn fetch_reply(
    pool: &sqlx::PgPool,
    caller: &Caller,
    reply_id: &str,
) -> Result<CommunityReply, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{REPLY_SELECT} WHERE r.id = $1::uuid \
           AND r.center_id = $2::uuid AND r.deleted_at IS NULL \
           AND t.deleted_at IS NULL \
           AND ($3 OR (r.status = 'visible' \
                       AND t.status <> 'hidden'))"
    )))
    .bind(reply_id)
    .bind(&caller.center_id)
    .bind(caller.is_moderator())
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => reply_from_row(&row),
        None => Err(reply_not_found()),
    }
}

/// Event select with the caller's own registration
/// folded in; `caller_param` is the positional index
/// the caller user id is bound at.
fn event_select(caller_param: usize) -> String {
    format!(
        "SELECT e.id::text AS id, \
            e.organizer_user_id::text AS organizer_user_id, \
            u.full_name AS organizer_name, e.title, \
            e.description, e.location, \
            e.starts_at::text AS starts_at, \
            e.ends_at::text AS ends_at, \
            extract(epoch FROM e.starts_at)::bigint \
                AS starts_epoch, \
            extract(epoch FROM e.ends_at)::bigint \
                AS ends_epoch, \
            e.capacity, e.status, \
            (SELECT count(*) \
               FROM community_event_registrations r \
              WHERE r.event_id = e.id \
                AND r.deleted_at IS NULL \
                AND r.status = 'registered') \
                AS registered_count, \
            (SELECT count(*) \
               FROM community_event_registrations r \
              WHERE r.event_id = e.id \
                AND r.deleted_at IS NULL \
                AND r.status = 'waitlisted') \
                AS waitlisted_count, \
            (SELECT count(*) \
               FROM community_event_registrations r \
              WHERE r.event_id = e.id \
                AND r.deleted_at IS NULL \
                AND r.status = 'attended') \
                AS attended_count, \
            (SELECT count(*) \
               FROM community_event_registrations r \
              WHERE r.event_id = e.id \
                AND r.deleted_at IS NULL \
                AND r.status = 'no_show') \
                AS no_show_count, \
            (SELECT r.id::text \
               FROM community_event_registrations r \
              WHERE r.event_id = e.id \
                AND r.user_id = ${caller_param}::uuid \
                AND r.deleted_at IS NULL \
                AND r.status <> 'cancelled') \
                AS my_registration_id, \
            (SELECT r.status \
               FROM community_event_registrations r \
              WHERE r.event_id = e.id \
                AND r.user_id = ${caller_param}::uuid \
                AND r.deleted_at IS NULL \
                AND r.status <> 'cancelled') \
                AS my_registration_status, \
            e.created_at::text AS created_at, \
            e.updated_at::text AS updated_at \
         FROM community_events e \
         JOIN users u ON u.id = e.organizer_user_id"
    )
}

struct EventRow {
    event: CommunityEvent,
    starts_epoch: i64,
    ends_epoch: i64,
}

fn event_from_row(row: &sqlx::postgres::PgRow) -> Result<EventRow, ApiError> {
    let capacity = row.try_get::<Option<i32>, _>("capacity")?.map(i64::from);
    let registered_count: i64 = row.try_get("registered_count")?;
    let attended_count: i64 = row.try_get("attended_count")?;
    let no_show_count: i64 = row.try_get("no_show_count")?;
    let seats_taken = registered_count + attended_count + no_show_count;
    Ok(EventRow {
        event: CommunityEvent {
            id: row.try_get("id")?,
            organizer_user_id: row.try_get("organizer_user_id")?,
            organizer_name: row.try_get("organizer_name")?,
            title: row.try_get("title")?,
            description: row.try_get("description")?,
            location: row.try_get("location")?,
            starts_at: row.try_get("starts_at")?,
            ends_at: row.try_get("ends_at")?,
            capacity,
            status: row.try_get("status")?,
            registered_count,
            waitlisted_count: row.try_get("waitlisted_count")?,
            attended_count,
            no_show_count,
            seats_remaining: seats_remaining(capacity, seats_taken),
            my_registration_id: row.try_get("my_registration_id")?,
            my_registration_status: row.try_get("my_registration_status")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        },
        starts_epoch: row.try_get("starts_epoch")?,
        ends_epoch: row.try_get("ends_epoch")?,
    })
}

/// Fetches one event visible to the caller: a draft
/// exists only for event managers.
async fn fetch_event(
    pool: &sqlx::PgPool,
    caller: &Caller,
    event_id: &str,
) -> Result<EventRow, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{} WHERE e.id = $1::uuid \
           AND e.center_id = $2::uuid AND e.deleted_at IS NULL \
           AND (e.status <> 'draft' OR $4)",
        event_select(3)
    )))
    .bind(event_id)
    .bind(&caller.center_id)
    .bind(caller.user_id())
    .bind(caller.is_event_manager())
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => event_from_row(&row),
        None => Err(event_not_found()),
    }
}

const REGISTRATION_SELECT: &str = "SELECT r.id::text AS id, \
    r.event_id::text AS event_id, \
    r.user_id::text AS user_id, \
    u.full_name AS user_name, r.status, \
    CASE WHEN r.status = 'waitlisted' THEN \
        (SELECT count(*) \
           FROM community_event_registrations w \
          WHERE w.event_id = r.event_id \
            AND w.deleted_at IS NULL \
            AND w.status = 'waitlisted' \
            AND (w.registered_at < r.registered_at \
                 OR (w.registered_at = r.registered_at \
                     AND w.id <= r.id))) \
    END AS waitlist_position, \
    r.registered_at::text AS registered_at, \
    r.cancelled_at::text AS cancelled_at, \
    r.attendance_marked_by::text AS attendance_marked_by, \
    r.attendance_marked_at::text AS attendance_marked_at, \
    r.created_at::text AS created_at, \
    r.updated_at::text AS updated_at \
    FROM community_event_registrations r \
    JOIN users u ON u.id = r.user_id";

fn registration_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<CommunityEventRegistration, ApiError> {
    Ok(CommunityEventRegistration {
        id: row.try_get("id")?,
        event_id: row.try_get("event_id")?,
        user_id: row.try_get("user_id")?,
        user_name: row.try_get("user_name")?,
        status: row.try_get("status")?,
        waitlist_position: row.try_get("waitlist_position")?,
        registered_at: row.try_get("registered_at")?,
        cancelled_at: row.try_get("cancelled_at")?,
        attendance_marked_by: row.try_get("attendance_marked_by")?,
        attendance_marked_at: row.try_get("attendance_marked_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_registration(
    pool: &sqlx::PgPool,
    center_id: &str,
    registration_id: &str,
) -> Result<CommunityEventRegistration, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{REGISTRATION_SELECT} WHERE r.id = $1::uuid \
           AND r.center_id = $2::uuid AND r.deleted_at IS NULL"
    )))
    .bind(registration_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => registration_from_row(&row),
        None => Err(registration_not_found()),
    }
}

/// Seats currently taken on an event: registered plus
/// attendance-marked registrations keep their seat.
async fn seats_taken_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    event_id: &str,
) -> Result<i64, ApiError> {
    let taken = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM community_event_registrations \
         WHERE event_id = $1::uuid AND deleted_at IS NULL \
           AND status IN ('registered', 'attended', 'no_show')",
    )
    .bind(event_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(taken)
}

/// Promotes the earliest waitlisted registrations while
/// seats are free, inside the caller's transaction
/// (the event row is already locked by the caller).
/// Each promotion is audited; no notification is sent
/// in this slice.
async fn promote_waitlist_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    event_id: &str,
    capacity: Option<i64>,
) -> Result<(), ApiError> {
    loop {
        let taken = seats_taken_tx(tx, event_id).await?;
        if registration_decision(capacity, taken) != "registered" {
            return Ok(());
        }
        let next = sqlx::query(
            "SELECT id::text AS id, user_id::text AS user_id \
             FROM community_event_registrations \
             WHERE event_id = $1::uuid AND deleted_at IS NULL \
               AND status = 'waitlisted' \
             ORDER BY registered_at ASC, id ASC \
             LIMIT 1 FOR UPDATE",
        )
        .bind(event_id)
        .fetch_optional(&mut **tx)
        .await?;
        let Some(next) = next else {
            return Ok(());
        };
        let registration_id: String = next.try_get("id")?;
        let user_id: String = next.try_get("user_id")?;
        sqlx::query(
            "UPDATE community_event_registrations \
             SET status = 'registered', \
                 updated_by = $2::uuid, updated_at = now() \
             WHERE id = $1::uuid AND deleted_at IS NULL",
        )
        .bind(&registration_id)
        .bind(caller.user_id())
        .execute(&mut **tx)
        .await?;
        audit_tx(
            tx,
            &caller.center_id,
            caller.user_id(),
            "community.event_registration_promoted",
            "community_event_registration",
            &registration_id,
            serde_json::json!({
                "eventId": event_id,
                "userId": user_id,
                "status": "registered",
            }),
        )
        .await?;
    }
}

// ---------------------------------------------------------------------
// Endpoints: forum threads and replies
// ---------------------------------------------------------------------

/// `POST /api/v1/community/threads` — open one thread.
#[utoipa::path(
    post,
    path = "/api/v1/community/threads",
    tag = "community",
    description = "Open one community forum thread (phase 4, feature 58, issue #37) in category general/study/career/announcement, starting open and unpinned: title 1-200 characters, body 1-10000. Only moderators and event managers may post an announcement; anyone else answers 403 PERMISSION_DENIED. No notification is sent. Requires permission community:post (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA/STUDENT).",
    request_body = CreateCommunityThreadRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created; the thread", body = Envelope<CommunityThread>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_community_thread(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateCommunityThreadRequest>,
) -> Result<(StatusCode, Json<Envelope<CommunityThread>>), ApiError> {
    let caller = authorize(&state, &headers, "community:post", &MEMBER_ROLES).await?;
    let thread = validate_thread_fields(request.category, &request.title, &request.body)?;
    if !announcement_allowed(
        &thread.category,
        caller.is_moderator(),
        caller.is_event_manager(),
    ) {
        return Err(permission_denied());
    }

    let mut tx = state.pool.begin().await?;
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO community_threads \
             (center_id, author_user_id, category, title, \
              body, status, pinned, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, 'open', \
                 FALSE, $2::uuid, $2::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(caller.user_id())
    .bind(&thread.category)
    .bind(&thread.title)
    .bind(&thread.body)
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.user_id(),
        "community.thread_created",
        "community_thread",
        &id,
        serde_json::json!({ "category": thread.category, "status": "open" }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_thread(&state.pool, &caller, &id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/community/threads` — pinned first, then
/// most recent activity.
#[utoipa::path(
    get,
    path = "/api/v1/community/threads",
    tag = "community",
    description = "List community forum threads (phase 4, feature 58), pinned first then most recent activity, paginated page/perPage (default 20, max 100), with optional category and status filters and a free-text q search over the title. Hidden threads are listed only for moderators. Each row carries the visible reply count. Requires permission community:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA/STUDENT).",
    params(ListCommunityThreadsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of threads with pagination meta", body = Envelope<Vec<CommunityThread>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_community_threads(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListCommunityThreadsQuery>,
) -> Result<Json<Envelope<Vec<CommunityThread>>>, ApiError> {
    let caller = authorize(&state, &headers, "community:read", &MEMBER_ROLES).await?;
    let category_filter = validate_optional_choice(
        "category must be general, study, career or announcement.",
        query.category,
        &THREAD_CATEGORIES,
    )?;
    let status_filter = validate_optional_choice(
        "status must be open, locked or hidden.",
        query.status,
        &THREAD_STATUSES,
    )?;
    let search = validate_optional_text("q must be at most 200 characters.", query.q, 200)?
        .map(|text| format!("%{}%", text.to_lowercase()));
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM community_threads t \
         WHERE t.center_id = $1::uuid AND t.deleted_at IS NULL \
           AND (t.status <> 'hidden' OR $2) \
           AND ($3::text IS NULL OR t.category = $3) \
           AND ($4::text IS NULL OR t.status = $4) \
           AND ($5::text IS NULL OR lower(t.title) LIKE $5)",
    )
    .bind(&caller.center_id)
    .bind(caller.is_moderator())
    .bind(category_filter.as_deref())
    .bind(status_filter.as_deref())
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{THREAD_SELECT} \
         WHERE t.center_id = $1::uuid AND t.deleted_at IS NULL \
           AND (t.status <> 'hidden' OR $2) \
           AND ($3::text IS NULL OR t.category = $3) \
           AND ($4::text IS NULL OR t.status = $4) \
           AND ($5::text IS NULL OR lower(t.title) LIKE $5) \
         ORDER BY t.pinned DESC, t.last_activity_at DESC, \
                  t.id DESC \
         LIMIT $6 OFFSET $7"
    )))
    .bind(&caller.center_id)
    .bind(caller.is_moderator())
    .bind(category_filter.as_deref())
    .bind(status_filter.as_deref())
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let threads = rows
        .iter()
        .map(thread_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(threads, page_meta(page, per_page, total)))
}

/// `GET /api/v1/community/threads/{id}` — one thread.
#[utoipa::path(
    get,
    path = "/api/v1/community/threads/{id}",
    tag = "community",
    description = "Read one community forum thread (phase 4, feature 58) with its visible reply count. A thread of another center, or a hidden thread for a non-moderator, answers 404 COMMUNITY_THREAD_NOT_FOUND. Requires permission community:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA/STUDENT).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The thread", body = Envelope<CommunityThread>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_community_thread(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<CommunityThread>>, ApiError> {
    let caller = authorize(&state, &headers, "community:read", &MEMBER_ROLES).await?;
    let thread_id = validate_uuid("community thread id must be a UUID.", &id)?;
    let thread = fetch_thread(&state.pool, &caller, &thread_id).await?;
    Ok(Envelope::ok(thread))
}

/// `PUT /api/v1/community/threads/{id}` — author edit
/// or moderator lock/pin/hide.
#[utoipa::path(
    put,
    path = "/api/v1/community/threads/{id}",
    tag = "community",
    description = "Replace one community forum thread (phase 4, feature 58). The author edits category/title/body only while the thread is open (a locked thread answers 422 COMMUNITY_THREAD_LOCKED) and cannot change status or pinned; a moderator changes status/pinned -- open locks or hides, locked reopens or hides, hidden unhides to open, any other move answers 422 COMMUNITY_THREAD_INVALID_TRANSITION -- and never edits another author's words. Moving a thread into the announcement category needs a moderator or event manager. Another center's thread, or a hidden thread for a non-moderator, answers 404 COMMUNITY_THREAD_NOT_FOUND; a caller who is neither author nor moderator answers 403 PERMISSION_DENIED. Requires permission community:post (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA/STUDENT), moderation additionally community:moderate roles.",
    request_body = UpdateCommunityThreadRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated; the thread", body = Envelope<CommunityThread>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_community_thread(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<UpdateCommunityThreadRequest>,
) -> Result<Json<Envelope<CommunityThread>>, ApiError> {
    let caller = authorize(&state, &headers, "community:post", &MEMBER_ROLES).await?;
    let thread_id = validate_uuid("community thread id must be a UUID.", &id)?;
    let next_status = validate_choice(
        "status must be open, locked or hidden.",
        Some(request.status),
        &THREAD_STATUSES,
        "open",
    )?;
    let thread = validate_thread_fields(request.category, &request.title, &request.body)?;
    let current = fetch_thread(&state.pool, &caller, &thread_id).await?;
    let is_author = current.author_user_id == caller.user_id();
    let is_moderator = caller.is_moderator();
    if !is_author && !is_moderator {
        return Err(permission_denied());
    }
    let content_change = thread.category != current.category
        || thread.title != current.title
        || thread.body != current.body;
    if content_change && !is_author {
        // Moderators lock, pin and hide; they never
        // rewrite another author's words.
        return Err(permission_denied());
    }
    if (next_status != current.status || request.pinned != current.pinned) && !is_moderator {
        return Err(permission_denied());
    }
    if content_change && current.status != "open" {
        return Err(thread_locked());
    }
    if thread.category != current.category
        && !announcement_allowed(&thread.category, is_moderator, caller.is_event_manager())
    {
        return Err(permission_denied());
    }
    if !valid_thread_transition(&current.status, &next_status) {
        return Err(thread_invalid_transition());
    }

    let mut tx = state.pool.begin().await?;
    // Lock the row and re-check the status inside the
    // transaction so an edit cannot race a lock/hide.
    let locked = sqlx::query(
        "SELECT status, author_user_id::text AS author_user_id \
         FROM community_threads \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&thread_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked) = locked else {
        return Err(thread_not_found());
    };
    let locked_status: String = locked.try_get("status")?;
    if locked_status == "hidden" && !is_moderator {
        return Err(thread_not_found());
    }
    if content_change && locked_status != "open" {
        return Err(thread_locked());
    }
    if !valid_thread_transition(&locked_status, &next_status) {
        return Err(thread_invalid_transition());
    }
    sqlx::query(
        "UPDATE community_threads \
         SET category = $3, title = $4, body = $5, \
             status = $6, pinned = $7, \
             updated_by = $8::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&thread_id)
    .bind(&caller.center_id)
    .bind(&thread.category)
    .bind(&thread.title)
    .bind(&thread.body)
    .bind(&next_status)
    .bind(request.pinned)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.user_id(),
        if is_moderator && !is_author {
            "community.thread_moderated"
        } else {
            "community.thread_updated"
        },
        "community_thread",
        &thread_id,
        serde_json::json!({
            "category": thread.category,
            "fromStatus": locked_status,
            "toStatus": next_status,
            "pinned": request.pinned,
        }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_thread(&state.pool, &caller, &thread_id).await?;
    Ok(Envelope::ok(updated))
}

/// `POST /api/v1/community/threads/{id}/replies` —
/// reply to one open thread.
#[utoipa::path(
    post,
    path = "/api/v1/community/threads/{id}/replies",
    tag = "community",
    description = "Reply to one community forum thread (phase 4, feature 58): body 1-10000 characters, starting visible, and the thread's last activity moves to now. A locked or hidden thread answers 422 COMMUNITY_THREAD_LOCKED; another center's thread, or a hidden thread for a non-moderator, answers 404 COMMUNITY_THREAD_NOT_FOUND. No notification is sent. Requires permission community:post (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA/STUDENT).",
    request_body = CreateCommunityReplyRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created; the reply", body = Envelope<CommunityReply>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_community_reply(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<CreateCommunityReplyRequest>,
) -> Result<(StatusCode, Json<Envelope<CommunityReply>>), ApiError> {
    let caller = authorize(&state, &headers, "community:post", &MEMBER_ROLES).await?;
    let thread_id = validate_uuid("community thread id must be a UUID.", &id)?;
    let body = validate_required_text("body must be 1-10000 characters.", &request.body, 10_000)?;
    let thread = fetch_thread(&state.pool, &caller, &thread_id).await?;
    if thread.status != "open" {
        return Err(thread_locked());
    }

    let mut tx = state.pool.begin().await?;
    // Lock the thread so a reply cannot race a lock.
    let locked_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM community_threads \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&thread_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked_status) = locked_status else {
        return Err(thread_not_found());
    };
    if locked_status == "hidden" && !caller.is_moderator() {
        return Err(thread_not_found());
    }
    if locked_status != "open" {
        return Err(thread_locked());
    }
    let reply_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO community_replies \
             (center_id, thread_id, author_user_id, body, \
              status, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, \
                 'visible', $3::uuid, $3::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&thread_id)
    .bind(caller.user_id())
    .bind(&body)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE community_threads \
         SET last_activity_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&thread_id)
    .bind(&caller.center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.user_id(),
        "community.reply_created",
        "community_reply",
        &reply_id,
        serde_json::json!({ "threadId": thread_id, "status": "visible" }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_reply(&state.pool, &caller, &reply_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/community/threads/{id}/replies` — the
/// replies of one thread, oldest first.
#[utoipa::path(
    get,
    path = "/api/v1/community/threads/{id}/replies",
    tag = "community",
    description = "List the replies of one community forum thread (phase 4, feature 58), oldest first, paginated page/perPage (default 20, max 100). Hidden replies are listed only for moderators. Another center's thread, or a hidden thread for a non-moderator, answers 404 COMMUNITY_THREAD_NOT_FOUND. Requires permission community:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA/STUDENT).",
    params(ListCommunityRepliesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of replies with pagination meta", body = Envelope<Vec<CommunityReply>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_community_replies(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<ListCommunityRepliesQuery>,
) -> Result<Json<Envelope<Vec<CommunityReply>>>, ApiError> {
    let caller = authorize(&state, &headers, "community:read", &MEMBER_ROLES).await?;
    let thread_id = validate_uuid("community thread id must be a UUID.", &id)?;
    fetch_thread(&state.pool, &caller, &thread_id).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM community_replies r \
         WHERE r.thread_id = $1::uuid \
           AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL \
           AND (r.status = 'visible' OR $3)",
    )
    .bind(&thread_id)
    .bind(&caller.center_id)
    .bind(caller.is_moderator())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{REPLY_SELECT} \
         WHERE r.thread_id = $1::uuid \
           AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL \
           AND (r.status = 'visible' OR $3) \
         ORDER BY r.created_at ASC, r.id ASC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&thread_id)
    .bind(&caller.center_id)
    .bind(caller.is_moderator())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let replies = rows
        .iter()
        .map(reply_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(replies, page_meta(page, per_page, total)))
}

/// `PUT /api/v1/community/replies/{id}` — author edit
/// or moderator hide/unhide.
#[utoipa::path(
    put,
    path = "/api/v1/community/replies/{id}",
    tag = "community",
    description = "Replace one community reply (phase 4, feature 58). The author edits the body only while the reply is visible and its thread open (otherwise 422 COMMUNITY_THREAD_LOCKED) and cannot change status; a moderator toggles status between visible and hidden and never edits another author's words. Another center's reply, a hidden reply for a non-moderator, or a reply of a hidden thread for a non-moderator answers 404 COMMUNITY_REPLY_NOT_FOUND; a caller who is neither author nor moderator answers 403 PERMISSION_DENIED. Requires permission community:post (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA/STUDENT), moderation additionally community:moderate roles.",
    request_body = UpdateCommunityReplyRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated; the reply", body = Envelope<CommunityReply>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_community_reply(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<UpdateCommunityReplyRequest>,
) -> Result<Json<Envelope<CommunityReply>>, ApiError> {
    let caller = authorize(&state, &headers, "community:post", &MEMBER_ROLES).await?;
    let reply_id = validate_uuid("community reply id must be a UUID.", &id)?;
    let next_status = validate_choice(
        "status must be visible or hidden.",
        Some(request.status),
        &REPLY_STATUSES,
        "visible",
    )?;
    let body = validate_required_text("body must be 1-10000 characters.", &request.body, 10_000)?;
    let current = fetch_reply(&state.pool, &caller, &reply_id).await?;
    let thread = fetch_thread(&state.pool, &caller, &current.thread_id)
        .await
        .map_err(|_| reply_not_found())?;
    let is_author = current.author_user_id == caller.user_id();
    let is_moderator = caller.is_moderator();
    if !is_author && !is_moderator {
        return Err(permission_denied());
    }
    if body != current.body && !is_author {
        return Err(permission_denied());
    }
    if next_status != current.status && !is_moderator {
        return Err(permission_denied());
    }
    if body != current.body && (current.status != "visible" || thread.status != "open") {
        return Err(thread_locked());
    }
    if !valid_reply_transition(&current.status, &next_status) {
        return Err(thread_invalid_transition());
    }

    let mut tx = state.pool.begin().await?;
    // Lock the reply and re-check its status inside the
    // transaction so an edit cannot race a hide.
    let locked_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM community_replies \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&reply_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked_status) = locked_status else {
        return Err(reply_not_found());
    };
    if locked_status == "hidden" && !is_moderator {
        return Err(reply_not_found());
    }
    if body != current.body && locked_status != "visible" {
        return Err(thread_locked());
    }
    sqlx::query(
        "UPDATE community_replies \
         SET body = $3, status = $4, \
             updated_by = $5::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&reply_id)
    .bind(&caller.center_id)
    .bind(&body)
    .bind(&next_status)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.user_id(),
        if is_moderator && !is_author {
            "community.reply_moderated"
        } else {
            "community.reply_updated"
        },
        "community_reply",
        &reply_id,
        serde_json::json!({
            "threadId": current.thread_id,
            "fromStatus": locked_status,
            "toStatus": next_status,
        }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_reply(&state.pool, &caller, &reply_id).await?;
    Ok(Envelope::ok(updated))
}

// ---------------------------------------------------------------------
// Endpoints: events, registrations and summary
// ---------------------------------------------------------------------

/// `POST /api/v1/community/events` — open one draft
/// event/workshop.
#[utoipa::path(
    post,
    path = "/api/v1/community/events",
    tag = "community",
    description = "Create one community event/workshop (phase 4, feature 58, issue #37) as draft with the caller as organizer: title 1-200 characters, optional description/location, startsAt/endsAt ISO 8601 with offset (minute-aligned, ends after starts, at most 31 days), optional capacity 1-100000 (omitted means unlimited). A draft is visible only to event managers until published. Requires permission community-events:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER).",
    request_body = CreateCommunityEventRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created; the event", body = Envelope<CommunityEvent>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_community_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateCommunityEventRequest>,
) -> Result<(StatusCode, Json<Envelope<CommunityEvent>>), ApiError> {
    let caller = authorize(
        &state,
        &headers,
        "community-events:manage",
        &EVENT_MANAGER_ROLES,
    )
    .await?;
    let event = validate_event_fields(
        &request.title,
        request.description,
        request.location,
        &request.starts_at,
        &request.ends_at,
        request.capacity,
    )?;

    let mut tx = state.pool.begin().await?;
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO community_events \
             (center_id, organizer_user_id, title, \
              description, location, starts_at, ends_at, \
              capacity, status, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, \
                 $6::timestamptz, $7::timestamptz, $8, \
                 'draft', $2::uuid, $2::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(caller.user_id())
    .bind(&event.title)
    .bind(event.description.as_deref())
    .bind(event.location.as_deref())
    .bind(&event.starts_at)
    .bind(&event.ends_at)
    .bind(event.capacity.map(|cap| i32::try_from(cap).unwrap_or(0)))
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.user_id(),
        "community.event_created",
        "community_event",
        &id,
        serde_json::json!({ "status": "draft", "capacity": event.capacity }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_event(&state.pool, &caller, &id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created.event)))
}

/// `GET /api/v1/community/events` — soonest first.
#[utoipa::path(
    get,
    path = "/api/v1/community/events",
    tag = "community",
    description = "List community events/workshops (phase 4, feature 58), soonest first, paginated page/perPage (default 20, max 100), with an optional status filter and a free-text q search over the title. Drafts are listed only for event managers. Each row carries registration counts, seats remaining and the caller's own registration state. Requires permission community:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA/STUDENT).",
    params(ListCommunityEventsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of events with pagination meta", body = Envelope<Vec<CommunityEvent>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_community_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListCommunityEventsQuery>,
) -> Result<Json<Envelope<Vec<CommunityEvent>>>, ApiError> {
    let caller = authorize(&state, &headers, "community:read", &MEMBER_ROLES).await?;
    let status_filter = validate_optional_choice(
        "status must be draft, published, cancelled or completed.",
        query.status,
        &EVENT_STATUSES,
    )?;
    let search = validate_optional_text("q must be at most 200 characters.", query.q, 200)?
        .map(|text| format!("%{}%", text.to_lowercase()));
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM community_events e \
         WHERE e.center_id = $1::uuid AND e.deleted_at IS NULL \
           AND (e.status <> 'draft' OR $2) \
           AND ($3::text IS NULL OR e.status = $3) \
           AND ($4::text IS NULL OR lower(e.title) LIKE $4)",
    )
    .bind(&caller.center_id)
    .bind(caller.is_event_manager())
    .bind(status_filter.as_deref())
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{} \
         WHERE e.center_id = $1::uuid AND e.deleted_at IS NULL \
           AND (e.status <> 'draft' OR $2) \
           AND ($3::text IS NULL OR e.status = $3) \
           AND ($4::text IS NULL OR lower(e.title) LIKE $4) \
         ORDER BY e.starts_at ASC, e.id ASC \
         LIMIT $6 OFFSET $7",
        event_select(5)
    )))
    .bind(&caller.center_id)
    .bind(caller.is_event_manager())
    .bind(status_filter.as_deref())
    .bind(search.as_deref())
    .bind(caller.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let events = rows
        .iter()
        .map(|row| event_from_row(row).map(|found| found.event))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(events, page_meta(page, per_page, total)))
}

/// `GET /api/v1/community/events/{id}` — one event.
#[utoipa::path(
    get,
    path = "/api/v1/community/events/{id}",
    tag = "community",
    description = "Read one community event/workshop (phase 4, feature 58) with its registration counts, seats remaining and the caller's own registration state. An event of another center, or a draft for a non-manager, answers 404 COMMUNITY_EVENT_NOT_FOUND. Requires permission community:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA/STUDENT).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The event", body = Envelope<CommunityEvent>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_community_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<CommunityEvent>>, ApiError> {
    let caller = authorize(&state, &headers, "community:read", &MEMBER_ROLES).await?;
    let event_id = validate_uuid("community event id must be a UUID.", &id)?;
    let found = fetch_event(&state.pool, &caller, &event_id).await?;
    Ok(Envelope::ok(found.event))
}

/// `PUT /api/v1/community/events/{id}` — replace one
/// event and move its status.
#[utoipa::path(
    put,
    path = "/api/v1/community/events/{id}",
    tag = "community",
    description = "Replace one community event/workshop (phase 4, feature 58) and move its status: draft publishes (only before it ends) or cancels, published cancels or completes (only after it starts), cancelled/completed are terminal and no longer change -- any other move answers 422 COMMUNITY_EVENT_INVALID_TRANSITION. Only the organizer or a moderator-tier manager (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR) may edit. Capacity cannot go below the seats already taken (422 COMMUNITY_EVENT_CAPACITY_TOO_SMALL); growing capacity or lifting the cap promotes the earliest waitlisted registrations while seats are free. Another center's event answers 404 COMMUNITY_EVENT_NOT_FOUND. Requires permission community-events:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER).",
    request_body = UpdateCommunityEventRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated; the event", body = Envelope<CommunityEvent>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_community_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<UpdateCommunityEventRequest>,
) -> Result<Json<Envelope<CommunityEvent>>, ApiError> {
    let caller = authorize(
        &state,
        &headers,
        "community-events:manage",
        &EVENT_MANAGER_ROLES,
    )
    .await?;
    let event_id = validate_uuid("community event id must be a UUID.", &id)?;
    let next_status = validate_choice(
        "status must be draft, published, cancelled or completed.",
        Some(request.status),
        &EVENT_STATUSES,
        "draft",
    )?;
    let event = validate_event_fields(
        &request.title,
        request.description,
        request.location,
        &request.starts_at,
        &request.ends_at,
        request.capacity,
    )?;
    let current = fetch_event(&state.pool, &caller, &event_id).await?;
    if current.event.organizer_user_id != caller.user_id() && !caller.is_moderator() {
        return Err(permission_denied());
    }
    if matches!(current.event.status.as_str(), "cancelled" | "completed") {
        let unchanged = next_status == current.event.status
            && event.title == current.event.title
            && event.description == current.event.description
            && event.location == current.event.location
            && event.starts_minutes * 60 == current.starts_epoch
            && event.ends_minutes * 60 == current.ends_epoch
            && event.capacity == current.event.capacity;
        if unchanged {
            return Ok(Envelope::ok(current.event));
        }
        return Err(event_invalid_transition());
    }
    if !valid_event_transition(&current.event.status, &next_status) {
        return Err(event_invalid_transition());
    }
    let now_epoch = sqlx::query_scalar::<_, i64>("SELECT extract(epoch FROM now())::bigint")
        .fetch_one(&state.pool)
        .await?;
    if next_status == "published"
        && current.event.status != "published"
        && event.ends_minutes * 60 <= now_epoch
    {
        return Err(event_invalid_transition());
    }
    if next_status == "completed" && event.starts_minutes * 60 > now_epoch {
        return Err(event_invalid_transition());
    }

    let mut tx = state.pool.begin().await?;
    // Lock the event so capacity, promotion and the
    // status move cannot race a registration.
    let locked_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM community_events \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&event_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked_status) = locked_status else {
        return Err(event_not_found());
    };
    if !valid_event_transition(&locked_status, &next_status)
        || matches!(locked_status.as_str(), "cancelled" | "completed")
    {
        return Err(event_invalid_transition());
    }
    if let Some(capacity) = event.capacity {
        if capacity < seats_taken_tx(&mut tx, &event_id).await? {
            return Err(event_capacity_too_small());
        }
    }
    sqlx::query(
        "UPDATE community_events \
         SET title = $3, description = $4, location = $5, \
             starts_at = $6::timestamptz, \
             ends_at = $7::timestamptz, capacity = $8, \
             status = $9, \
             published_at = CASE \
                 WHEN $9 = 'published' AND $10 <> 'published' \
                 THEN now() ELSE published_at END, \
             cancelled_at = CASE \
                 WHEN $9 = 'cancelled' AND $10 <> 'cancelled' \
                 THEN now() ELSE cancelled_at END, \
             completed_at = CASE \
                 WHEN $9 = 'completed' AND $10 <> 'completed' \
                 THEN now() ELSE completed_at END, \
             updated_by = $11::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&event_id)
    .bind(&caller.center_id)
    .bind(&event.title)
    .bind(event.description.as_deref())
    .bind(event.location.as_deref())
    .bind(&event.starts_at)
    .bind(&event.ends_at)
    .bind(event.capacity.map(|cap| i32::try_from(cap).unwrap_or(0)))
    .bind(&next_status)
    .bind(&locked_status)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.user_id(),
        "community.event_updated",
        "community_event",
        &event_id,
        serde_json::json!({
            "fromStatus": locked_status,
            "toStatus": next_status,
            "capacity": event.capacity,
        }),
    )
    .await?;
    if next_status == "published" && event.ends_minutes * 60 > now_epoch {
        promote_waitlist_tx(&mut tx, &caller, &event_id, event.capacity).await?;
    }
    tx.commit().await?;

    let updated = fetch_event(&state.pool, &caller, &event_id).await?;
    Ok(Envelope::ok(updated.event))
}

/// `POST /api/v1/community/events/{id}/register` —
/// register the caller, or waitlist them when full.
#[utoipa::path(
    post,
    path = "/api/v1/community/events/{id}/register",
    tag = "community",
    description = "Register the caller for one community event/workshop (phase 4, feature 58): registered while a seat is free (or capacity is unlimited), otherwise waitlisted in registration order with a 1-based waitlistPosition. Only a published event that has not ended accepts registrations; draft, cancelled, completed and ended events answer 422 COMMUNITY_EVENT_NOT_OPEN. A second live registration answers 409 COMMUNITY_EVENT_ALREADY_REGISTERED. Another center's event, or a draft for a non-manager, answers 404 COMMUNITY_EVENT_NOT_FOUND. Registering enrolls the caller in no class and charges nothing. Requires permission community:post (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA/STUDENT).",
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created; the registration", body = Envelope<CommunityEventRegistration>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn register_community_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Envelope<CommunityEventRegistration>>), ApiError> {
    let caller = authorize(&state, &headers, "community:post", &MEMBER_ROLES).await?;
    let event_id = validate_uuid("community event id must be a UUID.", &id)?;
    fetch_event(&state.pool, &caller, &event_id).await?;

    let mut tx = state.pool.begin().await?;
    // Lock the event so the seat count and the insert
    // cannot race another registration or a cancel.
    let locked = sqlx::query(
        "SELECT status, capacity, \
            ends_at <= now() AS ended \
         FROM community_events \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&event_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked) = locked else {
        return Err(event_not_found());
    };
    let status: String = locked.try_get("status")?;
    let capacity = locked.try_get::<Option<i32>, _>("capacity")?.map(i64::from);
    let ended: bool = locked.try_get("ended")?;
    if !registration_open(&status, ended) {
        return Err(event_not_open());
    }
    let existing = sqlx::query_scalar::<_, String>(
        "SELECT id::text FROM community_event_registrations \
         WHERE event_id = $1::uuid AND user_id = $2::uuid \
           AND deleted_at IS NULL AND status <> 'cancelled'",
    )
    .bind(&event_id)
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    if existing.is_some() {
        return Err(event_already_registered());
    }
    let taken = seats_taken_tx(&mut tx, &event_id).await?;
    let decision = registration_decision(capacity, taken);
    let registration_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO community_event_registrations \
             (center_id, event_id, user_id, status, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, \
                 $3::uuid, $3::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&event_id)
    .bind(caller.user_id())
    .bind(decision)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| map_unique_error(error, event_already_registered))?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.user_id(),
        "community.event_registered",
        "community_event_registration",
        &registration_id,
        serde_json::json!({ "eventId": event_id, "status": decision }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_registration(&state.pool, &caller.center_id, &registration_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `POST /api/v1/community/events/{id}/cancel-registration`
/// — cancel the caller's registration, promoting the
/// waitlist.
#[utoipa::path(
    post,
    path = "/api/v1/community/events/{id}/cancel-registration",
    tag = "community",
    description = "Cancel the caller's live registration for one community event/workshop (phase 4, feature 58) before the event ends; freeing a registered seat on a published event promotes the earliest waitlisted registration in the same transaction (no notification is sent). No live registration answers 404 COMMUNITY_REGISTRATION_NOT_FOUND; an attendance-marked registration, or cancelling after the event ended, answers 422 COMMUNITY_REGISTRATION_INVALID_TRANSITION. The cancelled row stays as history and the caller may register again while registration is open. Requires permission community:post (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA/STUDENT).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Cancelled; the registration", body = Envelope<CommunityEventRegistration>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_community_event_registration(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<CommunityEventRegistration>>, ApiError> {
    let caller = authorize(&state, &headers, "community:post", &MEMBER_ROLES).await?;
    let event_id = validate_uuid("community event id must be a UUID.", &id)?;
    fetch_event(&state.pool, &caller, &event_id).await?;

    let mut tx = state.pool.begin().await?;
    // Lock the event first, then the registration, the
    // same order as registering and marking attendance.
    let locked = sqlx::query(
        "SELECT status, capacity, \
            ends_at <= now() AS ended \
         FROM community_events \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&event_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked) = locked else {
        return Err(event_not_found());
    };
    let event_status: String = locked.try_get("status")?;
    let capacity = locked.try_get::<Option<i32>, _>("capacity")?.map(i64::from);
    let ended: bool = locked.try_get("ended")?;
    let registration = sqlx::query(
        "SELECT id::text AS id, status \
         FROM community_event_registrations \
         WHERE event_id = $1::uuid AND user_id = $2::uuid \
           AND center_id = $3::uuid \
           AND deleted_at IS NULL AND status <> 'cancelled' \
         FOR UPDATE",
    )
    .bind(&event_id)
    .bind(caller.user_id())
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(registration) = registration else {
        return Err(registration_not_found());
    };
    let registration_id: String = registration.try_get("id")?;
    let from_status: String = registration.try_get("status")?;
    if ended || !matches!(from_status.as_str(), "registered" | "waitlisted") {
        return Err(registration_invalid_transition());
    }
    sqlx::query(
        "UPDATE community_event_registrations \
         SET status = 'cancelled', cancelled_at = now(), \
             updated_by = $2::uuid, updated_at = now() \
         WHERE id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&registration_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.user_id(),
        "community.event_registration_cancelled",
        "community_event_registration",
        &registration_id,
        serde_json::json!({
            "eventId": event_id,
            "fromStatus": from_status,
            "toStatus": "cancelled",
        }),
    )
    .await?;
    if from_status == "registered" && event_status == "published" {
        promote_waitlist_tx(&mut tx, &caller, &event_id, capacity).await?;
    }
    tx.commit().await?;

    let cancelled = fetch_registration(&state.pool, &caller.center_id, &registration_id).await?;
    Ok(Envelope::ok(cancelled))
}

/// `GET /api/v1/community/events/{id}/registrations` —
/// the registration list for event managers.
#[utoipa::path(
    get,
    path = "/api/v1/community/events/{id}/registrations",
    tag = "community",
    description = "List the registrations of one community event/workshop (phase 4, feature 58) in registration order, paginated page/perPage (default 20, max 100), with an optional status filter; waitlisted rows carry their 1-based waitlistPosition and cancelled rows stay as history. Another center's event answers 404 COMMUNITY_EVENT_NOT_FOUND. Requires permission community-events:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER).",
    params(ListCommunityRegistrationsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of registrations with pagination meta", body = Envelope<Vec<CommunityEventRegistration>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_community_event_registrations(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<ListCommunityRegistrationsQuery>,
) -> Result<Json<Envelope<Vec<CommunityEventRegistration>>>, ApiError> {
    let caller = authorize(
        &state,
        &headers,
        "community-events:manage",
        &EVENT_MANAGER_ROLES,
    )
    .await?;
    let event_id = validate_uuid("community event id must be a UUID.", &id)?;
    let status_filter = validate_optional_choice(
        "status must be registered, waitlisted, cancelled, attended or no_show.",
        query.status,
        &REGISTRATION_STATUSES,
    )?;
    fetch_event(&state.pool, &caller, &event_id).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM community_event_registrations r \
         WHERE r.event_id = $1::uuid \
           AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL \
           AND ($3::text IS NULL OR r.status = $3)",
    )
    .bind(&event_id)
    .bind(&caller.center_id)
    .bind(status_filter.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{REGISTRATION_SELECT} \
         WHERE r.event_id = $1::uuid \
           AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL \
           AND ($3::text IS NULL OR r.status = $3) \
         ORDER BY r.registered_at ASC, r.id ASC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&event_id)
    .bind(&caller.center_id)
    .bind(status_filter.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let registrations = rows
        .iter()
        .map(registration_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(
        registrations,
        page_meta(page, per_page, total),
    ))
}

/// `PUT /api/v1/community/registrations/{id}` — mark
/// attendance.
#[utoipa::path(
    put,
    path = "/api/v1/community/registrations/{id}",
    tag = "community",
    description = "Mark attendance on one community event registration (phase 4, feature 58): attended or no_show, from registered or correcting an earlier mark, only on a published/completed event that has already started; the marker and time are stamped. Waitlisted/cancelled registrations and not-yet-started, draft or cancelled events answer 422 COMMUNITY_REGISTRATION_INVALID_TRANSITION. Another center's registration answers 404 COMMUNITY_REGISTRATION_NOT_FOUND. Requires permission community-events:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER).",
    request_body = UpdateCommunityRegistrationRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated; the registration", body = Envelope<CommunityEventRegistration>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_community_registration(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<UpdateCommunityRegistrationRequest>,
) -> Result<Json<Envelope<CommunityEventRegistration>>, ApiError> {
    let caller = authorize(
        &state,
        &headers,
        "community-events:manage",
        &EVENT_MANAGER_ROLES,
    )
    .await?;
    let registration_id = validate_uuid("community registration id must be a UUID.", &id)?;
    let next_status = validate_choice(
        "status must be attended or no_show.",
        Some(request.status),
        &["attended", "no_show"],
        "attended",
    )?;
    let current = fetch_registration(&state.pool, &caller.center_id, &registration_id).await?;

    let mut tx = state.pool.begin().await?;
    // Lock the event first, then the registration, the
    // same order as registering and cancelling.
    let locked_event = sqlx::query(
        "SELECT status, starts_at <= now() AS started \
         FROM community_events \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&current.event_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked_event) = locked_event else {
        return Err(registration_not_found());
    };
    let event_status: String = locked_event.try_get("status")?;
    let event_started: bool = locked_event.try_get("started")?;
    let locked_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM community_event_registrations \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&registration_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked_status) = locked_status else {
        return Err(registration_not_found());
    };
    if !valid_attendance_transition(&locked_status, &next_status, &event_status, event_started) {
        return Err(registration_invalid_transition());
    }
    sqlx::query(
        "UPDATE community_event_registrations \
         SET status = $3, attendance_marked_by = $4::uuid, \
             attendance_marked_at = now(), \
             updated_by = $4::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&registration_id)
    .bind(&caller.center_id)
    .bind(&next_status)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.user_id(),
        "community.event_attendance_marked",
        "community_event_registration",
        &registration_id,
        serde_json::json!({
            "eventId": current.event_id,
            "fromStatus": locked_status,
            "toStatus": next_status,
        }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_registration(&state.pool, &caller.center_id, &registration_id).await?;
    Ok(Envelope::ok(updated))
}

/// One grouped count query for the summary; the SQL
/// is a closed literal from the caller, never request
/// input.
async fn grouped_counts(
    pool: &sqlx::PgPool,
    center_id: &str,
    sql: &str,
) -> Result<Vec<(String, i64)>, ApiError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql.to_string()))
        .bind(center_id)
        .fetch_all(pool)
        .await?;
    let mut counts = Vec::new();
    for row in &rows {
        counts.push((row.try_get("name")?, row.try_get("count")?));
    }
    Ok(counts)
}

/// `GET /api/v1/community/summary` — the whole-center
/// roll-up for staff.
#[utoipa::path(
    get,
    path = "/api/v1/community/summary",
    tag = "community",
    description = "Whole-center community roll-up (phase 4, feature 58): zero-filled thread counts by status (hidden included) and category, reply totals with the hidden count, zero-filled event counts by status with the upcoming published count, and zero-filled registration counts by status. Staff only. Requires permission community:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The summary", body = Envelope<CommunitySummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn community_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<CommunitySummary>>, ApiError> {
    let caller = authorize(&state, &headers, "community:read", &SUMMARY_ROLES).await?;

    let thread_status_rows = grouped_counts(
        &state.pool,
        &caller.center_id,
        "SELECT status AS name, count(*) AS count \
         FROM community_threads \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
         GROUP BY status",
    )
    .await?;
    let thread_category_rows = grouped_counts(
        &state.pool,
        &caller.center_id,
        "SELECT category AS name, count(*) AS count \
         FROM community_threads \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
         GROUP BY category",
    )
    .await?;
    let reply_row = sqlx::query(
        "SELECT count(*) AS total, \
            count(*) FILTER (WHERE status = 'hidden') \
                AS hidden \
         FROM community_replies \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    let event_status_rows = grouped_counts(
        &state.pool,
        &caller.center_id,
        "SELECT status AS name, count(*) AS count \
         FROM community_events \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
         GROUP BY status",
    )
    .await?;
    let upcoming_event_count = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM community_events \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND status = 'published' AND ends_at > now()",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    let registration_status_rows = grouped_counts(
        &state.pool,
        &caller.center_id,
        "SELECT status AS name, count(*) AS count \
         FROM community_event_registrations \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
         GROUP BY status",
    )
    .await?;
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;

    let total_threads: i64 = thread_status_rows.iter().map(|(_, count)| count).sum();
    let total_events: i64 = event_status_rows.iter().map(|(_, count)| count).sum();
    Ok(Envelope::ok(CommunitySummary {
        total_threads,
        threads_by_status: zero_fill_statuses(&THREAD_STATUSES, &thread_status_rows),
        threads_by_category: zero_fill_categories(&thread_category_rows),
        total_replies: reply_row.try_get("total")?,
        hidden_reply_count: reply_row.try_get("hidden")?,
        total_events,
        events_by_status: zero_fill_statuses(&EVENT_STATUSES, &event_status_rows),
        upcoming_event_count,
        registrations_by_status: zero_fill_statuses(
            &REGISTRATION_STATUSES,
            &registration_status_rows,
        ),
        generated_at,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_moves_follow_the_moderation_lifecycle() {
        assert!(valid_thread_transition("open", "locked"));
        assert!(valid_thread_transition("open", "hidden"));
        assert!(valid_thread_transition("locked", "open"));
        assert!(valid_thread_transition("locked", "hidden"));
        assert!(valid_thread_transition("hidden", "open"));
        assert!(valid_thread_transition("open", "open"));
        assert!(!valid_thread_transition("hidden", "locked"));
    }

    #[test]
    fn reply_and_event_moves_are_bounded() {
        assert!(valid_reply_transition("visible", "hidden"));
        assert!(valid_reply_transition("hidden", "visible"));
        assert!(!valid_reply_transition("visible", "locked"));
        assert!(valid_event_transition("draft", "published"));
        assert!(valid_event_transition("draft", "cancelled"));
        assert!(valid_event_transition("published", "completed"));
        assert!(valid_event_transition("published", "cancelled"));
        assert!(!valid_event_transition("draft", "completed"));
        assert!(!valid_event_transition("published", "draft"));
        assert!(!valid_event_transition("cancelled", "published"));
        assert!(!valid_event_transition("completed", "published"));
    }

    #[test]
    fn capacity_decides_registered_or_waitlisted() {
        assert_eq!(registration_decision(None, 10_000), "registered");
        assert_eq!(registration_decision(Some(2), 1), "registered");
        assert_eq!(registration_decision(Some(2), 2), "waitlisted");
        assert_eq!(registration_decision(Some(2), 3), "waitlisted");
        assert_eq!(seats_remaining(None, 5), None);
        assert_eq!(seats_remaining(Some(10), 4), Some(6));
        assert_eq!(seats_remaining(Some(2), 3), Some(0));
    }

    #[test]
    fn registration_opens_only_on_a_live_published_event() {
        assert!(registration_open("published", false));
        assert!(!registration_open("published", true));
        assert!(!registration_open("draft", false));
        assert!(!registration_open("cancelled", false));
        assert!(!registration_open("completed", false));
    }

    #[test]
    fn announcements_need_a_moderator_or_event_manager() {
        assert!(announcement_allowed("general", false, false));
        assert!(announcement_allowed("study", false, false));
        assert!(!announcement_allowed("announcement", false, false));
        assert!(announcement_allowed("announcement", true, false));
        assert!(announcement_allowed("announcement", false, true));
    }

    #[test]
    fn attendance_needs_a_started_published_event() {
        assert!(valid_attendance_transition(
            "registered",
            "attended",
            "published",
            true
        ));
        assert!(valid_attendance_transition(
            "attended",
            "no_show",
            "completed",
            true
        ));
        assert!(!valid_attendance_transition(
            "registered",
            "attended",
            "published",
            false
        ));
        assert!(!valid_attendance_transition(
            "waitlisted",
            "attended",
            "published",
            true
        ));
        assert!(!valid_attendance_transition(
            "cancelled",
            "no_show",
            "completed",
            true
        ));
        assert!(!valid_attendance_transition(
            "registered",
            "registered",
            "published",
            true
        ));
        assert!(!valid_attendance_transition(
            "registered",
            "attended",
            "cancelled",
            true
        ));
    }

    #[test]
    fn event_window_and_capacity_are_bounded() {
        let ok = validate_event_fields(
            "Workshop",
            None,
            None,
            "2027-01-04T18:00:00+07:00",
            "2027-01-04T19:30:00+07:00",
            Some(30),
        );
        assert!(ok.is_ok());
        // The same instant in UTC orders identically.
        let utc = parse_datetime_minutes("2027-01-04T11:00:00Z", "t").unwrap();
        let plus_seven = parse_datetime_minutes("2027-01-04T18:00:00+07:00", "t").unwrap();
        assert_eq!(utc, plus_seven);
        assert!(validate_event_fields(
            "Workshop",
            None,
            None,
            "2027-01-04T19:30:00+07:00",
            "2027-01-04T18:00:00+07:00",
            None,
        )
        .is_err());
        assert!(validate_event_fields(
            "Workshop",
            None,
            None,
            "2027-02-29T18:00:00+07:00",
            "2027-03-01T18:00:00+07:00",
            None,
        )
        .is_err());
        assert!(validate_event_fields(
            "Workshop",
            None,
            None,
            "2027-01-04T18:00:30+07:00",
            "2027-01-04T19:30:00+07:00",
            None,
        )
        .is_err());
        assert!(validate_event_fields(
            "Workshop",
            None,
            None,
            "2027-01-04T18:00:00+07:00",
            "2027-01-04T19:30:00+07:00",
            Some(0),
        )
        .is_err());
    }

    #[test]
    fn status_and_category_counts_zero_fill() {
        let filled = zero_fill_statuses(&EVENT_STATUSES, &[("published".to_string(), 3)]);
        assert_eq!(filled.len(), 4);
        assert_eq!(filled[0].count, 0);
        assert_eq!(filled[1].count, 3);
        let categories = zero_fill_categories(&[("career".to_string(), 2)]);
        assert_eq!(categories.len(), 4);
        assert_eq!(categories[2].category, "career");
        assert_eq!(categories[2].count, 2);
    }
}
