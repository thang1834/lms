//! HTTP handlers for classes and class sessions (phase 3, issue #6).
//!
//! Tenant isolation mirrors campuses/courses: the caller's
//! `center_id` scopes every read and write, another center's record
//! (or a soft-deleted one) answers the same `CLASS_NOT_FOUND` /
//! `SESSION_NOT_FOUND` as a missing record, and platform-level
//! accounts are refused. RBAC matrix section 3.4: `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER` and `CLASS_COORDINATOR` read the center schedule,
//! `TEACHER`/`TA` read only classes they teach or assist, `STUDENT`
//! only classes they are actively enrolled in and `PARENT` only
//! classes a linked child is actively enrolled in (migration
//! `0027`) and `EXAMINER` only classes holding an assignment they
//! are assigned to grade (migration `0028`, so the assignments
//! page can discover those classes; sessions/enrollments reads
//! stay ungranted).
//! Writes go to `SUPER_ADMIN` and `ACADEMIC_MANAGER` until `CLASS_COORDINATOR`
//! campus assignment exists.
//!
//! Enrollment (same issue, migration `0017_enrollments`): staff list
//! a class roster with its seat count, enroll an existing student,
//! withdraw an enrollment (soft delete), or create-and-enroll a bulk
//! batch through the admin endpoint. Seat capacity, duplicate active
//! enrollment and closed-class checks run inside the write
//! transaction serialized per class with an advisory lock, so two
//! concurrent enrollments racing for the last seat cannot both pass;
//! a duplicate active enrollment answers `ENROLLMENT_ALREADY_EXISTS`
//! (not idempotent success) and a full class `CLASS_FULL`.
//!
//! Conflict guard: a non-cancelled session may not overlap another
//! non-cancelled session in the same room, or with the same teacher or
//! assistant in either role. The check runs inside the write
//! transaction, serialized per center with an advisory lock so two
//! concurrent creates cannot both pass; an exclusion constraint would
//! need the `btree_gist` extension on every deployment. Weekly
//! generation is all-or-nothing: one conflict rejects the whole batch
//! with the conflicting sessions listed.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::admin::handler::{
    create_student_account, plan_bulk_import, resolve_role_ids, BulkImportRowPlan,
    BulkImportStudentsRequest,
};
use crate::modules::auth::rbac::{self, Authorized};

const CLASS_STATUSES: [&str; 4] = ["planned", "ongoing", "completed", "cancelled"];
const SESSION_STATUSES: [&str; 3] = ["scheduled", "completed", "cancelled"];
const ENROLLMENT_STATUSES: [&str; 4] = ["active", "withdrawn", "completed", "deferred"];
/// Roles that read the whole center schedule. TEACHER is narrowed to
/// own classes in the query itself.
const SCHEDULE_MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Upper bound for one weekly generation batch.
const MAX_GENERATED_SESSIONS: usize = 200;

#[expect(
    clippy::option_option,
    reason = "tri-state PATCH field: absent vs explicit null vs value"
)]
fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListClassesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub search: Option<String>,
    /// `planned`, `ongoing`, `completed` or `cancelled`.
    pub status: Option<String>,
    pub course_id: Option<String>,
    pub campus_id: Option<String>,
    pub teacher_id: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateClassRequest {
    pub course_id: String,
    pub campus_id: String,
    /// Short class code, unique among live classes of the center;
    /// normalized to uppercase. Immutable after creation.
    pub code: String,
    pub name: String,
    /// Main teacher (must hold TEACHER in this center).
    pub teacher_id: Option<String>,
    /// Teaching assistant (must hold TA in this center).
    pub assistant_id: Option<String>,
    /// Seat capacity, 1-500.
    pub capacity: Option<i32>,
    /// First day, `YYYY-MM-DD`.
    pub start_date: String,
    /// Last day, `YYYY-MM-DD`, not before startDate.
    pub end_date: Option<String>,
    /// `planned` (default), `ongoing`, `completed` or `cancelled`.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateClassRequest {
    pub course_id: Option<String>,
    pub campus_id: Option<String>,
    pub name: Option<String>,
    /// Explicit `null` clears the teacher.
    #[serde(default, deserialize_with = "double_option")]
    pub teacher_id: Option<Option<String>>,
    /// Explicit `null` clears the assistant.
    #[serde(default, deserialize_with = "double_option")]
    pub assistant_id: Option<Option<String>>,
    pub capacity: Option<i32>,
    pub start_date: Option<String>,
    /// Explicit `null` clears the end date.
    #[serde(default, deserialize_with = "double_option")]
    pub end_date: Option<Option<String>>,
    pub status: Option<String>,
}

#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Class {
    pub id: String,
    pub center_id: String,
    pub course_id: String,
    pub course_code: String,
    pub course_name: String,
    pub campus_id: String,
    pub campus_code: String,
    pub campus_name: String,
    pub code: String,
    pub name: String,
    pub teacher_id: Option<String>,
    pub teacher_name: Option<String>,
    pub assistant_id: Option<String>,
    pub assistant_name: Option<String>,
    pub capacity: i32,
    pub start_date: String,
    pub end_date: Option<String>,
    pub status: String,
    /// Live sessions of the class; deletion is refused while positive.
    pub session_count: i64,
    /// Active enrollments occupying seats; deletion is refused while
    /// positive and capacity may not shrink below it.
    pub enrolled_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `scheduled`, `completed` or `cancelled`.
    pub status: Option<String>,
    /// ISO 8601 lower bound for startsAt (inclusive).
    pub from: Option<String>,
    /// ISO 8601 upper bound for startsAt (exclusive).
    pub to: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionRequest {
    /// Room of the same center; omit for online sessions.
    pub room_id: Option<String>,
    /// Defaults to the class teacher.
    pub teacher_id: Option<String>,
    /// Defaults to the class assistant.
    pub assistant_id: Option<String>,
    /// ISO 8601 with offset, e.g. `2027-01-04T18:00:00+07:00`.
    pub starts_at: String,
    pub ends_at: String,
    pub topic: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSessionRequest {
    /// Explicit `null` moves the session online (no room).
    #[serde(default, deserialize_with = "double_option")]
    pub room_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub teacher_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub assistant_id: Option<Option<String>>,
    pub starts_at: Option<String>,
    pub ends_at: Option<String>,
    pub status: Option<String>,
    /// Explicit `null` clears the topic.
    #[serde(default, deserialize_with = "double_option")]
    pub topic: Option<Option<String>>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RescheduleSessionRequest {
    pub starts_at: String,
    pub ends_at: String,
    /// Explicit `null` moves the session online (no room).
    #[serde(default, deserialize_with = "double_option")]
    pub room_id: Option<Option<String>>,
    /// Substitute teacher for this session.
    #[serde(default, deserialize_with = "double_option")]
    pub teacher_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub assistant_id: Option<Option<String>>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GenerateSessionsRequest {
    /// Weekdays, 1 = Monday .. 7 = Sunday.
    pub weekdays: Vec<i32>,
    /// Local start time `HH:MM` (24h).
    pub start_time: String,
    /// Local end time `HH:MM`, after startTime, same day.
    pub end_time: String,
    pub room_id: Option<String>,
    /// Defaults to the class teacher/assistant.
    pub teacher_id: Option<String>,
    pub assistant_id: Option<String>,
    /// First generated day `YYYY-MM-DD`; defaults to class startDate.
    pub from_date: Option<String>,
    /// Last generated day; defaults to class endDate (required then).
    pub to_date: Option<String>,
    /// Minutes east of UTC for the local times; default 420 (+07:00).
    pub utc_offset_minutes: Option<i32>,
    pub topic: Option<String>,
}

#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ClassSession {
    pub id: String,
    pub center_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub room_id: Option<String>,
    pub room_code: Option<String>,
    pub room_name: Option<String>,
    pub teacher_id: Option<String>,
    pub teacher_name: Option<String>,
    pub assistant_id: Option<String>,
    pub assistant_name: Option<String>,
    pub starts_at: String,
    pub ends_at: String,
    pub status: String,
    pub topic: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GenerateSessionsResponse {
    pub created_count: usize,
    pub sessions: Vec<ClassSession>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct RoomConflictsQuery {
    pub room_id: String,
    /// ISO 8601 window start (inclusive).
    pub starts_at: String,
    /// ISO 8601 window end (exclusive).
    pub ends_at: String,
    /// Session to ignore, when rescheduling it.
    pub exclude_session_id: Option<String>,
}

/// One overlapping session reported by the conflict guard.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionConflict {
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub room_code: Option<String>,
    pub teacher_name: Option<String>,
    pub starts_at: String,
    pub ends_at: String,
    /// Which resources clash: any of `room`, `teacher`, `assistant`.
    pub conflict_types: Vec<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListClassStudentsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub search: Option<String>,
    /// `active` (default listing includes `completed` and
    /// `deferred`), `withdrawn` rows are soft-deleted and never
    /// listed.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateEnrollmentRequest {
    /// Existing student account of the same center (active, STUDENT).
    pub student_user_id: String,
}

#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ClassEnrollment {
    pub id: String,
    pub class_id: String,
    pub student_user_id: String,
    pub student_name: String,
    pub student_email: String,
    /// `active`, `withdrawn`, `completed` or `deferred`; only
    /// `active` occupies a seat.
    pub status: String,
    pub enrolled_at: String,
    pub withdrawn_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Roster page payload: the paginated students plus the seat summary
/// clients render as `enrolledCount/capacity`.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ClassStudentsResponse {
    pub class_id: String,
    pub class_code: String,
    pub capacity: i32,
    /// Active enrollments, regardless of the list filter.
    pub enrolled_count: i64,
    pub available_seats: i64,
    pub students: Vec<ClassEnrollment>,
}

#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BulkEnrollRowResult {
    /// 1-based row position in the request.
    pub row: usize,
    pub email: String,
    /// `created` (account created and enrolled) or `failed`.
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enrollment_id: Option<String>,
    /// Plain activation code for a created row, returned exactly once;
    /// never logged or audit-logged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activation_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// Stable error code for a failed row (for example `CLASS_FULL`,
    /// `EMAIL_ALREADY_EXISTS`, `INVALID_EMAIL_FORMAT`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<&'static str>,
}

#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BulkEnrollStudentsResponse {
    pub created_count: usize,
    pub failed_count: usize,
    pub capacity: i32,
    /// Active enrollments after the batch.
    pub enrolled_count: i64,
    pub results: Vec<BulkEnrollRowResult>,
}

// ---------------------------------------------------------------------
// Pure date/time helpers (no chrono dependency; civil-date math)
// ---------------------------------------------------------------------

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of `days_from_civil`.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { y + 1 } else { y }, month, day)
}

