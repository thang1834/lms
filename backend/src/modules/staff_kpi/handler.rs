//! HTTP handlers for staff attendance and KPI (phase 8,
//! feature 55, issue #34): every staff role checks in
//! and out of their office shift (one work record per
//! person per work date in `Asia/Ho_Chi_Minh`, stamped by
//! the server clock), managers record or correct a shift
//! for someone else with a mandatory reason, and
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER` set monthly KPI
//! targets per staff member, record actual values and
//! evaluate them. The monthly summary rolls office
//! attendance, KPI targets, teaching timesheets
//! (`teacher_attendance`) and the approved/paid payroll
//! KPI bonus (`payroll_lines`) into one row per person,
//! reusing those tables instead of duplicating them.
//!
//! Boundary: backend only, no web UI in this slice. No
//! shift schedule exists yet, so a work record carries
//! no late/early judgement -- only stamps and worked
//! minutes; lateness stays measured on teaching sessions
//! where a schedule exists. Evaluated KPI does not feed
//! payroll: the bonus keeps its session-rating rule
//! until the owner settles how targets convert to money.
//! No biometric or GPS proof of presence is collected,
//! and no notification is sent.
//!
//! Assumptions pending the owner's word: one record per
//! staff member per work date, check-out closes today's
//! record only (a forgotten check-out is fixed by a
//! manager correction), the closed metric/unit lists,
//! scaled-integer target/actual values (percent in basis
//! points, score in hundredths), one live target per
//! staff/month/metric, weighted achievement capped at
//! 150% per target, and the role grants below.
//!
//! RBAC: `staff-attendance:record` and `staff-kpi:read`
//! go to the six staff roles (own rows only);
//! `staff-attendance:manage` (record/correct for others,
//! whole center) adds `CLASS_COORDINATOR` next to
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER`, like the teaching
//! timesheet; `staff-kpi:manage` is
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER` only. Every handler
//! additionally requires a matrix role plus a center
//! scope, so a custom role holding a permission alone
//! and a platform-level account reach nothing. A record
//! or target outside the caller's scope answers
//! `STAFF_WORK_RECORD_NOT_FOUND` /
//! `STAFF_KPI_TARGET_NOT_FOUND`, never leaking
//! existence. Audit metadata carries ids, dates, metric
//! and status only -- never notes or titles.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that check in/out and read their own KPI.
const STAFF_ROLES: [&str; 6] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "EXAMINER",
];
/// Roles that record/correct shifts for others.
const ATTENDANCE_MANAGER_ROLES: [&str; 3] =
    ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that set and evaluate KPI targets.
const KPI_MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Closed KPI metric catalog, in display order.
const METRIC_CODES: [&str; 8] = [
    "attendance_days",
    "teaching_sessions",
    "student_care",
    "enrollment",
    "revenue_vnd",
    "task_completion",
    "quality_score",
    "other",
];
/// Scaled-integer units for target/actual values.
const UNITS: [&str; 4] = ["count", "percent_bp", "vnd", "score_x100"];
/// KPI target lifecycle states.
const TARGET_STATUSES: [&str; 3] = ["open", "evaluated", "cancelled"];
/// Achievement cap per target: 150% in basis points, so
/// one overshot metric cannot mask the rest.
const ACHIEVEMENT_CAP_BP: i64 = 15_000;

/// Weighted achievement in basis points over evaluated
/// targets: each target scores
/// `min(actual * 10000 / target, 15000)`, weighted by
/// `weight_bp`. `None` when nothing is evaluated yet.
fn weighted_achievement_bp(evaluated: &[(i64, i64, i64)]) -> Option<i64> {
    let mut weighted_sum: i128 = 0;
    let mut weight_total: i128 = 0;
    for (target, actual, weight) in evaluated {
        if *target <= 0 || *weight <= 0 {
            continue;
        }
        let score = (i128::from(*actual) * 10_000 / i128::from(*target))
            .min(i128::from(ACHIEVEMENT_CAP_BP));
        weighted_sum += score * i128::from(*weight);
        weight_total += i128::from(*weight);
    }
    if weight_total == 0 {
        None
    } else {
        i64::try_from(weighted_sum / weight_total).ok()
    }
}

/// Worked minutes between two epoch-second stamps,
/// floored; `None` while still checked in.
fn worked_minutes(check_in_epoch: i64, check_out_epoch: Option<i64>) -> Option<i64> {
    check_out_epoch.map(|out| ((out - check_in_epoch).max(0)) / 60)
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Self check-in/out; the server stamps the time, the
/// client never sends it.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct StaffCheckInOutRequest {
    /// Optional note, 1-500 characters.
    pub note: Option<String>,
}

/// Manager records one shift for a staff member.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateStaffWorkRecordRequest {
    /// Staff account of this center holding a staff role.
    pub staff_user_id: String,
    /// Work date `YYYY-MM-DD` (`Asia/Ho_Chi_Minh`).
    pub work_date: String,
    /// ISO-8601 timestamp with an explicit offset.
    pub check_in_at: String,
    /// ISO-8601 timestamp with an explicit offset, not
    /// before check-in.
    pub check_out_at: Option<String>,
    /// Mandatory reason for recording on behalf, 1-500
    /// characters.
    pub note: String,
}

/// Manager correction of one work record; at least the
/// reason is always required.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStaffWorkRecordRequest {
    /// New check-in, ISO-8601 with an explicit offset.
    pub check_in_at: Option<String>,
    /// New check-out, ISO-8601 with an explicit offset.
    pub check_out_at: Option<String>,
    /// Clear the check-out (reopen the shift).
    pub clear_check_out: Option<bool>,
    /// Mandatory correction reason, 1-500 characters; it
    /// replaces the stored note.
    pub note: String,
}

/// One office-shift work record.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StaffWorkRecord {
    pub id: String,
    pub staff_user_id: String,
    pub staff_name: String,
    /// `YYYY-MM-DD` in `Asia/Ho_Chi_Minh`.
    pub work_date: String,
    pub check_in_at: String,
    pub check_out_at: Option<String>,
    /// Floored minutes between the stamps; null while
    /// still checked in.
    pub worked_minutes: Option<i64>,
    /// `self` or `manager`.
    pub source: String,
    pub note: Option<String>,
    pub recorded_by: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListStaffWorkRecordsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Reporting month `YYYY-MM`; defaults to the current
    /// month in `Asia/Ho_Chi_Minh`.
    pub period_month: Option<String>,
    /// Managers may filter one staff member; other staff
    /// always see only their own records.
    pub staff_user_id: Option<String>,
}

/// Create one monthly KPI target for a staff member.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateStaffKpiTargetRequest {
    /// Staff account of this center holding a staff role.
    pub staff_user_id: String,
    /// Target month `YYYY-MM`.
    pub period_month: String,
    /// One of the closed metric codes.
    pub metric_code: String,
    /// Display title, 1-200 characters.
    pub title: String,
    /// `count`, `percent_bp`, `vnd` or `score_x100`;
    /// defaults to `count`.
    pub unit: Option<String>,
    /// Scaled integer target, above zero (percent in
    /// basis points, score in hundredths).
    pub target_value: i64,
    /// Share of the monthly evaluation in basis points,
    /// 1-10000; defaults to 10000.
    pub weight_bp: Option<i64>,
    /// Optional note, 1-1000 characters.
    pub note: Option<String>,
}

/// Update/evaluate one KPI target; omitted fields keep
/// their stored value.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStaffKpiTargetRequest {
    pub title: Option<String>,
    pub unit: Option<String>,
    pub target_value: Option<i64>,
    /// Recorded actual, scaled like the target; required
    /// before evaluating.
    pub actual_value: Option<i64>,
    pub weight_bp: Option<i64>,
    /// `open`, `evaluated` or `cancelled`. Evaluating
    /// stamps who/when; reopening clears the stamp.
    pub status: Option<String>,
    /// Note, 1-1000 characters; replaces the stored note.
    pub note: Option<String>,
}

/// One monthly KPI target.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StaffKpiTarget {
    pub id: String,
    pub staff_user_id: String,
    pub staff_name: String,
    /// `YYYY-MM`.
    pub period_month: String,
    pub metric_code: String,
    pub title: String,
    pub unit: String,
    pub target_value: i64,
    pub actual_value: Option<i64>,
    pub weight_bp: i64,
    /// `open`, `evaluated` or `cancelled`.
    pub status: String,
    /// Capped achievement in basis points once evaluated;
    /// null before that.
    pub achievement_bp: Option<i64>,
    pub evaluated_by: Option<String>,
    pub evaluated_at: Option<String>,
    pub note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListStaffKpiTargetsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Target month `YYYY-MM`; defaults to the current
    /// month in `Asia/Ho_Chi_Minh`.
    pub period_month: Option<String>,
    /// Managers may filter one staff member; other staff
    /// always see only their own targets.
    pub staff_user_id: Option<String>,
    /// `open`, `evaluated` or `cancelled`.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct StaffKpiSummaryQuery {
    /// Reporting month `YYYY-MM`; defaults to the current
    /// month in `Asia/Ho_Chi_Minh`.
    pub period_month: Option<String>,
}

/// One staff member's month: office attendance, KPI
/// targets, teaching timesheet and payroll KPI bonus,
/// each read from its own source table.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StaffKpiSummaryRow {
    pub staff_user_id: String,
    pub staff_name: String,
    /// Office work records in the month.
    pub work_days: i64,
    /// Summed worked minutes of closed records.
    pub worked_minutes: i64,
    /// Records still missing a check-out.
    pub missing_check_out_days: i64,
    /// Teaching sessions checked in during the month
    /// (`teacher_attendance`, sessions starting in the
    /// month, not cancelled).
    pub teaching_sessions: i64,
    pub teaching_minutes: i64,
    pub teaching_late_minutes: i64,
    /// Live KPI targets of the month, cancelled excluded.
    pub kpi_target_count: i64,
    pub kpi_evaluated_count: i64,
    /// Weighted achievement in basis points over
    /// evaluated targets; null when none evaluated.
    pub weighted_achievement_bp: Option<i64>,
    /// KPI bonus on the approved/paid payroll run of the
    /// month, whole VND; 0 when no such run/line.
    pub payroll_kpi_bonus_vnd: i64,
}

/// Monthly staff attendance/KPI summary. KPI managers
/// see every staff member with activity or targets in
/// the month; other staff see only their own row.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StaffKpiSummary {
    pub period_month: String,
    pub rows: Vec<StaffKpiSummaryRow>,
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

/// Strict `YYYY-MM` with a real month and a plausible
/// year, the same rule as the operating-cost ledger.
fn validate_period_month(raw: &str) -> Result<(String, i64, i64), ApiError> {
    let value = raw.trim();
    let bytes = value.as_bytes();
    let shape_ok = bytes.len() == 7
        && bytes[4] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..].iter().all(u8::is_ascii_digit);
    if !shape_ok {
        return Err(ApiError::validation(
            "periodMonth must be a reporting month in YYYY-MM format.",
        ));
    }
    let year: i64 = value[..4].parse().unwrap_or(0);
    let month: i64 = value[5..].parse().unwrap_or(0);
    if !(2000..=2100).contains(&year) || !(1..=12).contains(&month) {
        return Err(ApiError::validation(
            "periodMonth must be a reporting month in YYYY-MM format.",
        ));
    }
    Ok((value.to_string(), year, month))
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

/// Strict calendar date `YYYY-MM-DD`.
fn validate_work_date(raw: &str) -> Result<String, ApiError> {
    let message = "workDate must be a calendar date in YYYY-MM-DD format.";
    let value = raw.trim();
    let bytes = value.as_bytes();
    let shape_ok = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..].iter().all(u8::is_ascii_digit);
    if !shape_ok {
        return Err(ApiError::validation(message));
    }
    let year: i64 = value[..4].parse().unwrap_or(0);
    let month: i64 = value[5..7].parse().unwrap_or(0);
    let day: i64 = value[8..].parse().unwrap_or(0);
    if !(2000..=2100).contains(&year)
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
    {
        return Err(ApiError::validation(message));
    }
    Ok(value.to_string())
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

/// ISO-8601 timestamp with an explicit offset, shape-
/// and calendar-checked; returns the trimmed text and
/// its epoch seconds so check-in/out order is validated
/// before the database cast.
fn validate_timestamp(message: &'static str, raw: &str) -> Result<(String, i64), ApiError> {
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

fn validate_weight_bp(raw: Option<i64>) -> Result<i64, ApiError> {
    let weight = raw.unwrap_or(10_000);
    if (1..=10_000).contains(&weight) {
        Ok(weight)
    } else {
        Err(ApiError::validation(
            "weightBp must be between 1 and 10000 basis points.",
        ))
    }
}

struct ValidatedWorkRecord {
    staff_user_id: String,
    work_date: String,
    check_in_at: String,
    check_out_at: Option<String>,
    note: String,
}

fn validate_work_record(
    request: CreateStaffWorkRecordRequest,
) -> Result<ValidatedWorkRecord, ApiError> {
    let (check_in_at, check_in_epoch) = validate_timestamp(
        "checkInAt must be an ISO-8601 timestamp with an explicit offset.",
        &request.check_in_at,
    )?;
    let check_out_at = match request.check_out_at {
        None => None,
        Some(raw) => {
            let (text, epoch) = validate_timestamp(
                "checkOutAt must be an ISO-8601 timestamp with an explicit offset.",
                &raw,
            )?;
            if epoch < check_in_epoch {
                return Err(ApiError::validation(
                    "checkOutAt must not be before checkInAt.",
                ));
            }
            Some(text)
        }
    };
    Ok(ValidatedWorkRecord {
        staff_user_id: validate_uuid("staffUserId must be a UUID.", &request.staff_user_id)?,
        work_date: validate_work_date(&request.work_date)?,
        check_in_at,
        check_out_at,
        note: validate_required_text(
            "note must give the reason for recording on behalf, 1-500 characters.",
            &request.note,
            500,
        )?,
    })
}

struct ValidatedTarget {
    staff_user_id: String,
    period_month: String,
    year: i64,
    month: i64,
    metric_code: String,
    title: String,
    unit: String,
    target_value: i64,
    weight_bp: i64,
    note: Option<String>,
}

fn validate_target(request: CreateStaffKpiTargetRequest) -> Result<ValidatedTarget, ApiError> {
    if request.target_value <= 0 {
        return Err(ApiError::validation(
            "targetValue must be a scaled integer above zero.",
        ));
    }
    let (period_month, year, month) = validate_period_month(&request.period_month)?;
    Ok(ValidatedTarget {
        staff_user_id: validate_uuid("staffUserId must be a UUID.", &request.staff_user_id)?,
        period_month,
        year,
        month,
        metric_code: validate_choice(
            "metricCode must be one of the closed staff KPI metric codes.",
            Some(request.metric_code),
            &METRIC_CODES,
            "other",
        )?,
        title: validate_required_text("title must be 1-200 characters.", &request.title, 200)?,
        unit: validate_choice(
            "unit must be one of count, percent_bp, vnd, score_x100.",
            request.unit,
            &UNITS,
            "count",
        )?,
        target_value: request.target_value,
        weight_bp: validate_weight_bp(request.weight_bp)?,
        note: validate_optional_text("note must be 1-1000 characters.", request.note, 1000)?,
    })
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

fn work_record_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "STAFF_WORK_RECORD_NOT_FOUND",
        "Staff work record not found.",
    )
}

fn target_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "STAFF_KPI_TARGET_NOT_FOUND",
        "Staff KPI target not found.",
    )
}

fn already_checked_in() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "STAFF_ALREADY_CHECKED_IN",
        "A work record already exists for this staff member on this work date.",
    )
}

fn not_checked_in() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "STAFF_NOT_CHECKED_IN",
        "No open work record for today to check out of.",
    )
}

fn already_checked_out() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "STAFF_ALREADY_CHECKED_OUT",
        "Today's work record is already checked out.",
    )
}

fn target_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "STAFF_KPI_TARGET_EXISTS",
        "A KPI target for this staff member, month and metric already exists.",
    )
}

fn target_invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "STAFF_KPI_TARGET_INVALID_TRANSITION",
        "This KPI target cannot move to that status.",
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
    is_attendance_manager: bool,
    is_kpi_manager: bool,
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing.
/// Manager flags additionally require the manage
/// permission in the database, so a manager role
/// stripped of it is plain staff.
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
    let manage_permissions = sqlx::query_scalar::<_, String>(
        "SELECT p.code FROM user_roles ur \
         JOIN roles r ON r.id = ur.role_id \
         JOIN role_permissions rp ON rp.role_id = r.id \
         JOIN permissions p ON p.id = rp.permission_id \
         WHERE ur.user_id = $1::uuid \
           AND p.code IN ('staff-attendance:manage', 'staff-kpi:manage')",
    )
    .bind(authorized.user_id())
    .fetch_all(&state.pool)
    .await?;
    let is_attendance_manager = manage_permissions
        .iter()
        .any(|code| code == "staff-attendance:manage")
        && roles
            .iter()
            .any(|role| ATTENDANCE_MANAGER_ROLES.contains(&role.as_str()));
    let is_kpi_manager = manage_permissions
        .iter()
        .any(|code| code == "staff-kpi:manage")
        && roles
            .iter()
            .any(|role| KPI_MANAGER_ROLES.contains(&role.as_str()));
    Ok(Caller {
        authorized,
        center_id,
        is_attendance_manager,
        is_kpi_manager,
    })
}

/// Audit row inside the caller's transaction. Metadata
/// carries ids, dates, metric and status only -- never
/// notes or titles.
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

/// Resolves the reporting month (default: current month
/// in `Asia/Ho_Chi_Minh`) and the generation timestamp.
async fn resolve_period(
    state: &AppState,
    raw: Option<&str>,
) -> Result<(String, i64, i64, String), ApiError> {
    if let Some(raw) = raw {
        let (period_month, year, month) = validate_period_month(raw)?;
        let generated_at: String = sqlx::query_scalar("SELECT now()::text")
            .fetch_one(&state.pool)
            .await?;
        return Ok((period_month, year, month, generated_at));
    }
    let row = sqlx::query(
        "SELECT to_char(now() AT TIME ZONE 'Asia/Ho_Chi_Minh', 'YYYY-MM') \
             AS period_month, now()::text AS generated_at",
    )
    .fetch_one(&state.pool)
    .await?;
    let period_month: String = row.try_get("period_month")?;
    let (_, year, month) = validate_period_month(&period_month)?;
    Ok((period_month, year, month, row.try_get("generated_at")?))
}

/// The named account must be an active staff member of
/// the caller's center; anything else is a validation
/// error that does not reveal other centers' accounts.
async fn require_staff_member(
    pool: &sqlx::PgPool,
    center_id: &str,
    staff_user_id: &str,
) -> Result<(), ApiError> {
    let exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS ( \
             SELECT 1 FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id \
             WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
               AND u.status = 'active' \
               AND r.code = ANY($3))",
    )
    .bind(staff_user_id)
    .bind(center_id)
    .bind(STAFF_ROLES.as_slice())
    .fetch_one(pool)
    .await?;
    if exists {
        Ok(())
    } else {
        Err(ApiError::validation(
            "staffUserId must be an active staff account of this center.",
        ))
    }
}

const WORK_RECORD_SELECT: &str = "SELECT w.id::text AS id, \
    w.staff_user_id::text AS staff_user_id, \
    staff.full_name AS staff_name, \
    w.work_date::text AS work_date, \
    w.check_in_at::text AS check_in_at, \
    w.check_out_at::text AS check_out_at, \
    EXTRACT(EPOCH FROM w.check_in_at)::bigint AS check_in_epoch, \
    EXTRACT(EPOCH FROM w.check_out_at)::bigint AS check_out_epoch, \
    w.source, w.note, \
    w.recorded_by::text AS recorded_by, \
    w.created_at::text AS created_at, \
    w.updated_at::text AS updated_at \
    FROM staff_work_records w \
    JOIN users staff ON staff.id = w.staff_user_id";

fn work_record_from_row(row: &sqlx::postgres::PgRow) -> Result<StaffWorkRecord, ApiError> {
    let check_in_epoch: i64 = row.try_get("check_in_epoch")?;
    let check_out_epoch: Option<i64> = row.try_get("check_out_epoch")?;
    Ok(StaffWorkRecord {
        id: row.try_get("id")?,
        staff_user_id: row.try_get("staff_user_id")?,
        staff_name: row.try_get("staff_name")?,
        work_date: row.try_get("work_date")?,
        check_in_at: row.try_get("check_in_at")?,
        check_out_at: row.try_get("check_out_at")?,
        worked_minutes: worked_minutes(check_in_epoch, check_out_epoch),
        source: row.try_get("source")?,
        note: row.try_get("note")?,
        recorded_by: row.try_get("recorded_by")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_work_record(
    pool: &sqlx::PgPool,
    center_id: &str,
    record_id: &str,
) -> Result<StaffWorkRecord, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{WORK_RECORD_SELECT} WHERE w.id = $1::uuid \
           AND w.center_id = $2::uuid AND w.deleted_at IS NULL"
    )))
    .bind(record_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => work_record_from_row(&row),
        None => Err(work_record_not_found()),
    }
}

const TARGET_SELECT: &str = "SELECT t.id::text AS id, \
    t.staff_user_id::text AS staff_user_id, \
    staff.full_name AS staff_name, \
    t.period_year, t.period_month, t.metric_code, t.title, \
    t.unit, t.target_value, t.actual_value, t.weight_bp, \
    t.status, t.evaluated_by::text AS evaluated_by, \
    t.evaluated_at::text AS evaluated_at, t.note, \
    t.created_at::text AS created_at, \
    t.updated_at::text AS updated_at \
    FROM staff_kpi_targets t \
    JOIN users staff ON staff.id = t.staff_user_id";

fn target_from_row(row: &sqlx::postgres::PgRow) -> Result<StaffKpiTarget, ApiError> {
    let year: i32 = row.try_get("period_year")?;
    let month: i32 = row.try_get("period_month")?;
    let target_value: i64 = row.try_get("target_value")?;
    let actual_value: Option<i64> = row.try_get("actual_value")?;
    let status: String = row.try_get("status")?;
    let achievement_bp = if status == "evaluated" {
        actual_value.and_then(|actual| weighted_achievement_bp(&[(target_value, actual, 10_000)]))
    } else {
        None
    };
    Ok(StaffKpiTarget {
        id: row.try_get("id")?,
        staff_user_id: row.try_get("staff_user_id")?,
        staff_name: row.try_get("staff_name")?,
        period_month: format!("{year:04}-{month:02}"),
        metric_code: row.try_get("metric_code")?,
        title: row.try_get("title")?,
        unit: row.try_get("unit")?,
        target_value,
        actual_value,
        weight_bp: i64::from(row.try_get::<i32, _>("weight_bp")?),
        status,
        achievement_bp,
        evaluated_by: row.try_get("evaluated_by")?,
        evaluated_at: row.try_get("evaluated_at")?,
        note: row.try_get("note")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_target(
    pool: &sqlx::PgPool,
    center_id: &str,
    target_id: &str,
) -> Result<StaffKpiTarget, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{TARGET_SELECT} WHERE t.id = $1::uuid \
           AND t.center_id = $2::uuid AND t.deleted_at IS NULL"
    )))
    .bind(target_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => target_from_row(&row),
        None => Err(target_not_found()),
    }
}

// ---------------------------------------------------------------------
// Endpoints: office-shift attendance
// ---------------------------------------------------------------------

/// `POST /api/v1/staff-attendance/check-in` — own shift
/// starts now.
#[utoipa::path(
    post,
    path = "/api/v1/staff-attendance/check-in",
    tag = "staff-attendance",
    description = "Check in to the caller's own office shift (phase 8, feature 55): the server stamps checkInAt from its clock and derives workDate in Asia/Ho_Chi_Minh; the client never sends a time. One live record per staff member per work date -- a second check-in the same day answers 409 STAFF_ALREADY_CHECKED_IN, and a manager correction is the way to fix a wrong stamp. No late/early judgement is made (no shift schedule exists yet) and no biometric/GPS proof is collected. Requires permission staff-attendance:record (the six staff roles, own shift only).",
    request_body = StaffCheckInOutRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Checked in; the work record", body = Envelope<StaffWorkRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn staff_check_in(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<StaffCheckInOutRequest>,
) -> Result<(StatusCode, Json<Envelope<StaffWorkRecord>>), ApiError> {
    let caller = authorize(&state, &headers, "staff-attendance:record", &STAFF_ROLES).await?;
    let note = validate_optional_text("note must be 1-500 characters.", request.note, 500)?;

    let mut tx = state.pool.begin().await?;
    let record_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO staff_work_records \
             (center_id, staff_user_id, work_date, check_in_at, \
              source, note, recorded_by, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, \
                 (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date, \
                 now(), 'self', $3, $2::uuid, $2::uuid, $2::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(note.as_deref())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| map_unique_error(error, already_checked_in))?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "staff_attendance.checked_in",
        "staff_work_record",
        &record_id,
        serde_json::json!({ "staffUserId": caller.authorized.user_id(), "source": "self" }),
    )
    .await?;
    tx.commit().await?;

    let record = fetch_work_record(&state.pool, &caller.center_id, &record_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(record)))
}

/// `POST /api/v1/staff-attendance/check-out` — own shift
/// ends now.
#[utoipa::path(
    post,
    path = "/api/v1/staff-attendance/check-out",
    tag = "staff-attendance",
    description = "Check out of the caller's own office shift (phase 8, feature 55): closes today's (Asia/Ho_Chi_Minh) open work record with a server stamp and reports floored workedMinutes. No record today answers 409 STAFF_NOT_CHECKED_IN and an already closed record 409 STAFF_ALREADY_CHECKED_OUT; a forgotten check-out from an earlier day is fixed by a manager correction, never silently backdated here. Requires permission staff-attendance:record (the six staff roles, own shift only).",
    request_body = StaffCheckInOutRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Checked out; the closed work record", body = Envelope<StaffWorkRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn staff_check_out(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<StaffCheckInOutRequest>,
) -> Result<Json<Envelope<StaffWorkRecord>>, ApiError> {
    let caller = authorize(&state, &headers, "staff-attendance:record", &STAFF_ROLES).await?;
    let note = validate_optional_text("note must be 1-500 characters.", request.note, 500)?;

    let mut tx = state.pool.begin().await?;
    let existing = sqlx::query(
        "SELECT id::text AS id, check_out_at IS NOT NULL AS closed \
         FROM staff_work_records \
         WHERE center_id = $1::uuid AND staff_user_id = $2::uuid \
           AND work_date = (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(existing) = existing else {
        return Err(not_checked_in());
    };
    if existing.try_get::<bool, _>("closed")? {
        return Err(already_checked_out());
    }
    let record_id: String = existing.try_get("id")?;
    sqlx::query(
        "UPDATE staff_work_records \
         SET check_out_at = now(), \
             note = COALESCE($3, note), \
             updated_at = now(), updated_by = $2::uuid \
         WHERE id = $1::uuid AND center_id = $4::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&record_id)
    .bind(caller.authorized.user_id())
    .bind(note.as_deref())
    .bind(&caller.center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "staff_attendance.checked_out",
        "staff_work_record",
        &record_id,
        serde_json::json!({ "staffUserId": caller.authorized.user_id(), "source": "self" }),
    )
    .await?;
    tx.commit().await?;

    let record = fetch_work_record(&state.pool, &caller.center_id, &record_id).await?;
    Ok(Envelope::ok(record))
}

/// `GET /api/v1/staff-attendance/records` — work records
/// of one month, scoped by role.
#[utoipa::path(
    get,
    path = "/api/v1/staff-attendance/records",
    tag = "staff-attendance",
    description = "List office-shift work records of one reporting month (phase 8, feature 55): periodMonth YYYY-MM defaults to the current month in Asia/Ho_Chi_Minh, newest work date first, paginated page/perPage (default 20, max 100). Attendance managers (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR with staff-attendance:manage) see the whole center and may filter staffUserId; other staff always see only their own records and a staffUserId filter never widens that. Requires permission staff-attendance:record (the six staff roles).",
    params(ListStaffWorkRecordsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of work records with pagination meta", body = Envelope<Vec<StaffWorkRecord>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_staff_work_records(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListStaffWorkRecordsQuery>,
) -> Result<Json<Envelope<Vec<StaffWorkRecord>>>, ApiError> {
    let caller = authorize(&state, &headers, "staff-attendance:record", &STAFF_ROLES).await?;
    let (_, year, month, _) = resolve_period(&state, query.period_month.as_deref()).await?;
    let staff_filter = match query.staff_user_id {
        Some(raw) => Some(validate_uuid("staffUserId must be a UUID.", &raw)?),
        None => None,
    };
    // Scope is enforced in the query: non-managers are
    // pinned to their own rows whatever they ask for.
    let scoped_staff: Option<String> = if caller.is_attendance_manager {
        staff_filter
    } else {
        Some(caller.authorized.user_id().to_string())
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM staff_work_records \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND work_date >= make_date($2::int, $3::int, 1) \
           AND work_date < make_date($2::int, $3::int, 1) + interval '1 month' \
           AND ($4::uuid IS NULL OR staff_user_id = $4::uuid)",
    )
    .bind(&caller.center_id)
    .bind(year)
    .bind(month)
    .bind(scoped_staff.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{WORK_RECORD_SELECT} \
         WHERE w.center_id = $1::uuid AND w.deleted_at IS NULL \
           AND w.work_date >= make_date($2::int, $3::int, 1) \
           AND w.work_date < make_date($2::int, $3::int, 1) + interval '1 month' \
           AND ($4::uuid IS NULL OR w.staff_user_id = $4::uuid) \
         ORDER BY w.work_date DESC, staff.full_name ASC, w.check_in_at DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&caller.center_id)
    .bind(year)
    .bind(month)
    .bind(scoped_staff.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let records = rows
        .iter()
        .map(work_record_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(records, page_meta(page, per_page, total)))
}

/// `POST /api/v1/staff-attendance/records` — a manager
/// records a shift for a staff member.
#[utoipa::path(
    post,
    path = "/api/v1/staff-attendance/records",
    tag = "staff-attendance",
    description = "Record one office shift for a staff member of the caller's center (phase 8, feature 55), for a missed self check-in: staffUserId must be an active staff account of this center, workDate is the Asia/Ho_Chi_Minh work date, checkInAt/checkOutAt are ISO-8601 with an explicit offset (check-out not before check-in) and note must give the reason for recording on behalf. One live record per staff member per work date: a duplicate answers 409 STAFF_ALREADY_CHECKED_IN and the existing row is corrected instead. Requires permission staff-attendance:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = CreateStaffWorkRecordRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded; the work record", body = Envelope<StaffWorkRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_staff_work_record(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateStaffWorkRecordRequest>,
) -> Result<(StatusCode, Json<Envelope<StaffWorkRecord>>), ApiError> {
    let caller = authorize(
        &state,
        &headers,
        "staff-attendance:manage",
        &ATTENDANCE_MANAGER_ROLES,
    )
    .await?;
    let validated = validate_work_record(request)?;
    require_staff_member(&state.pool, &caller.center_id, &validated.staff_user_id).await?;

    let mut tx = state.pool.begin().await?;
    let record_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO staff_work_records \
             (center_id, staff_user_id, work_date, check_in_at, \
              check_out_at, source, note, recorded_by, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::date, $4::timestamptz, \
                 $5::timestamptz, 'manager', $6, $7::uuid, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&validated.staff_user_id)
    .bind(&validated.work_date)
    .bind(&validated.check_in_at)
    .bind(validated.check_out_at.as_deref())
    .bind(&validated.note)
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| map_unique_error(error, already_checked_in))?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "staff_attendance.record_created",
        "staff_work_record",
        &record_id,
        serde_json::json!({
            "staffUserId": validated.staff_user_id,
            "workDate": validated.work_date,
            "source": "manager",
        }),
    )
    .await?;
    tx.commit().await?;

    let record = fetch_work_record(&state.pool, &caller.center_id, &record_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(record)))
}

/// `PUT /api/v1/staff-attendance/records/{id}` — a
/// manager corrects one work record.
#[utoipa::path(
    put,
    path = "/api/v1/staff-attendance/records/{id}",
    tag = "staff-attendance",
    description = "Correct one office-shift work record of the caller's center (phase 8, feature 55): checkInAt/checkOutAt may move (ISO-8601 with an explicit offset, check-out not before check-in), clearCheckOut reopens the shift, and note must always give the correction reason and replaces the stored note. The staff member and work date never change; a record of another center answers 404 STAFF_WORK_RECORD_NOT_FOUND. Requires permission staff-attendance:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "Work record id")),
    request_body = UpdateStaffWorkRecordRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Corrected; the work record", body = Envelope<StaffWorkRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_staff_work_record(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(record_id): Path<String>,
    Json(request): Json<UpdateStaffWorkRecordRequest>,
) -> Result<Json<Envelope<StaffWorkRecord>>, ApiError> {
    let caller = authorize(
        &state,
        &headers,
        "staff-attendance:manage",
        &ATTENDANCE_MANAGER_ROLES,
    )
    .await?;
    let record_id = validate_uuid("id must be a UUID.", &record_id)?;
    let note = validate_required_text(
        "note must give the correction reason, 1-500 characters.",
        &request.note,
        500,
    )?;
    let check_in = match request.check_in_at {
        None => None,
        Some(raw) => Some(validate_timestamp(
            "checkInAt must be an ISO-8601 timestamp with an explicit offset.",
            &raw,
        )?),
    };
    let check_out = match request.check_out_at {
        None => None,
        Some(raw) => Some(validate_timestamp(
            "checkOutAt must be an ISO-8601 timestamp with an explicit offset.",
            &raw,
        )?),
    };
    if check_out.is_some() && request.clear_check_out == Some(true) {
        return Err(ApiError::validation(
            "checkOutAt and clearCheckOut cannot be sent together.",
        ));
    }
    let current = fetch_work_record(&state.pool, &caller.center_id, &record_id).await?;
    // Order is checked against the effective stamps, so a
    // one-sided correction cannot invert the shift. The
    // stored stamps are read as epochs: their text form
    // is PostgreSQL's, not the client's ISO-8601.
    let stored = sqlx::query(
        "SELECT EXTRACT(EPOCH FROM check_in_at)::bigint AS in_epoch, \
                EXTRACT(EPOCH FROM check_out_at)::bigint AS out_epoch \
         FROM staff_work_records \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&record_id)
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    let stored_in: i64 = stored.try_get("in_epoch")?;
    let stored_out: Option<i64> = stored.try_get("out_epoch")?;
    let effective_in = check_in.as_ref().map_or(stored_in, |(_, epoch)| *epoch);
    let effective_out = if request.clear_check_out == Some(true) {
        None
    } else {
        check_out
            .as_ref()
            .map_or(stored_out, |(_, epoch)| Some(*epoch))
    };
    if let Some(out_epoch) = effective_out {
        if out_epoch < effective_in {
            return Err(ApiError::validation(
                "checkOutAt must not be before checkInAt.",
            ));
        }
    }

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE staff_work_records \
         SET check_in_at = COALESCE($3::timestamptz, check_in_at), \
             check_out_at = CASE \
                 WHEN $5 THEN NULL \
                 ELSE COALESCE($4::timestamptz, check_out_at) END, \
             note = $6, updated_at = now(), updated_by = $2::uuid \
         WHERE id = $1::uuid AND center_id = $7::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&record_id)
    .bind(caller.authorized.user_id())
    .bind(check_in.as_ref().map(|(text, _)| text.as_str()))
    .bind(check_out.as_ref().map(|(text, _)| text.as_str()))
    .bind(request.clear_check_out.unwrap_or(false))
    .bind(&note)
    .bind(&caller.center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "staff_attendance.record_corrected",
        "staff_work_record",
        &record_id,
        serde_json::json!({
            "staffUserId": current.staff_user_id,
            "workDate": current.work_date,
            "source": "manager",
        }),
    )
    .await?;
    tx.commit().await?;

    let record = fetch_work_record(&state.pool, &caller.center_id, &record_id).await?;
    Ok(Envelope::ok(record))
}

// ---------------------------------------------------------------------
// Endpoints: monthly KPI targets
// ---------------------------------------------------------------------

/// `POST /api/v1/staff-kpi/targets` — a KPI manager sets
/// one monthly target.
#[utoipa::path(
    post,
    path = "/api/v1/staff-kpi/targets",
    tag = "staff-kpi",
    description = "Create one monthly KPI target for a staff member of the caller's center (phase 8, feature 55): periodMonth YYYY-MM, metricCode from the closed catalog (attendance_days, teaching_sessions, student_care, enrollment, revenue_vnd, task_completion, quality_score, other), title 1-200 characters, unit count/percent_bp/vnd/score_x100 with targetValue a scaled integer above zero (percent in basis points, score in hundredths, never a float) and weightBp 1-10000 as the share of the monthly evaluation. One live target per staff member, month and metric: a duplicate answers 409 STAFF_KPI_TARGET_EXISTS. The target starts open with no actual value. Requires permission staff-kpi:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = CreateStaffKpiTargetRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created; the KPI target", body = Envelope<StaffKpiTarget>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_staff_kpi_target(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateStaffKpiTargetRequest>,
) -> Result<(StatusCode, Json<Envelope<StaffKpiTarget>>), ApiError> {
    let caller = authorize(&state, &headers, "staff-kpi:manage", &KPI_MANAGER_ROLES).await?;
    let validated = validate_target(request)?;
    require_staff_member(&state.pool, &caller.center_id, &validated.staff_user_id).await?;

    let mut tx = state.pool.begin().await?;
    let target_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO staff_kpi_targets \
             (center_id, staff_user_id, period_year, period_month, \
              metric_code, title, unit, target_value, weight_bp, \
              note, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $8, $9, \
                 $10, $11::uuid, $11::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&validated.staff_user_id)
    .bind(validated.year)
    .bind(validated.month)
    .bind(&validated.metric_code)
    .bind(&validated.title)
    .bind(&validated.unit)
    .bind(validated.target_value)
    .bind(validated.weight_bp)
    .bind(validated.note.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| map_unique_error(error, target_exists))?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "staff_kpi.target_created",
        "staff_kpi_target",
        &target_id,
        serde_json::json!({
            "staffUserId": validated.staff_user_id,
            "periodMonth": validated.period_month,
            "metricCode": validated.metric_code,
        }),
    )
    .await?;
    tx.commit().await?;

    let target = fetch_target(&state.pool, &caller.center_id, &target_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(target)))
}

/// `GET /api/v1/staff-kpi/targets` — targets of one
/// month, scoped by role.
#[utoipa::path(
    get,
    path = "/api/v1/staff-kpi/targets",
    tag = "staff-kpi",
    description = "List monthly KPI targets (phase 8, feature 55): periodMonth YYYY-MM defaults to the current month in Asia/Ho_Chi_Minh, optional status filter (open/evaluated/cancelled), staff name then metric order, paginated page/perPage (default 20, max 100). KPI managers (SUPER_ADMIN/ACADEMIC_MANAGER with staff-kpi:manage) see the whole center and may filter staffUserId; other staff always see only their own targets. Evaluated rows carry capped achievementBp. Requires permission staff-kpi:read (the six staff roles).",
    params(ListStaffKpiTargetsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of KPI targets with pagination meta", body = Envelope<Vec<StaffKpiTarget>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_staff_kpi_targets(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListStaffKpiTargetsQuery>,
) -> Result<Json<Envelope<Vec<StaffKpiTarget>>>, ApiError> {
    let caller = authorize(&state, &headers, "staff-kpi:read", &STAFF_ROLES).await?;
    let (_, year, month, _) = resolve_period(&state, query.period_month.as_deref()).await?;
    let staff_filter = match query.staff_user_id {
        Some(raw) => Some(validate_uuid("staffUserId must be a UUID.", &raw)?),
        None => None,
    };
    let status_filter = match query.status {
        Some(raw) => Some(validate_choice(
            "status must be one of open, evaluated, cancelled.",
            Some(raw),
            &TARGET_STATUSES,
            "open",
        )?),
        None => None,
    };
    let scoped_staff: Option<String> = if caller.is_kpi_manager {
        staff_filter
    } else {
        Some(caller.authorized.user_id().to_string())
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM staff_kpi_targets \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND period_year = $2 AND period_month = $3 \
           AND ($4::uuid IS NULL OR staff_user_id = $4::uuid) \
           AND ($5::text IS NULL OR status = $5)",
    )
    .bind(&caller.center_id)
    .bind(year)
    .bind(month)
    .bind(scoped_staff.as_deref())
    .bind(status_filter.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{TARGET_SELECT} \
         WHERE t.center_id = $1::uuid AND t.deleted_at IS NULL \
           AND t.period_year = $2 AND t.period_month = $3 \
           AND ($4::uuid IS NULL OR t.staff_user_id = $4::uuid) \
           AND ($5::text IS NULL OR t.status = $5) \
         ORDER BY staff.full_name ASC, t.metric_code ASC \
         LIMIT $6 OFFSET $7"
    )))
    .bind(&caller.center_id)
    .bind(year)
    .bind(month)
    .bind(scoped_staff.as_deref())
    .bind(status_filter.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let targets = rows
        .iter()
        .map(target_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(targets, page_meta(page, per_page, total)))
}

/// `PUT /api/v1/staff-kpi/targets/{id}` — a KPI manager
/// updates, records the actual, or evaluates.
#[utoipa::path(
    put,
    path = "/api/v1/staff-kpi/targets/{id}",
    tag = "staff-kpi",
    description = "Update one monthly KPI target of the caller's center (phase 8, feature 55); omitted fields keep their stored value. actualValue records the scaled actual (not negative) and is required before status evaluated, which stamps evaluatedBy/evaluatedAt and answers capped achievementBp; reopening to open clears the stamp, cancelled targets take no further change except reopening to open, and an evaluated target's numbers are frozen until reopened -- violations answer 422 STAFF_KPI_TARGET_INVALID_TRANSITION. The staff member, month and metric never change; a target of another center answers 404 STAFF_KPI_TARGET_NOT_FOUND. Evaluated KPI does not feed payroll in this slice. Requires permission staff-kpi:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "KPI target id")),
    request_body = UpdateStaffKpiTargetRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated; the KPI target", body = Envelope<StaffKpiTarget>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_staff_kpi_target(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(target_id): Path<String>,
    Json(request): Json<UpdateStaffKpiTargetRequest>,
) -> Result<Json<Envelope<StaffKpiTarget>>, ApiError> {
    let caller = authorize(&state, &headers, "staff-kpi:manage", &KPI_MANAGER_ROLES).await?;
    let target_id = validate_uuid("id must be a UUID.", &target_id)?;
    let current = fetch_target(&state.pool, &caller.center_id, &target_id).await?;

    let title = match request.title {
        None => current.title.clone(),
        Some(raw) => validate_required_text("title must be 1-200 characters.", &raw, 200)?,
    };
    let unit = validate_choice(
        "unit must be one of count, percent_bp, vnd, score_x100.",
        request.unit,
        &UNITS,
        &current.unit,
    )?;
    let target_value = request.target_value.unwrap_or(current.target_value);
    if target_value <= 0 {
        return Err(ApiError::validation(
            "targetValue must be a scaled integer above zero.",
        ));
    }
    if let Some(actual) = request.actual_value {
        if actual < 0 {
            return Err(ApiError::validation("actualValue must not be negative."));
        }
    }
    let actual_value = request.actual_value.or(current.actual_value);
    let weight_bp = match request.weight_bp {
        None => current.weight_bp,
        Some(raw) => validate_weight_bp(Some(raw))?,
    };
    let status = validate_choice(
        "status must be one of open, evaluated, cancelled.",
        request.status,
        &TARGET_STATUSES,
        &current.status,
    )?;
    let note = match request.note {
        None => current.note.clone(),
        Some(raw) => validate_optional_text("note must be 1-1000 characters.", Some(raw), 1000)?,
    };

    // Lifecycle: cancelled only reopens; evaluated numbers
    // are frozen until reopened; evaluating needs an
    // actual value.
    let numbers_changed = title != current.title
        || unit != current.unit
        || target_value != current.target_value
        || actual_value != current.actual_value
        || weight_bp != current.weight_bp;
    match (current.status.as_str(), status.as_str()) {
        ("cancelled" | "evaluated", "open") | ("open", _) => {}
        ("evaluated", "evaluated") | ("cancelled", "cancelled") if !numbers_changed => {}
        _ => return Err(target_invalid_transition()),
    }
    if status == "evaluated" && actual_value.is_none() {
        return Err(target_invalid_transition());
    }

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE staff_kpi_targets \
         SET title = $3, unit = $4, target_value = $5, \
             actual_value = $6, weight_bp = $7, status = $8, \
             evaluated_by = CASE WHEN $8 = 'evaluated' \
                 THEN COALESCE(evaluated_by, $2::uuid) ELSE NULL END, \
             evaluated_at = CASE WHEN $8 = 'evaluated' \
                 THEN COALESCE(evaluated_at, now()) ELSE NULL END, \
             note = $9, updated_at = now(), updated_by = $2::uuid \
         WHERE id = $1::uuid AND center_id = $10::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&target_id)
    .bind(caller.authorized.user_id())
    .bind(&title)
    .bind(&unit)
    .bind(target_value)
    .bind(actual_value)
    .bind(weight_bp)
    .bind(&status)
    .bind(note.as_deref())
    .bind(&caller.center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "staff_kpi.target_updated",
        "staff_kpi_target",
        &target_id,
        serde_json::json!({
            "staffUserId": current.staff_user_id,
            "periodMonth": current.period_month,
            "metricCode": current.metric_code,
            "status": status,
        }),
    )
    .await?;
    tx.commit().await?;

    let target = fetch_target(&state.pool, &caller.center_id, &target_id).await?;
    Ok(Envelope::ok(target))
}

/// `GET /api/v1/staff-kpi/summary` — one row per staff
/// member for the month, from each source table.
#[utoipa::path(
    get,
    path = "/api/v1/staff-kpi/summary",
    tag = "staff-kpi",
    description = "Monthly staff attendance and KPI summary (phase 8, feature 55): periodMonth YYYY-MM defaults to the current month in Asia/Ho_Chi_Minh. Each row joins, without duplicating, office work records of the month (workDays, workedMinutes of closed records, missingCheckOutDays), teaching timesheets of non-cancelled sessions starting in the month (teachingSessions, teachingMinutes, teachingLateMinutes from teacher_attendance), live KPI targets (counts plus weightedAchievementBp over evaluated targets, each capped at 150%, null when none evaluated) and the KPI bonus of the approved/paid payroll run of the month in whole VND (0 when none; draft runs do not count). KPI managers see every staff member with activity or targets; other staff see only their own row. Requires permission staff-kpi:read (the six staff roles).",
    params(StaffKpiSummaryQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The monthly summary rows", body = Envelope<StaffKpiSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn staff_kpi_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<StaffKpiSummaryQuery>,
) -> Result<Json<Envelope<StaffKpiSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "staff-kpi:read", &STAFF_ROLES).await?;
    let (period_month, year, month, generated_at) =
        resolve_period(&state, query.period_month.as_deref()).await?;
    // Non-managers are pinned to their own row in every
    // source query below.
    let scoped_staff: Option<String> = if caller.is_kpi_manager {
        None
    } else {
        Some(caller.authorized.user_id().to_string())
    };

    let mut rows: std::collections::BTreeMap<String, StaffKpiSummaryRow> =
        std::collections::BTreeMap::new();
    let ensure_row = |rows: &mut std::collections::BTreeMap<String, StaffKpiSummaryRow>,
                      staff_user_id: String,
                      staff_name: String| {
        rows.entry(staff_user_id.clone())
            .or_insert_with(|| StaffKpiSummaryRow {
                staff_user_id,
                staff_name,
                work_days: 0,
                worked_minutes: 0,
                missing_check_out_days: 0,
                teaching_sessions: 0,
                teaching_minutes: 0,
                teaching_late_minutes: 0,
                kpi_target_count: 0,
                kpi_evaluated_count: 0,
                weighted_achievement_bp: None,
                payroll_kpi_bonus_vnd: 0,
            });
    };

    // Office attendance of the month.
    let work_rows = sqlx::query(
        "SELECT w.staff_user_id::text AS staff_user_id, \
                staff.full_name AS staff_name, \
                count(*) AS work_days, \
                COALESCE(sum(CASE WHEN w.check_out_at IS NOT NULL \
                    THEN floor(EXTRACT(EPOCH FROM \
                        (w.check_out_at - w.check_in_at)) / 60) \
                    ELSE 0 END), 0)::bigint AS worked_minutes, \
                count(*) FILTER (WHERE w.check_out_at IS NULL) \
                    AS missing_check_out_days \
         FROM staff_work_records w \
         JOIN users staff ON staff.id = w.staff_user_id \
         WHERE w.center_id = $1::uuid AND w.deleted_at IS NULL \
           AND w.work_date >= make_date($2::int, $3::int, 1) \
           AND w.work_date < make_date($2::int, $3::int, 1) + interval '1 month' \
           AND ($4::uuid IS NULL OR w.staff_user_id = $4::uuid) \
         GROUP BY w.staff_user_id, staff.full_name",
    )
    .bind(&caller.center_id)
    .bind(year)
    .bind(month)
    .bind(scoped_staff.as_deref())
    .fetch_all(&state.pool)
    .await?;
    for row in &work_rows {
        let staff_user_id: String = row.try_get("staff_user_id")?;
        ensure_row(&mut rows, staff_user_id.clone(), row.try_get("staff_name")?);
        let entry = rows.get_mut(&staff_user_id).expect("row ensured");
        entry.work_days = row.try_get("work_days")?;
        entry.worked_minutes = row.try_get("worked_minutes")?;
        entry.missing_check_out_days = row.try_get("missing_check_out_days")?;
    }

    // Teaching timesheets of sessions starting in the
    // month (month bounds in Asia/Ho_Chi_Minh, as payroll).
    let teaching_rows = sqlx::query(
        "SELECT ta.staff_user_id::text AS staff_user_id, \
                staff.full_name AS staff_name, \
                count(*) AS teaching_sessions, \
                COALESCE(sum(ta.actual_duration_minutes), 0)::bigint \
                    AS teaching_minutes, \
                COALESCE(sum(ta.late_minutes), 0)::bigint \
                    AS teaching_late_minutes \
         FROM teacher_attendance ta \
         JOIN class_sessions s ON s.id = ta.session_id \
             AND s.center_id = ta.center_id \
         JOIN users staff ON staff.id = ta.staff_user_id \
         WHERE ta.center_id = $1::uuid AND ta.deleted_at IS NULL \
           AND s.deleted_at IS NULL AND s.status <> 'cancelled' \
           AND s.starts_at >= (make_date($2::int, $3::int, 1)::timestamp \
                 AT TIME ZONE 'Asia/Ho_Chi_Minh') \
           AND s.starts_at < ((make_date($2::int, $3::int, 1) \
                 + interval '1 month')::timestamp \
                 AT TIME ZONE 'Asia/Ho_Chi_Minh') \
           AND ($4::uuid IS NULL OR ta.staff_user_id = $4::uuid) \
         GROUP BY ta.staff_user_id, staff.full_name",
    )
    .bind(&caller.center_id)
    .bind(year)
    .bind(month)
    .bind(scoped_staff.as_deref())
    .fetch_all(&state.pool)
    .await?;
    for row in &teaching_rows {
        let staff_user_id: String = row.try_get("staff_user_id")?;
        ensure_row(&mut rows, staff_user_id.clone(), row.try_get("staff_name")?);
        let entry = rows.get_mut(&staff_user_id).expect("row ensured");
        entry.teaching_sessions = row.try_get("teaching_sessions")?;
        entry.teaching_minutes = row.try_get("teaching_minutes")?;
        entry.teaching_late_minutes = row.try_get("teaching_late_minutes")?;
    }

    // KPI targets of the month; achievement is computed
    // in Rust so the cap/weight rule is unit-tested.
    let target_rows = sqlx::query(
        "SELECT t.staff_user_id::text AS staff_user_id, \
                staff.full_name AS staff_name, t.status, \
                t.target_value, t.actual_value, t.weight_bp \
         FROM staff_kpi_targets t \
         JOIN users staff ON staff.id = t.staff_user_id \
         WHERE t.center_id = $1::uuid AND t.deleted_at IS NULL \
           AND t.period_year = $2 AND t.period_month = $3 \
           AND t.status <> 'cancelled' \
           AND ($4::uuid IS NULL OR t.staff_user_id = $4::uuid)",
    )
    .bind(&caller.center_id)
    .bind(year)
    .bind(month)
    .bind(scoped_staff.as_deref())
    .fetch_all(&state.pool)
    .await?;
    let mut evaluated: std::collections::BTreeMap<String, Vec<(i64, i64, i64)>> =
        std::collections::BTreeMap::new();
    for row in &target_rows {
        let staff_user_id: String = row.try_get("staff_user_id")?;
        ensure_row(&mut rows, staff_user_id.clone(), row.try_get("staff_name")?);
        let entry = rows.get_mut(&staff_user_id).expect("row ensured");
        entry.kpi_target_count += 1;
        if row.try_get::<String, _>("status")? == "evaluated" {
            entry.kpi_evaluated_count += 1;
            if let Some(actual) = row.try_get::<Option<i64>, _>("actual_value")? {
                evaluated.entry(staff_user_id).or_default().push((
                    row.try_get("target_value")?,
                    actual,
                    i64::from(row.try_get::<i32, _>("weight_bp")?),
                ));
            }
        }
    }
    for (staff_user_id, targets) in &evaluated {
        if let Some(entry) = rows.get_mut(staff_user_id) {
            entry.weighted_achievement_bp = weighted_achievement_bp(targets);
        }
    }

    // Payroll KPI bonus of the approved/paid run only;
    // a draft is not money yet.
    let bonus_rows = sqlx::query(
        "SELECT l.staff_user_id::text AS staff_user_id, \
                staff.full_name AS staff_name, \
                COALESCE(sum(l.kpi_bonus_vnd), 0)::bigint AS bonus_vnd \
         FROM payroll_lines l \
         JOIN payroll_runs r ON r.id = l.run_id \
             AND r.center_id = l.center_id \
         JOIN users staff ON staff.id = l.staff_user_id \
         WHERE l.center_id = $1::uuid AND l.deleted_at IS NULL \
           AND r.deleted_at IS NULL \
           AND r.status IN ('approved', 'paid') \
           AND r.period_year = $2 AND r.period_month = $3 \
           AND ($4::uuid IS NULL OR l.staff_user_id = $4::uuid) \
         GROUP BY l.staff_user_id, staff.full_name",
    )
    .bind(&caller.center_id)
    .bind(year)
    .bind(month)
    .bind(scoped_staff.as_deref())
    .fetch_all(&state.pool)
    .await?;
    for row in &bonus_rows {
        let staff_user_id: String = row.try_get("staff_user_id")?;
        ensure_row(&mut rows, staff_user_id.clone(), row.try_get("staff_name")?);
        let entry = rows.get_mut(&staff_user_id).expect("row ensured");
        entry.payroll_kpi_bonus_vnd = row.try_get("bonus_vnd")?;
    }

    let mut summary_rows: Vec<StaffKpiSummaryRow> = rows.into_values().collect();
    summary_rows.sort_by(|a, b| a.staff_name.cmp(&b.staff_name));
    Ok(Envelope::ok(StaffKpiSummary {
        period_month,
        rows: summary_rows,
        generated_at,
    }))
}

// ---------------------------------------------------------------------
// Tests (pure validation and arithmetic, no database)
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn target_request() -> CreateStaffKpiTargetRequest {
        CreateStaffKpiTargetRequest {
            staff_user_id: "00000000-0000-4000-8000-000000000001".to_string(),
            period_month: "2026-12".to_string(),
            metric_code: "enrollment".to_string(),
            title: "  Ghi danh mới  ".to_string(),
            unit: None,
            target_value: 20,
            weight_bp: None,
            note: None,
        }
    }

    #[test]
    fn target_validation_defaults_and_trims() {
        let validated = validate_target(target_request()).expect("valid target");
        assert_eq!(validated.title, "Ghi danh mới");
        assert_eq!(validated.unit, "count");
        assert_eq!(validated.weight_bp, 10_000);
        assert_eq!((validated.year, validated.month), (2026, 12));
    }

    #[test]
    fn target_validation_rejects_bad_metric_value_and_weight() {
        let mut bad_metric = target_request();
        bad_metric.metric_code = "salary".to_string();
        assert!(validate_target(bad_metric).is_err());

        let mut bad_value = target_request();
        bad_value.target_value = 0;
        assert!(validate_target(bad_value).is_err());

        let mut bad_weight = target_request();
        bad_weight.weight_bp = Some(10_001);
        assert!(validate_target(bad_weight).is_err());

        let mut bad_month = target_request();
        bad_month.period_month = "2026-13".to_string();
        assert!(validate_target(bad_month).is_err());
    }

    #[test]
    fn work_record_validation_requires_reason_and_order() {
        let valid = CreateStaffWorkRecordRequest {
            staff_user_id: "00000000-0000-4000-8000-000000000001".to_string(),
            work_date: "2026-12-19".to_string(),
            check_in_at: "2026-12-19T08:00:00+07:00".to_string(),
            check_out_at: Some("2026-12-19T17:30:00+07:00".to_string()),
            note: "Quên chấm công".to_string(),
        };
        assert!(validate_work_record(valid).is_ok());

        let inverted = CreateStaffWorkRecordRequest {
            staff_user_id: "00000000-0000-4000-8000-000000000001".to_string(),
            work_date: "2026-12-19".to_string(),
            check_in_at: "2026-12-19T17:30:00+07:00".to_string(),
            check_out_at: Some("2026-12-19T08:00:00+07:00".to_string()),
            note: "Quên chấm công".to_string(),
        };
        assert!(validate_work_record(inverted).is_err());

        let no_reason = CreateStaffWorkRecordRequest {
            staff_user_id: "00000000-0000-4000-8000-000000000001".to_string(),
            work_date: "2026-02-30".to_string(),
            check_in_at: "2026-12-19T08:00:00+07:00".to_string(),
            check_out_at: None,
            note: "  ".to_string(),
        };
        assert!(validate_work_record(no_reason).is_err());
    }

    #[test]
    fn weighted_achievement_caps_and_weights() {
        // 100% at weight 6000 and a capped 150% (actual
        // 300 of 100) at weight 4000: (10000*6 + 15000*4)
        // / 10 = 12000.
        assert_eq!(
            weighted_achievement_bp(&[(20, 20, 6000), (100, 300, 4000)]),
            Some(12_000)
        );
        // Half of one target.
        assert_eq!(weighted_achievement_bp(&[(20, 10, 10_000)]), Some(5_000));
        // Nothing evaluated yet.
        assert_eq!(weighted_achievement_bp(&[]), None);
    }

    #[test]
    fn worked_minutes_floors_and_stays_open() {
        assert_eq!(worked_minutes(0, Some(3600 + 59)), Some(60));
        assert_eq!(worked_minutes(3600, Some(3600)), Some(0));
        assert_eq!(worked_minutes(0, None), None);
    }

    #[test]
    fn period_and_date_validation_are_strict() {
        assert!(validate_period_month("2026-12").is_ok());
        assert!(validate_period_month("2026-1").is_err());
        assert!(validate_work_date("2024-02-29").is_ok());
        assert!(validate_work_date("2026-02-29").is_err());
        assert!(validate_timestamp("x", "2026-12-19T08:00Z").is_ok());
        assert!(validate_timestamp("x", "2026-12-19 08:00").is_err());
    }
}