/// Parses and validates a real `YYYY-MM-DD` date, returning epoch days.
fn parse_date(raw: &str, field: &'static str) -> Result<(String, i64), ApiError> {
    let value = raw.trim();
    let parts: Vec<&str> = value.split('-').collect();
    let parsed = (|| {
        if parts.len() != 3 || parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
            return None;
        }
        let year: i64 = parts[0].parse().ok()?;
        let month: i64 = parts[1].parse().ok()?;
        let day: i64 = parts[2].parse().ok()?;
        if !(2000..=2100).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day)
        {
            return None;
        }
        let days = days_from_civil(year, month, day);
        // Round-trip rejects overflow dates such as 2027-02-30.
        if civil_from_days(days) != (year, month, day) {
            return None;
        }
        Some(days)
    })();
    match parsed {
        Some(days) => Ok((value.to_string(), days)),
        None => Err(ApiError::validation(field)),
    }
}

/// ISO weekday of an epoch day: 1 = Monday .. 7 = Sunday.
/// 1970-01-01 (day 0) was a Thursday.
fn iso_weekday(epoch_days: i64) -> i32 {
    i32::try_from((epoch_days.rem_euclid(7) + 3) % 7 + 1).unwrap_or(1)
}

/// Parses `HH:MM` into minutes after midnight.
fn parse_time(raw: &str, field: &'static str) -> Result<i32, ApiError> {
    let value = raw.trim();
    let parsed = (|| {
        let (hour, minute) = value.split_once(':')?;
        if hour.len() != 2 || minute.len() != 2 {
            return None;
        }
        let hour: i32 = hour.parse().ok()?;
        let minute: i32 = minute.parse().ok()?;
        if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) {
            return None;
        }
        Some(hour * 60 + minute)
    })();
    parsed.ok_or_else(|| ApiError::validation(field))
}

/// Parses an ISO 8601 datetime with `Z` or `±HH:MM` offset into epoch
/// minutes, for duration/ordering checks. Seconds are accepted and
/// must be zero so stored times stay minute-aligned.
fn parse_datetime_minutes(raw: &str, field: &'static str) -> Result<i64, ApiError> {
    let value = raw.trim();
    let parsed = (|| {
        let (date_part, rest) = value.split_once('T')?;
        let (_, days) = parse_date(date_part, field).ok()?;
        let (time_part, offset_minutes) = if let Some(stripped) = rest.strip_suffix('Z') {
            (stripped, 0i64)
        } else {
            // Offset sign sits after the time: HH:MM(:SS)±HH:MM.
            let sign_at = rest.rfind(['+', '-'])?;
            let (time, offset) = rest.split_at(sign_at);
            let sign: i64 = if offset.starts_with('-') { -1 } else { 1 };
            let offset = i64::from(parse_time(&offset[1..], field).ok()?);
            if offset > 14 * 60 {
                return None;
            }
            (time, sign * offset)
        };
        let segments: Vec<&str> = time_part.split(':').collect();
        let minutes = match segments.len() {
            2 => i64::from(parse_time(time_part, field).ok()?),
            3 => {
                if segments[2] != "00" {
                    return None;
                }
                i64::from(parse_time(&format!("{}:{}", segments[0], segments[1]), field).ok()?)
            }
            _ => return None,
        };
        Some(days * 1440 + minutes - offset_minutes)
    })();
    parsed.ok_or_else(|| ApiError::validation(field))
}

/// Half-open interval overlap: back-to-back sessions do not conflict.
fn overlaps(start_a: i64, end_a: i64, start_b: i64, end_b: i64) -> bool {
    start_a < end_b && start_b < end_a
}

/// Validates a session window: ends after starts, 15 minutes to
/// 12 hours, the same bounds as course session durations plus margin.
fn validate_window(starts_at: &str, ends_at: &str) -> Result<(), ApiError> {
    let start = parse_datetime_minutes(
        starts_at,
        "startsAt must be ISO 8601 with offset, e.g. 2027-01-04T18:00:00+07:00.",
    )?;
    let end = parse_datetime_minutes(
        ends_at,
        "endsAt must be ISO 8601 with offset, e.g. 2027-01-04T19:30:00+07:00.",
    )?;
    if !overlaps(start, end, start, end) || end <= start {
        return Err(ApiError::validation("endsAt must be after startsAt."));
    }
    if !(15..=720).contains(&(end - start)) {
        return Err(ApiError::validation(
            "A session must last between 15 minutes and 12 hours.",
        ));
    }
    Ok(())
}

/// Formats `YYYY-MM-DDTHH:MM:00±HH:MM` for a generated session.
fn format_datetime(epoch_days: i64, minutes: i32, utc_offset_minutes: i32) -> String {
    let (year, month, day) = civil_from_days(epoch_days);
    let sign = if utc_offset_minutes < 0 { '-' } else { '+' };
    let offset = utc_offset_minutes.abs();
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:00{sign}{:02}:{:02}",
        minutes / 60,
        minutes % 60,
        offset / 60,
        offset % 60
    )
}

/// Expands a weekly pattern into concrete (`starts_at`, `ends_at`) pairs.
/// Pure so the calendar logic is unit-tested without a database.
fn generate_weekly_sessions(
    from_days: i64,
    to_days: i64,
    weekdays: &[i32],
    start_minutes: i32,
    end_minutes: i32,
    utc_offset_minutes: i32,
) -> Vec<(String, String)> {
    let mut sessions = Vec::new();
    let mut day = from_days;
    while day <= to_days {
        if weekdays.contains(&iso_weekday(day)) {
            sessions.push((
                format_datetime(day, start_minutes, utc_offset_minutes),
                format_datetime(day, end_minutes, utc_offset_minutes),
            ));
        }
        day += 1;
    }
    sessions
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn require_center(caller: &Authorized) -> Result<String, ApiError> {
    caller.center_id().map(str::to_string).ok_or_else(|| {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "PERMISSION_DENIED",
            "You do not have permission to perform this action.",
        )
    })
}

fn class_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CLASS_NOT_FOUND",
        "Class was not found.",
    )
}

fn session_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SESSION_NOT_FOUND",
        "Class session was not found.",
    )
}

/// Whether the caller reads the whole center schedule (false means a
/// TEACHER narrowed to own classes by the query scope below).
async fn is_schedule_manager(state: &AppState, caller: &Authorized) -> Result<bool, ApiError> {
    let manager = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS( \
             SELECT 1 FROM user_roles ur \
             JOIN roles r ON r.id = ur.role_id \
             WHERE ur.user_id = $1::uuid AND r.code = ANY($2))",
    )
    .bind(caller.user_id())
    .bind(SCHEDULE_MANAGER_ROLES.as_slice())
    .fetch_one(&state.pool)
    .await?;
    Ok(manager)
}

fn validate_code(raw: &str, field: &'static str) -> Result<String, ApiError> {
    let code = raw.trim().to_uppercase();
    let valid = (1..=20).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if !valid {
        return Err(ApiError::validation(field));
    }
    Ok(code)
}

fn validate_name(raw: &str, field: &'static str) -> Result<String, ApiError> {
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if !(2..=160).contains(&name.chars().count()) || name.chars().any(char::is_control) {
        return Err(ApiError::validation(field));
    }
    Ok(name)
}

fn validate_topic(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > 300 || value.chars().any(char::is_control) {
        return Err(ApiError::validation(
            "topic must be at most 300 characters.",
        ));
    }
    Ok(Some(value.to_string()))
}

fn validate_choice(
    raw: Option<&str>,
    allowed: &[&str],
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.trim().to_lowercase();
    if value.is_empty() {
        return Ok(None);
    }
    if !allowed.contains(&value.as_str()) {
        return Err(ApiError::validation(field));
    }
    Ok(Some(value))
}

fn search_pattern(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("%{}%", value.replace('%', "\\%").replace('_', "\\_")))
}

/// Optional UUID filter: an invalid value matches nothing instead of
/// revealing whether the referenced record exists.
fn uuid_filter(raw: Option<&str>) -> (Option<String>, bool) {
    let trimmed = raw.map(str::trim).filter(|value| !value.is_empty());
    match trimmed {
        None => (None, false),
        Some(value) if uuid::Uuid::parse_str(value).is_ok() => (Some(value.to_string()), false),
        Some(_) => (None, true),
    }
}

async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    action: &str,
    entity: &str,
    entity_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Serializes schedule writes of one center so the conflict check and
/// the insert are atomic against concurrent creators.
async fn lock_center_schedule(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
) -> Result<(), ApiError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("lms-schedule:{center_id}"))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Serializes enrollment writes of one class so the seat count,
/// duplicate check and insert are atomic against concurrent
/// enrollments, withdrawals and capacity shrinks.
async fn lock_class_enrollment(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    class_id: &str,
) -> Result<(), ApiError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("lms-enrollment:{class_id}"))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

fn student_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "STUDENT_NOT_FOUND",
        "Student was not found.",
    )
}

fn enrollment_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "ENROLLMENT_NOT_FOUND",
        "Enrollment was not found.",
    )
}

/// Seats still free; never negative even if capacity was shrunk
/// before this guard existed.
fn available_seats(capacity: i32, enrolled_count: i64) -> i64 {
    (i64::from(capacity) - enrolled_count).max(0)
}

/// Whether the student already holds an active enrollment in the
/// class, as a two-variant enum instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExistingEnrollment {
    Active,
    None,
}

/// Pure enrollment gate, evaluated inside the write transaction under
/// the per-class lock: a completed/cancelled class takes no new
/// enrollments, a duplicate active enrollment is a conflict (never
/// silent idempotent success), and a full class refuses the seat.
fn enrollment_decision(
    class_status: &str,
    existing: ExistingEnrollment,
    enrolled_count: i64,
    capacity: i32,
) -> Result<(), ApiError> {
    if class_status != "planned" && class_status != "ongoing" {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Class is not open for enrollment.",
        );
        error.details = Some(serde_json::json!({ "classStatus": class_status }));
        return Err(error);
    }
    if existing == ExistingEnrollment::Active {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "ENROLLMENT_ALREADY_EXISTS",
            "Student is already enrolled in this class.",
        ));
    }
    if enrolled_count >= i64::from(capacity) {
        let mut error = ApiError::new(
            StatusCode::CONFLICT,
            "CLASS_FULL",
            "Class has reached its seat capacity.",
        );
        error.details = Some(serde_json::json!({
            "capacity": capacity,
            "enrolledCount": enrolled_count,
        }));
        return Err(error);
    }
    Ok(())
}

/// Validates an existing student for enrollment: an account of the
/// same center answers a plain validation error when it is not an
/// active STUDENT, while a missing or other-center account answers
/// the same `STUDENT_NOT_FOUND` as a missing record.
async fn validate_student(
    pool: &sqlx::PgPool,
    center_id: &str,
    student_id: &str,
) -> Result<String, ApiError> {
    let student_id = student_id.trim();
    if uuid::Uuid::parse_str(student_id).is_err() {
        return Err(student_not_found());
    }
    let row = sqlx::query_as::<_, (String, bool)>(
        "SELECT u.status, EXISTS( \
             SELECT 1 FROM user_roles ur \
             JOIN roles r ON r.id = ur.role_id \
             WHERE ur.user_id = u.id AND r.code = 'STUDENT') \
         FROM users u \
         WHERE u.id = $1::uuid AND u.center_id = $2::uuid",
    )
    .bind(student_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        None => Err(student_not_found()),
        Some((status, is_student)) if status == "active" && is_student => {
            Ok(student_id.to_string())
        }
        Some(_) => Err(ApiError::validation(
            "studentUserId must be an active student of this center.",
        )),
    }
}

async fn count_active_enrollments(pool: &sqlx::PgPool, class_id: &str) -> Result<i64, ApiError> {
    let count = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM enrollments \
         WHERE class_id = $1::uuid AND status = 'active' \
           AND deleted_at IS NULL",
    )
    .bind(class_id)
    .fetch_one(pool)
    .await?;
    Ok(count)
}

/// Inserts one active enrollment inside the caller's transaction,
/// serialized per class: re-reads the live class, applies
/// [`enrollment_decision`] against the current seat count and writes
/// the audit row in the same transaction. Shared by single
/// enrollment and bulk create-and-enroll (which rolls the new
/// account back when this refuses).
pub(crate) async fn insert_enrollment_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    class_id: &str,
    student_id: &str,
) -> Result<String, ApiError> {
    lock_class_enrollment(tx, class_id).await?;
    let class = sqlx::query_as::<_, (i32, String)>(
        "SELECT capacity, status FROM classes \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(class_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    let (capacity, class_status) = class.ok_or_else(class_not_found)?;
    let already_enrolled = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS( \
             SELECT 1 FROM enrollments \
             WHERE class_id = $1::uuid AND student_id = $2::uuid \
               AND status = 'active' AND deleted_at IS NULL)",
    )
    .bind(class_id)
    .bind(student_id)
    .fetch_one(&mut **tx)
    .await?;
    let enrolled_count = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM enrollments \
         WHERE class_id = $1::uuid AND status = 'active' \
           AND deleted_at IS NULL",
    )
    .bind(class_id)
    .fetch_one(&mut **tx)
    .await?;
    enrollment_decision(
        &class_status,
        if already_enrolled {
            ExistingEnrollment::Active
        } else {
            ExistingEnrollment::None
        },
        enrolled_count,
        capacity,
    )?;
    let enrollment_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO enrollments (center_id, class_id, student_id) \
         VALUES ($1::uuid, $2::uuid, $3::uuid) RETURNING id::text",
    )
    .bind(center_id)
    .bind(class_id)
    .bind(student_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| match &error {
        // Lost a race against the one-active-enrollment unique index
        // (for example a withdrawal still in flight).
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "ENROLLMENT_ALREADY_EXISTS",
            "Student is already enrolled in this class.",
        ),
        _ => ApiError::from(error),
    })?;
    audit_tx(
        tx,
        center_id,
        actor_user_id,
        "enrollment.created",
        "enrollment",
        &enrollment_id,
    )
    .await?;
    Ok(enrollment_id)
}

const ENROLLMENT_SELECT: &str = "SELECT e.id::text AS id, \
    e.class_id::text AS class_id, e.student_id::text AS student_user_id, \
    u.full_name AS student_name, u.email AS student_email, e.status, \
    e.enrolled_at::text AS enrolled_at, \
    e.withdrawn_at::text AS withdrawn_at, \
    e.created_at::text AS created_at, e.updated_at::text AS updated_at \
    FROM enrollments e \
    JOIN users u ON u.id = e.student_id";

fn enrollment_from_row(row: &sqlx::postgres::PgRow) -> Result<ClassEnrollment, ApiError> {
    Ok(ClassEnrollment {
        id: row.try_get("id")?,
        class_id: row.try_get("class_id")?,
        student_user_id: row.try_get("student_user_id")?,
        student_name: row.try_get("student_name")?,
        student_email: row.try_get("student_email")?,
        status: row.try_get("status")?,
        enrolled_at: row.try_get("enrolled_at")?,
        withdrawn_at: row.try_get("withdrawn_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_enrollment(
    pool: &sqlx::PgPool,
    center_id: &str,
    enrollment_id: &str,
) -> Result<ClassEnrollment, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{ENROLLMENT_SELECT} WHERE e.id = $1::uuid \
         AND e.center_id = $2::uuid AND e.deleted_at IS NULL"
    )))
    .bind(enrollment_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => enrollment_from_row(&row),
        None => Err(enrollment_not_found()),
    }
}

fn class_has_enrollments(enrolled_count: i64) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::CONFLICT,
        "CLASS_HAS_ENROLLMENTS",
        "Class still has active enrollments; withdraw them first.",
    );
    error.details = Some(serde_json::json!({ "enrolledCount": enrolled_count }));
    error
}

/// Resolves a live course/campus/room of the center or answers the
/// same not-found code as a missing record.
async fn require_live_reference(
    pool: &sqlx::PgPool,
    table: &'static str,
    center_id: &str,
    id: &str,
    not_found: fn() -> ApiError,
) -> Result<String, ApiError> {
    if uuid::Uuid::parse_str(id).is_err() {
        return Err(not_found());
    }
    let found = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(format!(
        "SELECT id::text FROM {table} \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL"
    )))
    .bind(id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    found.ok_or_else(not_found)
}

fn course_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "COURSE_NOT_FOUND",
        "Course was not found.",
    )
}

fn campus_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CAMPUS_NOT_FOUND",
        "Campus was not found.",
    )
}

fn room_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "ROOM_NOT_FOUND",
        "Room was not found.",
    )
}

/// Validates a teacher/assistant assignment: an active account of the
/// same center holding the expected role. Anything else is a plain
/// validation error, never a hint about other centers' accounts.
async fn validate_staff_assignment(
    pool: &sqlx::PgPool,
    center_id: &str,
    user_id: Option<&str>,
    role_code: &'static str,
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    let Some(user_id) = user_id.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if uuid::Uuid::parse_str(user_id).is_err() {
        return Err(ApiError::validation(field));
    }
    let valid = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS( \
             SELECT 1 FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id \
             WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
               AND u.status = 'active' AND r.code = $3)",
    )
    .bind(user_id)
    .bind(center_id)
    .bind(role_code)
    .fetch_one(pool)
    .await?;
    if !valid {
        return Err(ApiError::validation(field));
    }
    Ok(Some(user_id.to_string()))
}

const CLASS_SELECT: &str = "SELECT c.id::text AS id, c.center_id::text AS center_id, \
    c.course_id::text AS course_id, co.code AS course_code, co.name AS course_name, \
    c.campus_id::text AS campus_id, ca.code AS campus_code, ca.name AS campus_name, \
    c.code, c.name, c.teacher_id::text AS teacher_id, t.full_name AS teacher_name, \
    c.assistant_id::text AS assistant_id, a.full_name AS assistant_name, \
    c.capacity, c.start_date::text AS start_date, c.end_date::text AS end_date, \
    c.status, \
    (SELECT count(*) FROM class_sessions s \
     WHERE s.class_id = c.id AND s.deleted_at IS NULL) AS session_count, \
    (SELECT count(*) FROM enrollments e \
     WHERE e.class_id = c.id AND e.status = 'active' \
       AND e.deleted_at IS NULL) AS enrolled_count, \
    c.created_at::text AS created_at, c.updated_at::text AS updated_at \
    FROM classes c \
    JOIN courses co ON co.id = c.course_id \
    JOIN campuses ca ON ca.id = c.campus_id \
    LEFT JOIN users t ON t.id = c.teacher_id \
    LEFT JOIN users a ON a.id = c.assistant_id";

fn class_from_row(row: &sqlx::postgres::PgRow) -> Result<Class, ApiError> {
    Ok(Class {
        id: row.try_get("id")?,
        center_id: row.try_get("center_id")?,
        course_id: row.try_get("course_id")?,
        course_code: row.try_get("course_code")?,
        course_name: row.try_get("course_name")?,
        campus_id: row.try_get("campus_id")?,
        campus_code: row.try_get("campus_code")?,
        campus_name: row.try_get("campus_name")?,
        code: row.try_get("code")?,
        name: row.try_get("name")?,
        teacher_id: row.try_get("teacher_id")?,
        teacher_name: row.try_get("teacher_name")?,
        assistant_id: row.try_get("assistant_id")?,
        assistant_name: row.try_get("assistant_name")?,
        capacity: row.try_get("capacity")?,
        start_date: row.try_get("start_date")?,
        end_date: row.try_get("end_date")?,
        status: row.try_get("status")?,
        session_count: row.try_get("session_count")?,
        enrolled_count: row.try_get("enrolled_count")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Loads one live class the caller may see. `own_only` narrows a
/// TEACHER/TA to classes they teach or assist, a STUDENT to
/// classes they are actively enrolled in (attendance slice,
/// migration `0018_attendance_feedback`) and a PARENT to classes a
/// linked child is actively enrolled in (weighted-gradebook
/// slice, migration `0027`, so the parent gradebook can discover
/// its classes; sessions/enrollments reads stay ungranted) and an
/// EXAMINER to classes holding an assignment they are assigned
/// to grade (migration `0028`).
async fn load_class(
    pool: &sqlx::PgPool,
    center_id: &str,
    class_id: &str,
    own_only_user_id: Option<&str>,
) -> Result<Class, ApiError> {
    if uuid::Uuid::parse_str(class_id).is_err() {
        return Err(class_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{CLASS_SELECT} WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
         AND c.deleted_at IS NULL \
         AND ($3::uuid IS NULL OR c.teacher_id = $3::uuid \
              OR c.assistant_id = $3::uuid \
              OR EXISTS( \
                  SELECT 1 FROM enrollments e \
                  WHERE e.class_id = c.id AND e.student_id = $3::uuid \
                    AND e.status = 'active' AND e.deleted_at IS NULL) \
              OR EXISTS( \
                  SELECT 1 FROM parent_student_links l \
                  JOIN enrollments pe \
                      ON pe.student_id = l.student_user_id \
                     AND pe.class_id = c.id AND pe.status = 'active' \
                     AND pe.deleted_at IS NULL \
                  WHERE l.parent_user_id = $3::uuid \
                    AND l.center_id = c.center_id \
                    AND l.deleted_at IS NULL) \
              OR EXISTS( \
                  SELECT 1 FROM assignment_examiners ae \
                  JOIN assignments a ON a.id = ae.assignment_id \
                  WHERE ae.class_id = c.id \
                    AND ae.examiner_user_id = $3::uuid \
                    AND ae.center_id = c.center_id \
                    AND ae.deleted_at IS NULL \
                    AND a.deleted_at IS NULL) \
              OR EXISTS( \
                  SELECT 1 FROM shared_class_teachers sct \
                  WHERE sct.class_id = c.id \
                    AND sct.user_id = $3::uuid \
                    AND sct.center_id = c.center_id \
                    AND sct.deleted_at IS NULL))"
    )))
    .bind(class_id)
    .bind(center_id)
    .bind(own_only_user_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => class_from_row(&row),
        None => Err(class_not_found()),
    }
}

const SESSION_SELECT: &str = "SELECT s.id::text AS id, s.center_id::text AS center_id, \
    s.class_id::text AS class_id, c.code AS class_code, c.name AS class_name, \
    s.room_id::text AS room_id, r.code AS room_code, r.name AS room_name, \
    s.teacher_id::text AS teacher_id, t.full_name AS teacher_name, \
    s.assistant_id::text AS assistant_id, a.full_name AS assistant_name, \
    s.starts_at::text AS starts_at, s.ends_at::text AS ends_at, \
    s.status, s.topic, \
    s.created_at::text AS created_at, s.updated_at::text AS updated_at \
    FROM class_sessions s \
    JOIN classes c ON c.id = s.class_id \
    LEFT JOIN rooms r ON r.id = s.room_id \
    LEFT JOIN users t ON t.id = s.teacher_id \
    LEFT JOIN users a ON a.id = s.assistant_id";

fn session_from_row(row: &sqlx::postgres::PgRow) -> Result<ClassSession, ApiError> {
    Ok(ClassSession {
        id: row.try_get("id")?,
        center_id: row.try_get("center_id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        room_id: row.try_get("room_id")?,
        room_code: row.try_get("room_code")?,
        room_name: row.try_get("room_name")?,
        teacher_id: row.try_get("teacher_id")?,
        teacher_name: row.try_get("teacher_name")?,
        assistant_id: row.try_get("assistant_id")?,
        assistant_name: row.try_get("assistant_name")?,
        starts_at: row.try_get("starts_at")?,
        ends_at: row.try_get("ends_at")?,
        status: row.try_get("status")?,
        topic: row.try_get("topic")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_session(
    pool: &sqlx::PgPool,
    center_id: &str,
    session_id: &str,
) -> Result<ClassSession, ApiError> {
    if uuid::Uuid::parse_str(session_id).is_err() {
        return Err(session_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SESSION_SELECT} WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
         AND s.deleted_at IS NULL AND c.deleted_at IS NULL"
    )))
    .bind(session_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => session_from_row(&row),
        None => Err(session_not_found()),
    }
}

/// Finds non-cancelled sessions clashing with the proposed window on
/// room, teacher or assistant (a person clashes in either role).
/// Runs on the caller's transaction or pool via a generic executor
/// shape: callers pass the transaction so check + insert stay atomic.
#[expect(
    clippy::too_many_arguments,
    reason = "conflict guard takes the full booking window and resources"
)]
async fn find_conflicts(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    room_id: Option<&str>,
    teacher_id: Option<&str>,
    assistant_id: Option<&str>,
    starts_at: &str,
    ends_at: &str,
    exclude_session_id: Option<&str>,
) -> Result<Vec<SessionConflict>, ApiError> {
    let rows = sqlx::query(
        "SELECT s.id::text AS session_id, s.class_id::text AS class_id, \
             c.code AS class_code, c.name AS class_name, \
             r.code AS room_code, t.full_name AS teacher_name, \
             s.starts_at::text AS starts_at, s.ends_at::text AS ends_at, \
             ($3::uuid IS NOT NULL AND s.room_id = $3::uuid) AS room_clash, \
             ($4::uuid IS NOT NULL \
              AND (s.teacher_id = $4::uuid OR s.assistant_id = $4::uuid)) \
                 AS teacher_clash, \
             ($5::uuid IS NOT NULL \
              AND (s.teacher_id = $5::uuid OR s.assistant_id = $5::uuid)) \
                 AS assistant_clash \
         FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id \
         LEFT JOIN rooms r ON r.id = s.room_id \
         LEFT JOIN users t ON t.id = s.teacher_id \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND s.status <> 'cancelled' AND c.deleted_at IS NULL \
           AND s.starts_at < $7::timestamptz AND s.ends_at > $6::timestamptz \
           AND ($2::uuid IS NULL OR s.id <> $2::uuid) \
           AND (($3::uuid IS NOT NULL AND s.room_id = $3::uuid) \
             OR ($4::uuid IS NOT NULL \
                 AND (s.teacher_id = $4::uuid OR s.assistant_id = $4::uuid)) \
             OR ($5::uuid IS NOT NULL \
                 AND (s.teacher_id = $5::uuid OR s.assistant_id = $5::uuid))) \
         ORDER BY s.starts_at LIMIT 50",
    )
    .bind(center_id)
    .bind(exclude_session_id)
    .bind(room_id)
    .bind(teacher_id)
    .bind(assistant_id)
    .bind(starts_at)
    .bind(ends_at)
    .fetch_all(&mut **tx)
    .await?;
    let mut conflicts = Vec::new();
    for row in &rows {
        let mut conflict_types = Vec::new();
        if row.try_get::<bool, _>("room_clash")? {
            conflict_types.push("room".to_string());
        }
        if row.try_get::<bool, _>("teacher_clash")? {
            conflict_types.push("teacher".to_string());
        }
        if row.try_get::<bool, _>("assistant_clash")? {
            conflict_types.push("assistant".to_string());
        }
        conflicts.push(SessionConflict {
            session_id: row.try_get("session_id")?,
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            room_code: row.try_get("room_code")?,
            teacher_name: row.try_get("teacher_name")?,
            starts_at: row.try_get("starts_at")?,
            ends_at: row.try_get("ends_at")?,
            conflict_types,
        });
    }
    Ok(conflicts)
}

/// The 409 every conflict-guarded write answers, with the clashing
/// sessions in `details.conflicts` for the client to display.
fn conflict_error(conflicts: &[SessionConflict]) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::CONFLICT,
        "SESSION_CONFLICT",
        "The room, teacher or assistant is already booked in this time window.",
    );
    error.details = Some(serde_json::json!({ "conflicts": conflicts }));
    error
}

// ---------------------------------------------------------------------
// Class endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/classes` — live classes of the caller's center;
/// TEACHER only sees own classes.
#[utoipa::path(
    get,
    path = "/api/v1/classes",
    tag = "scheduling",
    description = "List classes of the caller's center, paginated, filterable by status/course/campus/teacher; TEACHER/TA only see assigned classes, STUDENT only enrolled classes, PARENT only classes a linked child is actively enrolled in, EXAMINER only classes holding an assignment they are assigned to grade. Requires permission classes:read.",
    params(ListClassesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of classes with meta", body = Envelope<Vec<Class>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_classes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListClassesQuery>,
) -> Result<Json<Envelope<Vec<Class>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "classes:read").await?;
    let center_id = require_center(&caller)?;
    let own_only = if is_schedule_manager(&state, &caller).await? {
        None
    } else {
        Some(caller.user_id().to_string())
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let search = search_pattern(query.search.as_deref());
    let status = validate_choice(
        query.status.as_deref(),
        &CLASS_STATUSES,
        "status must be planned, ongoing, completed or cancelled.",
    )?;
    let (course_id, course_invalid) = uuid_filter(query.course_id.as_deref());
    let (campus_id, campus_invalid) = uuid_filter(query.campus_id.as_deref());
    let (teacher_id, teacher_invalid) = uuid_filter(query.teacher_id.as_deref());
    if course_invalid || campus_invalid || teacher_invalid {
        return Ok(Envelope::paged(Vec::new(), page_meta(page, per_page, 0)));
    }
    let filter = "WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
         AND ($2::text IS NULL OR c.code ILIKE $2 OR c.name ILIKE $2) \
         AND ($3::text IS NULL OR c.status = $3) \
         AND ($4::uuid IS NULL OR c.course_id = $4::uuid) \
         AND ($5::uuid IS NULL OR c.campus_id = $5::uuid) \
         AND ($6::uuid IS NULL OR c.teacher_id = $6::uuid) \
         AND ($7::uuid IS NULL OR c.teacher_id = $7::uuid \
              OR c.assistant_id = $7::uuid \
              OR EXISTS( \
                  SELECT 1 FROM enrollments e \
                  WHERE e.class_id = c.id AND e.student_id = $7::uuid \
                    AND e.status = 'active' AND e.deleted_at IS NULL) \
              OR EXISTS( \
                  SELECT 1 FROM parent_student_links l \
                  JOIN enrollments pe \
                      ON pe.student_id = l.student_user_id \
                     AND pe.class_id = c.id AND pe.status = 'active' \
                     AND pe.deleted_at IS NULL \
                  WHERE l.parent_user_id = $7::uuid \
                    AND l.center_id = c.center_id \
                    AND l.deleted_at IS NULL) \
              OR EXISTS( \
                  SELECT 1 FROM assignment_examiners ae \
                  JOIN assignments a ON a.id = ae.assignment_id \
                  WHERE ae.class_id = c.id \
                    AND ae.examiner_user_id = $7::uuid \
                    AND ae.center_id = c.center_id \
                    AND ae.deleted_at IS NULL \
                    AND a.deleted_at IS NULL) \
              OR EXISTS( \
                  SELECT 1 FROM shared_class_teachers sct \
                  WHERE sct.class_id = c.id \
                    AND sct.user_id = $7::uuid \
                    AND sct.center_id = c.center_id \
                    AND sct.deleted_at IS NULL))";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM classes c {filter}"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(status.as_deref())
    .bind(course_id.as_deref())
    .bind(campus_id.as_deref())
    .bind(teacher_id.as_deref())
    .bind(own_only.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{CLASS_SELECT} {filter} ORDER BY c.start_date DESC, c.code \
         LIMIT $8 OFFSET $9"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(status.as_deref())
    .bind(course_id.as_deref())
    .bind(campus_id.as_deref())
    .bind(teacher_id.as_deref())
    .bind(own_only.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let classes = rows
        .iter()
        .map(class_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(classes, page_meta(page, per_page, total)))
}

/// `POST /api/v1/classes` — opens a class from a course at a campus.
#[utoipa::path(
    post,
    path = "/api/v1/classes",
    tag = "scheduling",
    description = "Open a class from a course at a campus of the caller's center, with optional teacher/assistant. Requires permission classes:create.",
    request_body = CreateClassRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created", body = Envelope<Class>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_class(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateClassRequest>,
) -> Result<(StatusCode, Json<Envelope<Class>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "classes:create").await?;
    let center_id = require_center(&caller)?;
    let course_id = require_live_reference(
        &state.pool,
        "courses",
        &center_id,
        &request.course_id,
        course_not_found,
    )
    .await?;
    let campus_id = require_live_reference(
        &state.pool,
        "campuses",
        &center_id,
        &request.campus_id,
        campus_not_found,
    )
    .await?;
    let code = validate_code(
        &request.code,
        "code must be 1-20 letters, digits, '-' or '_'.",
    )?;
    let name = validate_name(&request.name, "name must be 2-160 characters.")?;
    let teacher_id = validate_staff_assignment(
        &state.pool,
        &center_id,
        request.teacher_id.as_deref(),
        "TEACHER",
        "teacherId must be an active teacher of this center.",
    )
    .await?;
    let assistant_id = validate_staff_assignment(
        &state.pool,
        &center_id,
        request.assistant_id.as_deref(),
        "TA",
        "assistantId must be an active teaching assistant of this center.",
    )
    .await?;
    let capacity = request.capacity.unwrap_or(20);
    if !(1..=500).contains(&capacity) {
        return Err(ApiError::validation("capacity must be between 1 and 500."));
    }
    let (start_date, start_days) =
        parse_date(&request.start_date, "startDate must be a YYYY-MM-DD date.")?;
    let end_date = match &request.end_date {
        Some(raw) => {
            let (value, days) = parse_date(raw, "endDate must be a YYYY-MM-DD date.")?;
            if days < start_days {
                return Err(ApiError::validation(
                    "endDate must not be before startDate.",
                ));
            }
            Some(value)
        }
        None => None,
    };
    let status = validate_choice(
        request.status.as_deref(),
        &CLASS_STATUSES,
        "status must be planned, ongoing, completed or cancelled.",
    )?
    .unwrap_or_else(|| "planned".to_string());

    let mut tx = state.pool.begin().await?;
    let class_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO classes (center_id, course_id, campus_id, code, name, \
             teacher_id, assistant_id, capacity, start_date, end_date, status) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6::uuid, $7::uuid, \
                 $8, $9::date, $10::date, $11) RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&course_id)
    .bind(&campus_id)
    .bind(&code)
    .bind(&name)
    .bind(teacher_id.as_deref())
    .bind(assistant_id.as_deref())
    .bind(capacity)
    .bind(&start_date)
    .bind(end_date.as_deref())
    .bind(&status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "CLASS_CODE_ALREADY_EXISTS",
            "Class code is already in use in this center.",
        ),
        _ => ApiError::from(error),
    })?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "class.created",
        "class",
        &class_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_class(&state.pool, &center_id, &class_id, None).await?),
    ))
}

/// `GET /api/v1/classes/{id}` — one live class the caller may see.
#[utoipa::path(
    get,
    path = "/api/v1/classes/{id}",
    tag = "scheduling",
    description = "Get one class of the caller's center; another center's class answers CLASS_NOT_FOUND, TEACHER/TA only see assigned classes, STUDENT only enrolled classes, PARENT only classes a linked child is actively enrolled in, EXAMINER only classes holding an assignment they are assigned to grade. Requires permission classes:read.",
    params(("id" = String, Path, description = "Class id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<Class>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_class(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
) -> Result<Json<Envelope<Class>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "classes:read").await?;
    let center_id = require_center(&caller)?;
    let own_only = if is_schedule_manager(&state, &caller).await? {
        None
    } else {
        Some(caller.user_id().to_string())
    };
    Ok(Envelope::ok(
        load_class(&state.pool, &center_id, &class_id, own_only.as_deref()).await?,
    ))
}

/// `PUT /api/v1/classes/{id}` — partial update; code is immutable,
/// cancelling also needs `classes:cancel`.
#[utoipa::path(
    put,
    path = "/api/v1/classes/{id}",
    tag = "scheduling",
    description = "Update a class (partial; null clears teacher/assistant/endDate; code is immutable; cancelling also requires classes:cancel). Requires permission classes:update.",
    params(("id" = String, Path, description = "Class id (UUID)")),
    request_body = UpdateClassRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<Class>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_class(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Json(request): Json<UpdateClassRequest>,
) -> Result<Json<Envelope<Class>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "classes:update").await?;
    let center_id = require_center(&caller)?;
    let current = load_class(&state.pool, &center_id, &class_id, None).await?;
    let course_id = match &request.course_id {
        Some(raw) => {
            require_live_reference(&state.pool, "courses", &center_id, raw, course_not_found)
                .await?
        }
        None => current.course_id.clone(),
    };
    let campus_id = match &request.campus_id {
        Some(raw) => {
            require_live_reference(&state.pool, "campuses", &center_id, raw, campus_not_found)
                .await?
        }
        None => current.campus_id.clone(),
    };
    let name = match &request.name {
        Some(raw) => validate_name(raw, "name must be 2-160 characters.")?,
        None => current.name.clone(),
    };
    let teacher_id = match &request.teacher_id {
        Some(value) => {
            validate_staff_assignment(
                &state.pool,
                &center_id,
                value.as_deref(),
                "TEACHER",
                "teacherId must be an active teacher of this center.",
            )
            .await?
        }
        None => current.teacher_id.clone(),
    };
    let assistant_id = match &request.assistant_id {
        Some(value) => {
            validate_staff_assignment(
                &state.pool,
                &center_id,
                value.as_deref(),
                "TA",
                "assistantId must be an active teaching assistant of this center.",
            )
            .await?
        }
        None => current.assistant_id.clone(),
    };
    let capacity = request.capacity.unwrap_or(current.capacity);
    if !(1..=500).contains(&capacity) {
        return Err(ApiError::validation("capacity must be between 1 and 500."));
    }
    let (start_date, start_days) = match &request.start_date {
        Some(raw) => parse_date(raw, "startDate must be a YYYY-MM-DD date.")?,
        None => parse_date(&current.start_date, "startDate must be a YYYY-MM-DD date.")?,
    };
    let end_date = match &request.end_date {
        Some(Some(raw)) => {
            let (value, days) = parse_date(raw, "endDate must be a YYYY-MM-DD date.")?;
            if days < start_days {
                return Err(ApiError::validation(
                    "endDate must not be before startDate.",
                ));
            }
            Some(value)
        }
        Some(None) => None,
        None => current.end_date.clone(),
    };
    if let Some(existing) = &end_date {
        let (_, days) = parse_date(existing, "endDate must be a YYYY-MM-DD date.")?;
        if days < start_days {
            return Err(ApiError::validation(
                "endDate must not be before startDate.",
            ));
        }
    }
    let status = validate_choice(
        request.status.as_deref(),
        &CLASS_STATUSES,
        "status must be planned, ongoing, completed or cancelled.",
    )?
    .unwrap_or_else(|| current.status.clone());
    if status == "cancelled" && current.status != "cancelled" {
        rbac::require_permission(&state, &headers, "classes:cancel").await?;
    }

    let mut tx = state.pool.begin().await?;
    // Capacity may not shrink below the seats already taken; the
    // per-class enrollment lock keeps the count atomic against a
    // concurrent enrollment.
    lock_class_enrollment(&mut tx, &class_id).await?;
    let enrolled_count = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM enrollments \
         WHERE class_id = $1::uuid AND status = 'active' \
           AND deleted_at IS NULL",
    )
    .bind(&class_id)
    .fetch_one(&mut *tx)
    .await?;
    if i64::from(capacity) < enrolled_count {
        return Err(ApiError::validation(
            "capacity must not be below the current enrollment count.",
        ));
    }
    sqlx::query(
        "UPDATE classes SET course_id = $3::uuid, campus_id = $4::uuid, \
             name = $5, teacher_id = $6::uuid, assistant_id = $7::uuid, \
             capacity = $8, start_date = $9::date, end_date = $10::date, \
             status = $11, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&class_id)
    .bind(&center_id)
    .bind(&course_id)
    .bind(&campus_id)
    .bind(&name)
    .bind(teacher_id.as_deref())
    .bind(assistant_id.as_deref())
    .bind(capacity)
    .bind(&start_date)
    .bind(end_date.as_deref())
    .bind(&status)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "class.updated",
        "class",
        &class_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_class(&state.pool, &center_id, &class_id, None).await?,
    ))
}

/// `DELETE /api/v1/classes/{id}` — soft delete, refused while live
/// sessions or active enrollments remain.
#[utoipa::path(
    delete,
    path = "/api/v1/classes/{id}",
    tag = "scheduling",
    description = "Soft-delete a class; refused with CLASS_HAS_SESSIONS while live sessions remain and CLASS_HAS_ENROLLMENTS while active enrollments remain. Requires permission classes:cancel.",
    params(("id" = String, Path, description = "Class id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_class(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "classes:cancel").await?;
    let center_id = require_center(&caller)?;
    let current = load_class(&state.pool, &center_id, &class_id, None).await?;
    if current.session_count > 0 {
        let mut error = ApiError::new(
            StatusCode::CONFLICT,
            "CLASS_HAS_SESSIONS",
            "Class still has sessions; delete them first.",
        );
        error.details = Some(serde_json::json!({ "sessionCount": current.session_count }));
        return Err(error);
    }
    if current.enrolled_count > 0 {
        return Err(class_has_enrollments(current.enrolled_count));
    }
    let mut tx = state.pool.begin().await?;
    // Recount under the enrollment lock so a concurrent enrollment
    // cannot land in a class being deleted.
    lock_class_enrollment(&mut tx, &class_id).await?;
    let enrolled_count = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM enrollments \
         WHERE class_id = $1::uuid AND status = 'active' \
           AND deleted_at IS NULL",
    )
    .bind(&class_id)
    .fetch_one(&mut *tx)
    .await?;
    if enrolled_count > 0 {
        return Err(class_has_enrollments(enrolled_count));
    }
    sqlx::query(
        "UPDATE classes SET deleted_at = now(), updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&class_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "class.deleted",
        "class",
        &class_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------
// Session endpoints
// ---------------------------------------------------------------------

/// Resolves room/teacher/assistant for a session write, defaulting
/// teacher/assistant to the class assignment when not provided.
#[expect(
    clippy::option_option,
    reason = "tri-state PATCH field: absent vs explicit null vs value"
)]
async fn resolve_session_staff(
    state: &AppState,
    center_id: &str,
    class: &Class,
    room_id: Option<Option<&str>>,
    teacher_id: Option<Option<&str>>,
    assistant_id: Option<Option<&str>>,
) -> Result<(Option<String>, Option<String>, Option<String>), ApiError> {
    let room_id = match room_id {
        Some(Some(raw)) => Some(
            require_live_reference(&state.pool, "rooms", center_id, raw, room_not_found).await?,
        ),
        Some(None) | None => None,
    };
    let teacher_id = match teacher_id {
        Some(value) => {
            validate_staff_assignment(
                &state.pool,
                center_id,
                value,
                "TEACHER",
                "teacherId must be an active teacher of this center.",
            )
            .await?
        }
        None => class.teacher_id.clone(),
    };
    let assistant_id = match assistant_id {
        Some(value) => {
            validate_staff_assignment(
                &state.pool,
                center_id,
                value,
                "TA",
                "assistantId must be an active teaching assistant of this center.",
            )
            .await?
        }
        None => class.assistant_id.clone(),
    };
    Ok((room_id, teacher_id, assistant_id))
}

/// `GET /api/v1/classes/{id}/sessions` — sessions of one class.
#[utoipa::path(
    get,
    path = "/api/v1/classes/{id}/sessions",
    tag = "scheduling",
    description = "List sessions of one class, paginated, filterable by status and time window; TEACHER only sees own classes. Requires permission sessions:read.",
    params(("id" = String, Path, description = "Class id (UUID)"), ListSessionsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of sessions with meta", body = Envelope<Vec<ClassSession>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Query(query): Query<ListSessionsQuery>,
) -> Result<Json<Envelope<Vec<ClassSession>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "sessions:read").await?;
    let center_id = require_center(&caller)?;
    let own_only = if is_schedule_manager(&state, &caller).await? {
        None
    } else {
        Some(caller.user_id().to_string())
    };
    let class = load_class(&state.pool, &center_id, &class_id, own_only.as_deref()).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let status = validate_choice(
        query.status.as_deref(),
        &SESSION_STATUSES,
        "status must be scheduled, completed or cancelled.",
    )?;
    let from = match &query.from {
        Some(raw) => {
            parse_datetime_minutes(raw, "from must be ISO 8601 with offset.")?;
            Some(raw.trim().to_string())
        }
        None => None,
    };
    let to = match &query.to {
        Some(raw) => {
            parse_datetime_minutes(raw, "to must be ISO 8601 with offset.")?;
            Some(raw.trim().to_string())
        }
        None => None,
    };
    let filter = "WHERE s.class_id = $1::uuid AND s.center_id = $2::uuid \
         AND s.deleted_at IS NULL \
         AND ($3::text IS NULL OR s.status = $3) \
         AND ($4::timestamptz IS NULL OR s.starts_at >= $4::timestamptz) \
         AND ($5::timestamptz IS NULL OR s.starts_at < $5::timestamptz)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM class_sessions s {filter}"
    )))
    .bind(&class.id)
    .bind(&center_id)
    .bind(status.as_deref())
    .bind(from.as_deref())
    .bind(to.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SESSION_SELECT} {filter} ORDER BY s.starts_at LIMIT $6 OFFSET $7"
    )))
    .bind(&class.id)
    .bind(&center_id)
    .bind(status.as_deref())
    .bind(from.as_deref())
    .bind(to.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let sessions = rows
        .iter()
        .map(session_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(sessions, page_meta(page, per_page, total)))
}

/// `POST /api/v1/classes/{id}/sessions` — one session, conflict-guarded.
#[utoipa::path(
    post,
    path = "/api/v1/classes/{id}/sessions",
    tag = "scheduling",
    description = "Create one class session; overlapping room/teacher/assistant bookings answer 409 SESSION_CONFLICT with details.conflicts. Requires permission sessions:create.",
    params(("id" = String, Path, description = "Class id (UUID)")),
    request_body = CreateSessionRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created", body = Envelope<ClassSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Json(request): Json<CreateSessionRequest>,
) -> Result<(StatusCode, Json<Envelope<ClassSession>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "sessions:create").await?;
    let center_id = require_center(&caller)?;
    let class = load_class(&state.pool, &center_id, &class_id, None).await?;
    validate_window(&request.starts_at, &request.ends_at)?;
    let topic = validate_topic(request.topic.as_deref())?;
    let (room_id, teacher_id, assistant_id) = resolve_session_staff(
        &state,
        &center_id,
        &class,
        Some(request.room_id.as_deref()),
        request.teacher_id.as_deref().map(Some),
        request.assistant_id.as_deref().map(Some),
    )
    .await?;

    let mut tx = state.pool.begin().await?;
    lock_center_schedule(&mut tx, &center_id).await?;
    let conflicts = find_conflicts(
        &mut tx,
        &center_id,
        room_id.as_deref(),
        teacher_id.as_deref(),
        assistant_id.as_deref(),
        &request.starts_at,
        &request.ends_at,
        None,
    )
    .await?;
    if !conflicts.is_empty() {
        return Err(conflict_error(&conflicts));
    }
    let session_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO class_sessions (center_id, class_id, room_id, \
             teacher_id, assistant_id, starts_at, ends_at, topic) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, \
                 $6::timestamptz, $7::timestamptz, $8) RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&class.id)
    .bind(room_id.as_deref())
    .bind(teacher_id.as_deref())
    .bind(assistant_id.as_deref())
    .bind(&request.starts_at)
    .bind(&request.ends_at)
    .bind(topic.as_deref())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "session.created",
        "class_session",
        &session_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_session(&state.pool, &center_id, &session_id).await?),
    ))
}

/// `POST /api/v1/classes/{id}/sessions/generate` — weekly recurrence,
/// all-or-nothing under the conflict guard.
#[utoipa::path(
    post,
    path = "/api/v1/classes/{id}/sessions/generate",
    tag = "scheduling",
    description = "Generate weekly sessions from a weekday/time pattern (max 200); any room/teacher/assistant conflict rejects the whole batch with 409 SESSION_CONFLICT. Requires permission sessions:create.",
    params(("id" = String, Path, description = "Class id (UUID)")),
    request_body = GenerateSessionsRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created sessions", body = Envelope<GenerateSessionsResponse>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn generate_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Json(request): Json<GenerateSessionsRequest>,
) -> Result<(StatusCode, Json<Envelope<GenerateSessionsResponse>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "sessions:create").await?;
    let center_id = require_center(&caller)?;
    let class = load_class(&state.pool, &center_id, &class_id, None).await?;

    let mut weekdays: Vec<i32> = request.weekdays.clone();
    weekdays.sort_unstable();
    weekdays.dedup();
    if weekdays.is_empty() || weekdays.iter().any(|day| !(1..=7).contains(day)) {
        return Err(ApiError::validation(
            "weekdays must list days 1 (Monday) to 7 (Sunday).",
        ));
    }
    let start_minutes = parse_time(&request.start_time, "startTime must be HH:MM (24h).")?;
    let end_minutes = parse_time(&request.end_time, "endTime must be HH:MM (24h).")?;
    if end_minutes <= start_minutes || !(15..=720).contains(&(end_minutes - start_minutes)) {
        return Err(ApiError::validation(
            "endTime must be after startTime, 15 minutes to 12 hours later.",
        ));
    }
    let utc_offset_minutes = request.utc_offset_minutes.unwrap_or(420);
    if !(-720..=840).contains(&utc_offset_minutes) {
        return Err(ApiError::validation(
            "utcOffsetMinutes must be between -720 and 840.",
        ));
    }
    let (_, from_days) = match &request.from_date {
        Some(raw) => parse_date(raw, "fromDate must be a YYYY-MM-DD date.")?,
        None => parse_date(&class.start_date, "fromDate must be a YYYY-MM-DD date.")?,
    };
    let (_, to_days) = match &request.to_date {
        Some(raw) => parse_date(raw, "toDate must be a YYYY-MM-DD date.")?,
        None => match &class.end_date {
            Some(end) => parse_date(end, "toDate must be a YYYY-MM-DD date.")?,
            None => {
                return Err(ApiError::validation(
                    "toDate is required when the class has no endDate.",
                ))
            }
        },
    };
    if to_days < from_days {
        return Err(ApiError::validation("toDate must not be before fromDate."));
    }
    let topic = validate_topic(request.topic.as_deref())?;
    let (room_id, teacher_id, assistant_id) = resolve_session_staff(
        &state,
        &center_id,
        &class,
        Some(request.room_id.as_deref()),
        request.teacher_id.as_deref().map(Some),
        request.assistant_id.as_deref().map(Some),
    )
    .await?;

    let planned = generate_weekly_sessions(
        from_days,
        to_days,
        &weekdays,
        start_minutes,
        end_minutes,
        utc_offset_minutes,
    );
    if planned.is_empty() {
        return Err(ApiError::validation(
            "The pattern produces no sessions in the date range.",
        ));
    }
    if planned.len() > MAX_GENERATED_SESSIONS {
        return Err(ApiError::validation(
            "One generation batch is limited to 200 sessions; narrow the date range.",
        ));
    }

    let mut tx = state.pool.begin().await?;
    lock_center_schedule(&mut tx, &center_id).await?;
    let mut all_conflicts = Vec::new();
    for (starts_at, ends_at) in &planned {
        let conflicts = find_conflicts(
            &mut tx,
            &center_id,
            room_id.as_deref(),
            teacher_id.as_deref(),
            assistant_id.as_deref(),
            starts_at,
            ends_at,
            None,
        )
        .await?;
        all_conflicts.extend(conflicts);
        if all_conflicts.len() >= 50 {
            break;
        }
    }
    if !all_conflicts.is_empty() {
        return Err(conflict_error(&all_conflicts));
    }
    let mut created_ids = Vec::new();
    for (starts_at, ends_at) in &planned {
        let session_id = sqlx::query_scalar::<_, String>(
            "INSERT INTO class_sessions (center_id, class_id, room_id, \
                 teacher_id, assistant_id, starts_at, ends_at, topic) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, \
                     $6::timestamptz, $7::timestamptz, $8) RETURNING id::text",
        )
        .bind(&center_id)
        .bind(&class.id)
        .bind(room_id.as_deref())
        .bind(teacher_id.as_deref())
        .bind(assistant_id.as_deref())
        .bind(starts_at)
        .bind(ends_at)
        .bind(topic.as_deref())
        .fetch_one(&mut *tx)
        .await?;
        created_ids.push(session_id);
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "session.generated",
        "class",
        &class.id,
    )
    .await?;
    tx.commit().await?;

    let mut sessions = Vec::new();
    for session_id in &created_ids {
        sessions.push(load_session(&state.pool, &center_id, session_id).await?);
    }
    Ok((
        StatusCode::CREATED,
        Envelope::ok(GenerateSessionsResponse {
            created_count: sessions.len(),
            sessions,
        }),
    ))
}

/// Shared update path for PUT and reschedule: applies the merged
/// window/resources under the conflict guard (excluding itself).
#[expect(
    clippy::too_many_arguments,
    reason = "merged session update carries every editable field"
)]
async fn apply_session_update(
    state: &AppState,
    caller: &Authorized,
    center_id: &str,
    current: &ClassSession,
    room_id: Option<String>,
    teacher_id: Option<String>,
    assistant_id: Option<String>,
    starts_at: String,
    ends_at: String,
    status: String,
    topic: Option<String>,
    action: &'static str,
) -> Result<ClassSession, ApiError> {
    validate_window(&starts_at, &ends_at)?;
    let mut tx = state.pool.begin().await?;
    lock_center_schedule(&mut tx, center_id).await?;
    if status != "cancelled" {
        let conflicts = find_conflicts(
            &mut tx,
            center_id,
            room_id.as_deref(),
            teacher_id.as_deref(),
            assistant_id.as_deref(),
            &starts_at,
            &ends_at,
            Some(&current.id),
        )
        .await?;
        if !conflicts.is_empty() {
            return Err(conflict_error(&conflicts));
        }
    }
    sqlx::query(
        "UPDATE class_sessions SET room_id = $3::uuid, teacher_id = $4::uuid, \
             assistant_id = $5::uuid, starts_at = $6::timestamptz, \
             ends_at = $7::timestamptz, status = $8, topic = $9, \
             updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&current.id)
    .bind(center_id)
    .bind(room_id.as_deref())
    .bind(teacher_id.as_deref())
    .bind(assistant_id.as_deref())
    .bind(&starts_at)
    .bind(&ends_at)
    .bind(&status)
    .bind(topic.as_deref())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        center_id,
        caller.user_id(),
        action,
        "class_session",
        &current.id,
    )
    .await?;
    tx.commit().await?;
    load_session(&state.pool, center_id, &current.id).await
}

/// `PUT /api/v1/sessions/{id}` — partial update, conflict-guarded.
#[utoipa::path(
    put,
    path = "/api/v1/sessions/{id}",
    tag = "scheduling",
    description = "Update a class session (partial; null clears room/teacher/assistant/topic); overlapping bookings answer 409 SESSION_CONFLICT. Requires permission sessions:update.",
    params(("id" = String, Path, description = "Session id (UUID)")),
    request_body = UpdateSessionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<ClassSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(request): Json<UpdateSessionRequest>,
) -> Result<Json<Envelope<ClassSession>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "sessions:update").await?;
    let center_id = require_center(&caller)?;
    let current = load_session(&state.pool, &center_id, &session_id).await?;
    let room_id = match &request.room_id {
        Some(Some(raw)) => Some(
            require_live_reference(&state.pool, "rooms", &center_id, raw, room_not_found).await?,
        ),
        Some(None) => None,
        None => current.room_id.clone(),
    };
    let teacher_id = match &request.teacher_id {
        Some(value) => {
            validate_staff_assignment(
                &state.pool,
                &center_id,
                value.as_deref(),
                "TEACHER",
                "teacherId must be an active teacher of this center.",
            )
            .await?
        }
        None => current.teacher_id.clone(),
    };
    let assistant_id = match &request.assistant_id {
        Some(value) => {
            validate_staff_assignment(
                &state.pool,
                &center_id,
                value.as_deref(),
                "TA",
                "assistantId must be an active teaching assistant of this center.",
            )
            .await?
        }
        None => current.assistant_id.clone(),
    };
    let status = validate_choice(
        request.status.as_deref(),
        &SESSION_STATUSES,
        "status must be scheduled, completed or cancelled.",
    )?
    .unwrap_or_else(|| current.status.clone());
    if status == "cancelled" && current.status != "cancelled" {
        rbac::require_permission(&state, &headers, "sessions:cancel").await?;
    }
    let topic = match &request.topic {
        Some(value) => validate_topic(value.as_deref())?,
        None => current.topic.clone(),
    };
    let updated = apply_session_update(
        &state,
        &caller,
        &center_id,
        &current,
        room_id,
        teacher_id,
        assistant_id,
        request
            .starts_at
            .unwrap_or_else(|| current.starts_at.clone()),
        request.ends_at.unwrap_or_else(|| current.ends_at.clone()),
        status,
        topic,
        "session.updated",
    )
    .await?;
    Ok(Envelope::ok(updated))
}

/// `PUT /api/v1/sessions/{id}/reschedule` — move a scheduled session,
/// optionally with a substitute teacher, conflict-guarded.
#[utoipa::path(
    put,
    path = "/api/v1/sessions/{id}/reschedule",
    tag = "scheduling",
    description = "Reschedule a scheduled session to a new window, optionally changing room or assigning a substitute teacher; conflicts answer 409 SESSION_CONFLICT. Requires permission sessions:reschedule.",
    params(("id" = String, Path, description = "Session id (UUID)")),
    request_body = RescheduleSessionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<ClassSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reschedule_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(request): Json<RescheduleSessionRequest>,
) -> Result<Json<Envelope<ClassSession>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "sessions:reschedule").await?;
    let center_id = require_center(&caller)?;
    let current = load_session(&state.pool, &center_id, &session_id).await?;
    if current.status != "scheduled" {
        return Err(ApiError::validation(
            "Only a scheduled session can be rescheduled.",
        ));
    }
    let room_id = match &request.room_id {
        Some(Some(raw)) => Some(
            require_live_reference(&state.pool, "rooms", &center_id, raw, room_not_found).await?,
        ),
        Some(None) => None,
        None => current.room_id.clone(),
    };
    let teacher_id = match &request.teacher_id {
        Some(value) => {
            validate_staff_assignment(
                &state.pool,
                &center_id,
                value.as_deref(),
                "TEACHER",
                "teacherId must be an active teacher of this center.",
            )
            .await?
        }
        None => current.teacher_id.clone(),
    };
    let assistant_id = match &request.assistant_id {
        Some(value) => {
            validate_staff_assignment(
                &state.pool,
                &center_id,
                value.as_deref(),
                "TA",
                "assistantId must be an active teaching assistant of this center.",
            )
            .await?
        }
        None => current.assistant_id.clone(),
    };
    let updated = apply_session_update(
        &state,
        &caller,
        &center_id,
        &current,
        room_id,
        teacher_id,
        assistant_id,
        request.starts_at,
        request.ends_at,
        current.status.clone(),
        current.topic.clone(),
        "session.rescheduled",
    )
    .await?;
    Ok(Envelope::ok(updated))
}

/// `DELETE /api/v1/sessions/{id}` — soft delete.
#[utoipa::path(
    delete,
    path = "/api/v1/sessions/{id}",
    tag = "scheduling",
    description = "Soft-delete a class session. Requires permission sessions:cancel.",
    params(("id" = String, Path, description = "Session id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "sessions:cancel").await?;
    let center_id = require_center(&caller)?;
    load_session(&state.pool, &center_id, &session_id).await?;
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE class_sessions SET deleted_at = now(), updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&session_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "session.deleted",
        "class_session",
        &session_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/rooms/conflicts` — Room Conflict Guard: sessions that
/// would clash with a proposed room booking window.
#[utoipa::path(
    get,
    path = "/api/v1/rooms/conflicts",
    tag = "scheduling",
    description = "List non-cancelled sessions clashing with a proposed room window (Room Conflict Guard); empty means the room is free. Requires permission sessions:read.",
    params(RoomConflictsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Conflicting sessions, possibly empty", body = Envelope<Vec<SessionConflict>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn room_conflicts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<RoomConflictsQuery>,
) -> Result<Json<Envelope<Vec<SessionConflict>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "sessions:read").await?;
    let center_id = require_center(&caller)?;
    let room_id = require_live_reference(
        &state.pool,
        "rooms",
        &center_id,
        &query.room_id,
        room_not_found,
    )
    .await?;
    validate_window(&query.starts_at, &query.ends_at)?;
    let exclude = match &query.exclude_session_id {
        Some(raw) if uuid::Uuid::parse_str(raw.trim()).is_ok() => Some(raw.trim().to_string()),
        _ => None,
    };
    let mut tx = state.pool.begin().await?;
    let conflicts = find_conflicts(
        &mut tx,
        &center_id,
        Some(&room_id),
        None,
        None,
        &query.starts_at,
        &query.ends_at,
        exclude.as_deref(),
    )
    .await?;
    tx.rollback().await?;
    Ok(Envelope::ok(conflicts))
}

// ---------------------------------------------------------------------
// Enrollment endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/classes/{id}/students` — roster of one class with
/// the seat summary; TEACHER only sees own classes.
#[utoipa::path(
    get,
    path = "/api/v1/classes/{id}/students",
    tag = "scheduling",
    description = "List enrollments of a class of the caller's center, paginated, with capacity/enrolledCount/availableSeats; TEACHER only sees own classes. Requires permission enrollments:read.",
    params(("id" = String, Path, description = "Class id (UUID)"), ListClassStudentsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Roster page with seat summary and meta", body = Envelope<ClassStudentsResponse>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_class_students(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Query(query): Query<ListClassStudentsQuery>,
) -> Result<Json<Envelope<ClassStudentsResponse>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "enrollments:read").await?;
    let center_id = require_center(&caller)?;
    let own_only = if is_schedule_manager(&state, &caller).await? {
        None
    } else {
        Some(caller.user_id().to_string())
    };
    let class = load_class(&state.pool, &center_id, &class_id, own_only.as_deref()).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let search = search_pattern(query.search.as_deref());
    let status = validate_choice(
        query.status.as_deref(),
        &ENROLLMENT_STATUSES,
        "status must be active, withdrawn, completed or deferred.",
    )?;
    let filter = "WHERE e.class_id = $1::uuid AND e.center_id = $2::uuid \
         AND e.deleted_at IS NULL \
         AND ($3::text IS NULL OR e.status = $3) \
         AND ($4::text IS NULL OR u.full_name ILIKE $4 OR u.email ILIKE $4)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM enrollments e \
         JOIN users u ON u.id = e.student_id {filter}"
    )))
    .bind(&class.id)
    .bind(&center_id)
    .bind(status.as_deref())
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{ENROLLMENT_SELECT} {filter} \
         ORDER BY e.enrolled_at, u.full_name LIMIT $5 OFFSET $6"
    )))
    .bind(&class.id)
    .bind(&center_id)
    .bind(status.as_deref())
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let students = rows
        .iter()
        .map(enrollment_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(
        ClassStudentsResponse {
            class_id: class.id.clone(),
            class_code: class.code.clone(),
            capacity: class.capacity,
            enrolled_count: class.enrolled_count,
            available_seats: available_seats(class.capacity, class.enrolled_count),
            students,
        },
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/classes/{id}/students` — enrolls an existing active
/// student of the center; seat, duplicate and closed-class checks
/// run under the per-class lock.
#[utoipa::path(
    post,
    path = "/api/v1/classes/{id}/students",
    tag = "scheduling",
    description = "Enroll an existing active student of the caller's center into a class; CLASS_FULL when seats are taken, ENROLLMENT_ALREADY_EXISTS on duplicate active enrollment, INVALID_STATE_TRANSITION for completed/cancelled classes. Requires permission enrollments:create.",
    params(("id" = String, Path, description = "Class id (UUID)")),
    request_body = CreateEnrollmentRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created", body = Envelope<ClassEnrollment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_enrollment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Json(request): Json<CreateEnrollmentRequest>,
) -> Result<(StatusCode, Json<Envelope<ClassEnrollment>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "enrollments:create").await?;
    let center_id = require_center(&caller)?;
    let class = load_class(&state.pool, &center_id, &class_id, None).await?;
    let student_id = validate_student(&state.pool, &center_id, &request.student_user_id).await?;
    let mut tx = state.pool.begin().await?;
    let enrollment_id = insert_enrollment_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        &class.id,
        &student_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_enrollment(&state.pool, &center_id, &enrollment_id).await?),
    ))
}

/// `DELETE /api/v1/classes/{id}/students/{studentId}` — withdraws
/// the active enrollment (soft delete, seat freed); the student can
/// be enrolled again later as a new row.
#[utoipa::path(
    delete,
    path = "/api/v1/classes/{id}/students/{studentId}",
    tag = "scheduling",
    description = "Withdraw the active enrollment of a student from a class (soft delete, seat freed). Requires permission enrollments:update-status.",
    params(("id" = String, Path, description = "Class id (UUID)"), ("studentId" = String, Path, description = "Student user id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Withdrawn"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_enrollment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((class_id, student_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "enrollments:update-status").await?;
    let center_id = require_center(&caller)?;
    let class = load_class(&state.pool, &center_id, &class_id, None).await?;
    if uuid::Uuid::parse_str(&student_id).is_err() {
        return Err(enrollment_not_found());
    }
    let mut tx = state.pool.begin().await?;
    lock_class_enrollment(&mut tx, &class.id).await?;
    let enrollment_id = sqlx::query_scalar::<_, String>(
        "UPDATE enrollments \
         SET status = 'withdrawn', withdrawn_at = now(), \
             deleted_at = now(), updated_at = now() \
         WHERE class_id = $1::uuid AND student_id = $2::uuid \
           AND center_id = $3::uuid AND status = 'active' \
           AND deleted_at IS NULL \
         RETURNING id::text",
    )
    .bind(&class.id)
    .bind(&student_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(enrollment_id) = enrollment_id else {
        return Err(enrollment_not_found());
    };
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "enrollment.withdrawn",
        "enrollment",
        &enrollment_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

fn failed_bulk_enroll_row(
    row: usize,
    email: String,
    error_code: &'static str,
) -> BulkEnrollRowResult {
    BulkEnrollRowResult {
        row,
        email,
        status: "failed",
        user_id: None,
        enrollment_id: None,
        activation_code: None,
        expires_at: None,
        error_code: Some(error_code),
    }
}

/// `POST /api/v1/admin/classes/{id}/students/bulk` — creates student
/// accounts and enrolls them into one class, row by row with the
/// same semantics as `POST /admin/students/bulk-import`: a bad,
/// duplicate or over-capacity row never blocks the valid rows, each
/// created account gets its own 48-hour activation code returned
/// exactly once, and account + enrollment commit atomically per row
/// (a `CLASS_FULL` row leaves no orphan account). A completed or
/// cancelled class refuses the whole request before any account is
/// created. All rows succeeding answers `201`; any failed row
/// answers `422` `BULK_IMPORT_PARTIAL_FAILURE` whose `error.details`
/// carries the same per-row results.
#[utoipa::path(
    post,
    path = "/api/v1/admin/classes/{id}/students/bulk",
    tag = "scheduling",
    description = "Create up to 50 student accounts and enroll them into one class; per-row results report created rows (with one-time activation codes) and row errors such as CLASS_FULL. Requires permission enrollments:create.",
    params(("id" = String, Path, description = "Class id (UUID)")),
    request_body = BulkImportStudentsRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "All rows created and enrolled", body = Envelope<BulkEnrollStudentsResponse>), (status = 422, description = "BULK_IMPORT_PARTIAL_FAILURE; error details carry per-row results including activation codes of created rows", body = ErrorEnvelope), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn bulk_enroll_students(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Json(request): Json<BulkImportStudentsRequest>,
) -> Result<(StatusCode, Json<Envelope<BulkEnrollStudentsResponse>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "enrollments:create").await?;
    let center_id = require_center(&caller)?;
    let class = load_class(&state.pool, &center_id, &class_id, None).await?;
    // A closed class refuses the batch before any account exists;
    // the per-row insert re-checks under the lock in case the class
    // closes mid-batch.
    enrollment_decision(&class.status, ExistingEnrollment::None, 0, class.capacity)?;
    let plans = plan_bulk_import(&request.students)?;
    let role_ids =
        resolve_role_ids(&state.pool, Some(&center_id), &["STUDENT".to_string()]).await?;

    let mut results = Vec::with_capacity(plans.len());
    for (index, plan) in plans.into_iter().enumerate() {
        let row = index + 1;
        let result = match plan {
            BulkImportRowPlan::Failed { email, error_code } => {
                failed_bulk_enroll_row(row, email, error_code)
            }
            BulkImportRowPlan::Valid { email, full_name } => {
                // Fail fast on a full class instead of hashing a
                // placeholder password for an account that would roll
                // back; the locked insert stays authoritative.
                if count_active_enrollments(&state.pool, &class.id).await?
                    >= i64::from(class.capacity)
                {
                    failed_bulk_enroll_row(row, email, "CLASS_FULL")
                } else {
                    match create_student_account(
                        &state,
                        Some(&center_id),
                        caller.user_id(),
                        &email,
                        &full_name,
                        &role_ids,
                        Some(&class.id),
                    )
                    .await
                    {
                        Ok((user_id, code, expires_at, enrollment_id)) => BulkEnrollRowResult {
                            row,
                            email,
                            status: "created",
                            user_id: Some(user_id),
                            enrollment_id,
                            activation_code: Some(code),
                            expires_at: Some(expires_at),
                            error_code: None,
                        },
                        // Row-level refusals never block later rows;
                        // anything else (a real database failure)
                        // aborts so the admin can retry the
                        // unprocessed remainder instead of guessing.
                        Err(error)
                            if matches!(
                                error.code,
                                "EMAIL_ALREADY_EXISTS"
                                    | "PLAN_LIMIT_EXCEEDED"
                                    | "CLASS_FULL"
                                    | "ENROLLMENT_ALREADY_EXISTS"
                                    | "INVALID_STATE_TRANSITION"
                            ) =>
                        {
                            failed_bulk_enroll_row(row, email, error.code)
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
        };
        results.push(result);
    }

    let created_count = results.iter().filter(|r| r.status == "created").count();
    let failed_count = results.len() - created_count;
    let response = BulkEnrollStudentsResponse {
        created_count,
        failed_count,
        capacity: class.capacity,
        enrolled_count: count_active_enrollments(&state.pool, &class.id).await?,
        results,
    };
    if failed_count == 0 {
        return Ok((StatusCode::CREATED, Envelope::ok(response)));
    }
    Err(ApiError {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        code: "BULK_IMPORT_PARTIAL_FAILURE",
        message: "Some rows could not be imported.",
        details: Some(serde_json::to_value(&response).map_err(|_| ApiError::internal())?),
        retry_after_seconds: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_round_trip_and_reject_overflow() {
        assert_eq!(
            parse_date("2027-01-04", "d").unwrap().1,
            days_from_civil(2027, 1, 4)
        );
        assert!(parse_date("2027-02-30", "d").is_err());
        assert!(parse_date("04/01/2027", "d").is_err());
        assert_eq!(civil_from_days(days_from_civil(2028, 2, 29)), (2028, 2, 29));
    }

    #[test]
    fn weekdays_and_weekly_generation() {
        // 2027-01-04 is a Monday.
        let monday = parse_date("2027-01-04", "d").unwrap().1;
        assert_eq!(iso_weekday(monday), 1);
        assert_eq!(iso_weekday(monday + 6), 7);
        let sessions =
            generate_weekly_sessions(monday, monday + 13, &[1, 3], 18 * 60, 19 * 60 + 30, 420);
        assert_eq!(sessions.len(), 4);
        assert_eq!(sessions[0].0, "2027-01-04T18:00:00+07:00");
        assert_eq!(sessions[0].1, "2027-01-04T19:30:00+07:00");
        assert_eq!(sessions[3].0, "2027-01-13T18:00:00+07:00");
        assert_eq!(
            generate_weekly_sessions(monday, monday + 1, &[5], 600, 660, 420).len(),
            0
        );
    }

    #[test]
    fn overlap_is_half_open() {
        assert!(overlaps(0, 60, 30, 90));
        assert!(overlaps(30, 90, 0, 60));
        assert!(!overlaps(0, 60, 60, 120), "back-to-back must not conflict");
        assert!(!overlaps(60, 120, 0, 60));
    }

    #[test]
    fn datetime_parsing_honors_offsets() {
        let plus_seven = parse_datetime_minutes("2027-01-04T18:00:00+07:00", "t").unwrap();
        let utc = parse_datetime_minutes("2027-01-04T11:00:00Z", "t").unwrap();
        assert_eq!(plus_seven, utc);
        assert!(parse_datetime_minutes("2027-01-04 18:00", "t").is_err());
        assert!(parse_datetime_minutes("2027-01-04T18:00:30+07:00", "t").is_err());
        assert!(validate_window("2027-01-04T18:00:00+07:00", "2027-01-04T19:30:00+07:00").is_ok());
        assert!(validate_window("2027-01-04T19:30:00+07:00", "2027-01-04T18:00:00+07:00").is_err());
        assert!(validate_window("2027-01-04T18:00:00+07:00", "2027-01-04T18:10:00+07:00").is_err());
    }

    #[test]
    fn enrollment_decision_gates_status_duplicate_and_seats() {
        // Open class with a free seat enrolls.
        assert!(enrollment_decision("planned", ExistingEnrollment::None, 0, 20).is_ok());
        assert!(enrollment_decision("ongoing", ExistingEnrollment::None, 19, 20).is_ok());
        // Last seat taken: full, with the seat summary in details.
        let full = enrollment_decision("ongoing", ExistingEnrollment::None, 20, 20).unwrap_err();
        assert_eq!(full.code, "CLASS_FULL");
        assert_eq!(full.status, StatusCode::CONFLICT);
        assert_eq!(full.details.as_ref().unwrap()["capacity"], 20);
        assert_eq!(full.details.as_ref().unwrap()["enrolledCount"], 20);
        // Duplicate active enrollment conflicts even with seats free,
        // and wins over the full check as the more specific refusal.
        let duplicate =
            enrollment_decision("planned", ExistingEnrollment::Active, 1, 20).unwrap_err();
        assert_eq!(duplicate.code, "ENROLLMENT_ALREADY_EXISTS");
        assert_eq!(
            enrollment_decision("planned", ExistingEnrollment::Active, 20, 20)
                .unwrap_err()
                .code,
            "ENROLLMENT_ALREADY_EXISTS"
        );
        // Completed/cancelled classes take no new enrollments.
        for status in ["completed", "cancelled"] {
            let closed = enrollment_decision(status, ExistingEnrollment::None, 0, 20).unwrap_err();
            assert_eq!(closed.code, "INVALID_STATE_TRANSITION");
            assert_eq!(closed.status, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(closed.details.as_ref().unwrap()["classStatus"], status);
        }
        assert_eq!(available_seats(20, 7), 13);
        assert_eq!(available_seats(20, 20), 0);
        assert_eq!(available_seats(20, 25), 0, "never negative");
    }

    #[test]
    fn codes_and_choices_are_allowlisted() {
        assert_eq!(validate_code(" robo-101a ", "code").unwrap(), "ROBO-101A");
        assert!(validate_code("lớp 1", "code").is_err());
        assert_eq!(
            validate_choice(Some(" Ongoing "), &CLASS_STATUSES, "status")
                .unwrap()
                .as_deref(),
            Some("ongoing")
        );
        assert!(validate_choice(Some("open"), &CLASS_STATUSES, "status").is_err());
        assert!(parse_time("24:00", "t").is_err());
        assert_eq!(parse_time("18:30", "t").unwrap(), 18 * 60 + 30);
    }
}
