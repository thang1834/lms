//! HTTP handlers for student attendance, session feedback and
//! teacher/TA timesheet check-in (phase 3, issue #7).
//!
//! Tenant isolation mirrors scheduling: the caller's `center_id`
//! scopes every read and write, another center's session (or a
//! soft-deleted one, or one outside the caller's assignment /
//! enrollment scope) answers the same `SESSION_NOT_FOUND` as a
//! missing record, and platform-level accounts are refused. RBAC
//! matrix section 3.5: `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR` read and mark the whole center,
//! `TEACHER`/`TA` only sessions of classes they teach or assist
//! (TA marking for the assigned class is settled in ADR-0011);
//! `PARENT` reads only actively linked children (CHILD scope) and
//! never the whole session sheet, which stays staff-only.
//!
//! Teacher/TA check-in and check-out (same issue, staff side) keep
//! one live `teacher_attendance` row per (session, staff member):
//! the assigned teacher/assistant checks themselves in and out, a
//! `CLASS_COORDINATOR` may record on their behalf with a mandatory
//! reason, the server derives on-time/late (check-in after the
//! scheduled start is late, `lateMinutes` counted from that start)
//! and the actual taught minutes at check-out. A second check-in,
//! a check-out without check-in and a second check-out are explicit
//! 409 conflicts, never silent idempotent success. The automatic
//! late alert after 10 minutes and payroll are later slices; this
//! slice only records and reports the timesheet.
//!
//! Student QR self check-in (same issue) is the anti-proxy path:
//! the assigned teacher/TA or a `CLASS_COORDINATOR` opens a code
//! for one session, the plain token is shown exactly once (as a QR
//! code or a code to type) and only its peppered hash is stored.
//! A code lives five minutes and opening a new one revokes the
//! previous live code of the session, so a photographed or
//! forwarded code stops working quickly. The student checks in
//! signed in as themselves, must be actively enrolled in the
//! session's class, and the server derives `present`/`late` from
//! the scheduled start exactly like teacher check-in (at or before
//! the start is present, afterwards late). A QR check-in never
//! overwrites an existing attendance row: a second scan and a
//! staff-recorded absent/excused both answer
//! `ATTENDANCE_ALREADY_RECORDED`, and staff correction through the
//! sheet stays the only way to change the record. Wrong, expired
//! and rotated codes answer distinct errors so the student knows
//! whether to retype the code or ask for a fresh one; the plain
//! token is never logged or audited.
//!
//! Parent child attendance and the absence/late alert list are
//! computed on read from the same attendance rows: a parent sees
//! only students with an active `parent_student_links` row in
//! their center (an unlinked, cross-center or missing student
//! answers `STUDENT_NOT_FOUND`), center managers see alerts for
//! the whole center and TEACHER/TA only for assigned classes.
//! Excused absence is history, not an alert. There is no stored
//! alert state and nothing is sent by email or Zalo yet, because
//! no notification channel exists; the in-app list is the alert
//! surface until one does.
//!
//! Marking is one bulk upsert for the whole sheet: every entry must
//! name a student actively enrolled in the session's class (or one
//! who already has an attendance row for the session, so history of
//! a since-withdrawn student stays correctable), a cancelled
//! session refuses marking, and the batch is all-or-nothing inside
//! one transaction serialized per session. Feedback is one rating
//! (1-5) plus an optional comment per student per session they
//! attended; staff reads are anonymized (aggregate + comments
//! without student identity), a student only ever sees their own.

use std::collections::HashSet;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::auth::token;
use crate::modules::notifications::triggers;

const ATTENDANCE_STATUSES: [&str; 4] = ["present", "absent", "excused", "late"];
/// Roles that read/mark attendance for the whole center. TEACHER
/// and TA are narrowed to assigned sessions by the scope check.
const ATTENDANCE_MANAGER_ROLES: [&str; 3] =
    ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
const ATTENDANCE_STAFF_ROLES: [&str; 2] = ["TEACHER", "TA"];
/// One bulk marking covers a full class sheet (capacity cap is 500).
const MAX_ATTENDANCE_ENTRIES: usize = 500;
const MAX_NOTE_CHARS: usize = 500;
/// QR check-in code lifetime: long enough for a class to scan,
/// short enough that a forwarded screenshot is useless. Opening a
/// new code revokes the previous one immediately (rotation).
const QR_CODE_TTL_SECONDS: i64 = 300;
/// Purpose label binding the stored hash to this flow, so a code
/// from another one-time-code flow can never be replayed here.
const QR_CODE_HASH_PURPOSE: &str = "attendance-qr-checkin";
const MAX_COMMENT_CHARS: usize = 1000;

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

/// One student row of a session attendance sheet. `status` is null
/// until the student is marked; a withdrawn student who already has
/// a row stays listed so the record remains correctable.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AttendanceEntry {
    pub student_user_id: String,
    pub student_name: String,
    pub student_email: String,
    /// `active`, `completed` or `withdrawn` enrollment state.
    pub enrollment_status: String,
    /// `present`, `absent`, `excused` or `late`; null when unmarked.
    pub status: Option<String>,
    /// `staff` (marked on the sheet) or `qr` (student self
    /// check-in); null when unmarked.
    pub checkin_source: Option<String>,
    pub teacher_note: Option<String>,
    pub coordinator_note: Option<String>,
    pub marked_by_name: Option<String>,
    pub marked_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Serialize, ToSchema, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct AttendanceSummary {
    pub total_students: i64,
    pub present: i64,
    pub absent: i64,
    pub excused: i64,
    pub late: i64,
    pub unmarked: i64,
}

/// The full attendance sheet of one session: every actively
/// enrolled student (plus withdrawn students who already have a
/// row), unpaginated because the sheet is the marking unit and a
/// class holds at most 500 seats.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionAttendance {
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub starts_at: String,
    pub ends_at: String,
    /// `scheduled`, `completed` or `cancelled`.
    pub session_status: String,
    pub topic: Option<String>,
    pub summary: AttendanceSummary,
    pub entries: Vec<AttendanceEntry>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarkAttendanceEntry {
    pub student_user_id: String,
    /// `present`, `absent`, `excused` or `late`.
    pub status: String,
    /// Omit to keep the stored note; explicit `null` or empty clears it.
    #[serde(default, deserialize_with = "double_option")]
    pub teacher_note: Option<Option<String>>,
    /// Omit to keep the stored note; explicit `null` or empty clears it.
    #[serde(default, deserialize_with = "double_option")]
    pub coordinator_note: Option<Option<String>>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarkAttendanceRequest {
    /// 1-500 entries, one per student, applied all-or-nothing.
    pub entries: Vec<MarkAttendanceEntry>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionFeedbackRequest {
    /// Star rating, 1-5.
    pub rating: i32,
    /// Optional comment, at most 1000 characters.
    pub comment: Option<String>,
}

/// The caller's own feedback for a session.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionFeedback {
    pub id: String,
    pub rating: i32,
    pub comment: Option<String>,
    pub created_at: String,
}

/// One anonymized feedback comment for staff reads: rating and text
/// only, never the student identity (RBAC matrix 3.5).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackComment {
    pub rating: i32,
    pub comment: Option<String>,
    pub created_at: String,
}

/// Feedback view of one session. Staff receive the aggregate and
/// anonymized comments (`myFeedback` null); a student receives only
/// their own feedback and attendance status (aggregate null,
/// comments empty).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionFeedbackSummary {
    pub session_id: String,
    pub feedback_count: Option<i64>,
    pub average_rating: Option<f64>,
    pub my_feedback: Option<SessionFeedback>,
    pub my_attendance_status: Option<String>,
    pub comments: Vec<FeedbackComment>,
}

/// Check-in / check-out request for one teaching session. Without
/// `staffUserId` (or with the caller's own id) the caller checks
/// themselves in or out and must be the session's teacher or
/// assistant; a `CLASS_COORDINATOR` naming another staff member
/// records on their behalf and must give the reason in `note`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeacherCheckinRequest {
    pub session_id: String,
    /// Staff member being recorded; omit for the caller themselves.
    pub staff_user_id: Option<String>,
    /// Optional note; mandatory reason when recording on behalf.
    pub note: Option<String>,
}

/// One teacher/TA timesheet row. On the session sheet an expected
/// staff member who has not checked in yet appears with `id`,
/// `status` and the time fields null, so managers see who is
/// missing instead of only who arrived.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TeacherTimesheetEntry {
    pub id: Option<String>,
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub starts_at: String,
    pub ends_at: String,
    /// `scheduled`, `completed` or `cancelled`.
    pub session_status: String,
    pub topic: Option<String>,
    pub staff_user_id: String,
    pub staff_name: String,
    pub staff_email: String,
    /// `teacher` or `assistant` for this session.
    pub staff_role: String,
    /// `on_time` or `late`, derived by the server at check-in;
    /// null before check-in.
    pub status: Option<String>,
    pub check_in_at: Option<String>,
    pub check_out_at: Option<String>,
    /// Minutes after the scheduled start, 0 when on time.
    pub late_minutes: Option<i64>,
    /// Actual taught minutes between check-in and check-out.
    pub actual_duration_minutes: Option<i64>,
    pub note: Option<String>,
    pub check_out_note: Option<String>,
    /// Who recorded the check-in (the staff member, or the
    /// coordinator recording on their behalf).
    pub recorded_by_name: Option<String>,
    pub check_out_recorded_by_name: Option<String>,
}

/// The timesheet of one session: the expected teacher/assistant
/// (checked in or not) plus anyone else with a recorded row.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionTimesheet {
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub starts_at: String,
    pub ends_at: String,
    /// `scheduled`, `completed` or `cancelled`.
    pub session_status: String,
    pub topic: Option<String>,
    pub entries: Vec<TeacherTimesheetEntry>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListMyTimesheetQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// A freshly opened QR check-in code for one session. `token` is
/// the plain code, returned exactly once for display as a QR code
/// (or a code students type); only its hash is stored, so it can
/// never be shown again. Opening a new code revokes this one.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AttendanceQrCode {
    pub session_id: String,
    pub class_id: String,
    pub token: String,
    pub expires_at: String,
    /// Code lifetime in seconds from creation (300).
    pub expires_in_seconds: i64,
}

/// Student QR self check-in request: the plain code from the QR
/// scan or typed by hand. The student is the caller; there is no
/// student id field, so checking in for a classmate is impossible
/// by construction.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct QrCheckinRequest {
    pub token: String,
}

/// The recorded QR self check-in. `status` is derived by the
/// server: `present` at or before the scheduled start, `late`
/// afterwards with `lateMinutes` counted from that start, the
/// same rule as teacher check-in.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct QrCheckinResult {
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub starts_at: String,
    pub ends_at: String,
    /// `present` or `late`.
    pub status: String,
    pub checked_in_at: String,
    /// Minutes after the scheduled start, 0 when present on time.
    pub late_minutes: i64,
}

/// Attendance counts of one student over every marked, non-cancelled
/// session. `alertCount` is the computed absent + late subset; it is
/// derived on read, never stored, so correcting a record corrects
/// the alert list with it.
#[derive(Serialize, ToSchema, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct StudentAttendanceSummary {
    pub total_marked: i64,
    pub present: i64,
    pub absent: i64,
    pub excused: i64,
    pub late: i64,
    pub alert_count: i64,
}

/// One student linked to the calling parent account, with the
/// child's attendance summary. Only active `parent_student_links`
/// rows of the caller's own center are listed; the link row is the
/// authorization record (CHILD scope, RBAC matrix 3.5).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct LinkedChild {
    pub student_user_id: String,
    pub student_name: String,
    pub student_email: String,
    /// `father`, `mother`, `guardian` or `other`.
    pub relationship: String,
    pub summary: StudentAttendanceSummary,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListMyChildrenQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// One marked attendance row of a linked child. The internal
/// coordinator care note is deliberately not exposed to parents;
/// the teacher note is the shared one.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ChildAttendanceEntry {
    pub id: String,
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub starts_at: String,
    pub ends_at: String,
    /// `scheduled` or `completed`; cancelled sessions are excluded.
    pub session_status: String,
    pub topic: Option<String>,
    /// `present`, `absent`, `excused` or `late`.
    pub status: String,
    /// `staff` or `qr`.
    pub checkin_source: Option<String>,
    pub teacher_note: Option<String>,
    pub marked_at: String,
    pub updated_at: String,
}

/// Attendance history of one linked child: identity, the unfiltered
/// summary and one page of marked rows, newest session first.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ChildAttendance {
    pub student_user_id: String,
    pub student_name: String,
    pub student_email: String,
    pub relationship: String,
    pub summary: StudentAttendanceSummary,
    pub entries: Vec<ChildAttendanceEntry>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ChildAttendanceQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional `present`, `absent`, `excused` or `late` filter.
    pub status: Option<String>,
}

/// One computed absence/late alert: a marked `absent` or `late`
/// row of a non-cancelled session, newest first. Alerts are
/// derived on read from `student_attendance`; there is no stored
/// alert state and no acknowledgement yet, and nothing is sent by
/// email or Zalo until a notification channel exists.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AttendanceAlert {
    /// Id of the underlying attendance record.
    pub id: String,
    /// `absent` or `late`.
    pub kind: String,
    pub student_user_id: String,
    pub student_name: String,
    pub student_email: String,
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub starts_at: String,
    pub ends_at: String,
    pub topic: Option<String>,
    pub teacher_note: Option<String>,
    pub marked_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListAttendanceAlertsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional `absent` or `late` filter.
    pub status: Option<String>,
    /// Optional student filter; a student outside the caller's
    /// scope simply yields an empty page, revealing nothing.
    pub student_user_id: Option<String>,
}

// ---------------------------------------------------------------------
// Pure validation and scope decisions
// ---------------------------------------------------------------------

/// How far a staff caller reaches: the whole center, or only
/// sessions of classes they teach or assist.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StaffScope {
    Center,
    Assigned,
}

fn staff_scope(roles: &[String]) -> Option<StaffScope> {
    if roles
        .iter()
        .any(|role| ATTENDANCE_MANAGER_ROLES.contains(&role.as_str()))
    {
        Some(StaffScope::Center)
    } else if roles
        .iter()
        .any(|role| ATTENDANCE_STAFF_ROLES.contains(&role.as_str()))
    {
        Some(StaffScope::Assigned)
    } else {
        None
    }
}

/// How far an attendance-alert caller reaches: center managers see
/// the whole center, TEACHER/TA only sessions of classes they teach
/// or assist, and a PARENT only their linked children. Staff scope
/// wins when one account holds both a staff and a parent role, the
/// same precedence as `staff_scope`. Anyone else (for example a
/// custom role granted `attendance:read` without a matrix role)
/// reaches nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AlertScope {
    Center,
    Assigned,
    Children,
}

fn alert_scope(roles: &[String]) -> Option<AlertScope> {
    match staff_scope(roles) {
        Some(StaffScope::Center) => Some(AlertScope::Center),
        Some(StaffScope::Assigned) => Some(AlertScope::Assigned),
        None if roles.iter().any(|role| role == "PARENT") => Some(AlertScope::Children),
        None => None,
    }
}

/// Whether the caller may use the linked-child endpoints at all.
/// The link row alone is not enough: the account must still hold
/// the PARENT role, so revoking the role revokes child access even
/// while a historical link row remains.
fn is_parent(roles: &[String]) -> bool {
    roles.iter().any(|role| role == "PARENT")
}

/// The alert kind of one attendance status, if it alerts at all.
/// Excused absence is recorded history, not an alert: the center
/// already knows about it.
fn alert_kind(status: &str) -> Option<&'static str> {
    match status {
        "absent" => Some("absent"),
        "late" => Some("late"),
        _ => None,
    }
}

/// Validates the optional alert status filter. Only `absent` and
/// `late` can alert, so any other value is a plain validation
/// error instead of a silently empty page.
fn validate_alert_status_filter(raw: Option<&str>) -> Result<Option<&'static str>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) => alert_kind(value.trim().to_lowercase().as_str())
            .map(Some)
            .ok_or_else(|| ApiError::validation("status must be absent or late.")),
    }
}

/// Validates the optional child-history status filter against the
/// attendance status allowlist.
fn validate_attendance_status_filter(raw: Option<&str>) -> Result<Option<&'static str>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) => {
            let value = value.trim().to_lowercase();
            ATTENDANCE_STATUSES
                .iter()
                .find(|status| **status == value)
                .copied()
                .map(Some)
                .ok_or_else(|| {
                    ApiError::validation("status must be present, absent, excused or late.")
                })
        }
    }
}

/// Whether the session has started yet, as a two-variant enum
/// instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SessionTiming {
    NotStarted,
    Started,
}

/// One validated bulk-marking entry, notes already normalized.
#[expect(
    clippy::option_option,
    reason = "tri-state note field: keep vs clear vs set"
)]
struct ValidatedEntry {
    student_id: String,
    status: String,
    /// Outer None keeps the stored note; Some(None) clears it.
    teacher_note: Option<Option<String>>,
    coordinator_note: Option<Option<String>>,
}

#[expect(
    clippy::option_option,
    reason = "tri-state note field: keep vs clear vs set"
)]
fn validate_note(
    raw: Option<Option<String>>,
    field: &'static str,
) -> Result<Option<Option<String>>, ApiError> {
    match raw {
        None => Ok(None),
        Some(None) => Ok(Some(None)),
        Some(Some(value)) => {
            let value = value.trim();
            if value.is_empty() {
                return Ok(Some(None));
            }
            if value.chars().count() > MAX_NOTE_CHARS || value.chars().any(char::is_control) {
                return Err(ApiError::validation(field));
            }
            Ok(Some(Some(value.to_string())))
        }
    }
}

/// Validates a bulk marking batch before any database work: batch
/// size, student id shape, status allowlist, note limits and no
/// student twice in one batch.
fn validate_mark_entries(
    entries: Vec<MarkAttendanceEntry>,
) -> Result<Vec<ValidatedEntry>, ApiError> {
    if entries.is_empty() || entries.len() > MAX_ATTENDANCE_ENTRIES {
        return Err(ApiError::validation(
            "entries must contain between 1 and 500 students.",
        ));
    }
    // Capacity is clamped to the validated batch cap so the
    // allocation size never depends on unbounded client input.
    let mut seen = HashSet::with_capacity(entries.len().min(MAX_ATTENDANCE_ENTRIES));
    let mut validated = Vec::with_capacity(entries.len().min(MAX_ATTENDANCE_ENTRIES));
    for entry in entries {
        let student_id = entry.student_user_id.trim().to_string();
        if uuid::Uuid::parse_str(&student_id).is_err() {
            return Err(ApiError::validation(
                "studentUserId must be a student account id.",
            ));
        }
        if !seen.insert(student_id.clone()) {
            return Err(ApiError::validation("entries must not repeat a student."));
        }
        let status = entry.status.trim().to_lowercase();
        if !ATTENDANCE_STATUSES.contains(&status.as_str()) {
            return Err(ApiError::validation(
                "status must be present, absent, excused or late.",
            ));
        }
        validated.push(ValidatedEntry {
            student_id,
            status,
            teacher_note: validate_note(
                entry.teacher_note,
                "teacherNote must be at most 500 characters.",
            )?,
            coordinator_note: validate_note(
                entry.coordinator_note,
                "coordinatorNote must be at most 500 characters.",
            )?,
        });
    }
    Ok(validated)
}

fn validate_feedback(
    rating: i32,
    comment: Option<String>,
) -> Result<(i32, Option<String>), ApiError> {
    if !(1..=5).contains(&rating) {
        return Err(ApiError::validation("rating must be between 1 and 5."));
    }
    let comment = match comment {
        None => None,
        Some(value) => {
            let value = value.trim();
            if value.is_empty() {
                None
            } else if value.chars().count() > MAX_COMMENT_CHARS
                || value.chars().any(char::is_control)
            {
                return Err(ApiError::validation(
                    "comment must be at most 1000 characters.",
                ));
            } else {
                Some(value.to_string())
            }
        }
    };
    Ok((rating, comment))
}

/// Pure feedback gate: a cancelled session takes no feedback, a
/// session that has not started cannot be rated yet, and a student
/// marked absent/excused did not attend. An unmarked student may
/// still rate (the teacher may not have marked the sheet yet).
fn feedback_gate(
    session_status: &str,
    timing: SessionTiming,
    attendance_status: Option<&str>,
) -> Result<(), ApiError> {
    if session_status == "cancelled" {
        return Err(session_cancelled());
    }
    if timing == SessionTiming::NotStarted {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "SESSION_NOT_STARTED",
            "Session has not started yet.",
        ));
    }
    if matches!(attendance_status, Some("absent" | "excused")) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "FEEDBACK_NOT_ATTENDED",
            "Only students who attended the session can rate it.",
        ));
    }
    Ok(())
}

/// On-time/late assessment at check-in: checking in at or before
/// the scheduled start is on time; afterwards the shift is late
/// and `lateMinutes` counts whole minutes from the scheduled start,
/// rounded up so a late check-in never reports zero late minutes.
/// The automatic alert threshold (10 minutes, later phase) does not
/// change this record: any check-in after the start is late.
fn checkin_assessment(seconds_after_start: i64) -> (&'static str, i64) {
    if seconds_after_start <= 0 {
        ("on_time", 0)
    } else {
        ("late", (seconds_after_start + 59) / 60)
    }
}

/// Actual taught minutes between check-in and check-out, whole
/// minutes; a check-out in the same minute reports zero.
fn actual_duration_minutes(seconds_between: i64) -> i64 {
    (seconds_between / 60).max(0)
}

/// Who may open a QR code for a session: a `CLASS_COORDINATOR`
/// for any session of the center, `TEACHER`/`TA` only for a
/// session they teach or assist. Anyone else (including a manager
/// role without the QR permission) sees the same not-found as a
/// missing session.
/// Whether the caller is assigned to the session, as a two-variant
/// enum instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallerAssignment {
    Assigned,
    NotAssigned,
}

fn qr_create_scope(roles: &[String], assignment: CallerAssignment) -> Result<(), ApiError> {
    if roles.iter().any(|role| role == "CLASS_COORDINATOR") {
        return Ok(());
    }
    if assignment == CallerAssignment::Assigned
        && roles
            .iter()
            .any(|role| ATTENDANCE_STAFF_ROLES.contains(&role.as_str()))
    {
        return Ok(());
    }
    Err(session_not_found())
}

/// Normalizes a presented QR token. Anything that cannot be a
/// code this server issued (empty, overlong, control characters)
/// answers the same invalid-code error as a wrong code, so the
/// response never reveals the expected shape.
fn validate_qr_token(raw: &str) -> Result<String, ApiError> {
    let token = raw.trim();
    if token.is_empty() || token.len() > 128 || token.chars().any(char::is_control) {
        return Err(qr_code_invalid());
    }
    Ok(token.to_string())
}

/// State of a presented QR code. Revoked (rotated away) is
/// reported before expired: both mean "ask for a fresh code", but
/// a rotated code tells the student the teacher already opened a
/// new one. A code is live strictly before its expiry instant.
/// Whether a newer code replaced this one, as a two-variant enum
/// instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum QrCodeRotation {
    Current,
    RotatedAway,
}

fn qr_code_gate(rotation: QrCodeRotation, seconds_until_expiry: i64) -> Result<(), ApiError> {
    if rotation == QrCodeRotation::RotatedAway {
        return Err(ApiError::new(
            StatusCode::GONE,
            "ATTENDANCE_QR_REVOKED",
            "This attendance code was replaced by a new one.",
        ));
    }
    if seconds_until_expiry <= 0 {
        return Err(ApiError::new(
            StatusCode::GONE,
            "ATTENDANCE_QR_EXPIRED",
            "This attendance code has expired.",
        ));
    }
    Ok(())
}

/// Present/late assessment at QR check-in, the student wording of
/// the teacher rule: at or before the scheduled start is
/// `present`, afterwards `late` with whole minutes from the
/// start, rounded up so late never reports zero minutes.
fn qr_attendance_status(seconds_after_start: i64) -> (&'static str, i64) {
    let (status, late_minutes) = checkin_assessment(seconds_after_start);
    if status == "late" {
        ("late", late_minutes)
    } else {
        ("present", 0)
    }
}

/// Pure QR check-in gate once the code itself is live: a cancelled
/// session records nothing, and an existing attendance row (a
/// second scan, or staff-recorded absent/excused/present) is never
/// overwritten by self check-in. Staff correction through the
/// sheet is the only way to change that record.
fn qr_checkin_gate(session_status: &str, existing_status: Option<&str>) -> Result<(), ApiError> {
    if session_status == "cancelled" {
        return Err(session_cancelled());
    }
    if existing_status.is_some() {
        return Err(attendance_already_recorded());
    }
    Ok(())
}

fn qr_code_invalid() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "ATTENDANCE_QR_INVALID",
        "This attendance code is not valid.",
    )
}

fn attendance_already_recorded() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "ATTENDANCE_ALREADY_RECORDED",
        "Attendance for this session has already been recorded.",
    )
}

/// Which half of the shift a timesheet write records.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TimesheetAction {
    CheckIn,
    CheckOut,
}

/// State of the existing live row for one (session, staff member).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TimesheetState {
    NotCheckedIn,
    CheckedIn,
    CheckedOut,
}

/// Pure timesheet gate: a cancelled session records nothing, a
/// second check-in and a second check-out are conflicts, and a
/// check-out without check-in cannot invent a shift. None of these
/// is idempotent success, so a double tap surfaces instead of
/// silently rewriting the recorded time.
fn timesheet_gate(
    action: TimesheetAction,
    session_status: &str,
    state: TimesheetState,
) -> Result<(), ApiError> {
    if session_status == "cancelled" {
        return Err(session_cancelled());
    }
    match (action, state) {
        (TimesheetAction::CheckIn, TimesheetState::NotCheckedIn)
        | (TimesheetAction::CheckOut, TimesheetState::CheckedIn) => Ok(()),
        (TimesheetAction::CheckIn, _) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_ALREADY_CHECKED_IN",
            "Teacher has already checked in for this session.",
        )),
        (TimesheetAction::CheckOut, TimesheetState::NotCheckedIn) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_NOT_CHECKED_IN",
            "Teacher has not checked in for this session.",
        )),
        (TimesheetAction::CheckOut, TimesheetState::CheckedOut) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_ALREADY_CHECKED_OUT",
            "Teacher has already checked out of this session.",
        )),
    }
}

/// One validated check-in/check-out request, note normalized.
#[derive(Debug)]
struct ValidatedCheckin {
    session_id: String,
    staff_user_id: Option<String>,
    note: Option<String>,
}

fn validate_checkin_request(request: TeacherCheckinRequest) -> Result<ValidatedCheckin, ApiError> {
    let session_id = request.session_id.trim().to_string();
    if uuid::Uuid::parse_str(&session_id).is_err() {
        return Err(session_not_found());
    }
    let staff_user_id = match request.staff_user_id {
        None => None,
        Some(value) => {
            let value = value.trim().to_string();
            if uuid::Uuid::parse_str(&value).is_err() {
                return Err(ApiError::validation(
                    "staffUserId must be a staff account id.",
                ));
            }
            Some(value)
        }
    };
    let note = match request.note {
        None => None,
        Some(value) => {
            let value = value.trim();
            if value.is_empty() {
                None
            } else if value.chars().count() > MAX_NOTE_CHARS || value.chars().any(char::is_control)
            {
                return Err(ApiError::validation("note must be at most 500 characters."));
            } else {
                Some(value.to_string())
            }
        }
    };
    Ok(ValidatedCheckin {
        session_id,
        staff_user_id,
        note,
    })
}

/// Resolves who the shift belongs to. Recording for somebody else
/// is a coordinator-only correction and needs the reason in `note`
/// (RBAC matrix 3.5); a teacher/TA naming a colleague is refused
/// instead of silently recording their own shift.
fn resolve_timesheet_target(
    caller_user_id: &str,
    caller_roles: &[String],
    request: &ValidatedCheckin,
) -> Result<String, ApiError> {
    let target = request
        .staff_user_id
        .clone()
        .unwrap_or_else(|| caller_user_id.to_string());
    if target == caller_user_id {
        return Ok(target);
    }
    if !caller_roles.iter().any(|role| role == "CLASS_COORDINATOR") {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "PERMISSION_DENIED",
            "You do not have permission to perform this action.",
        ));
    }
    if request.note.is_none() {
        return Err(ApiError::validation(
            "note must give the reason when recording on behalf of another staff member.",
        ));
    }
    Ok(target)
}

fn summarize(entries: &[AttendanceEntry]) -> AttendanceSummary {
    let mut summary = AttendanceSummary {
        total_students: i64::try_from(entries.len()).unwrap_or(i64::MAX),
        ..AttendanceSummary::default()
    };
    for entry in entries {
        match entry.status.as_deref() {
            // A made-up absence counts as present in summaries;
            // the entry status itself still reads made_up.
            Some("present" | "made_up") => summary.present += 1,
            Some("absent") => summary.absent += 1,
            Some("excused") => summary.excused += 1,
            Some("late") => summary.late += 1,
            _ => summary.unmarked += 1,
        }
    }
    summary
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

fn session_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SESSION_NOT_FOUND",
        "Class session was not found.",
    )
}

fn session_cancelled() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "SESSION_CANCELLED",
        "Class session was cancelled.",
    )
}

async fn caller_roles(state: &AppState, caller: &Authorized) -> Result<Vec<String>, ApiError> {
    let roles = sqlx::query_scalar::<_, String>(
        "SELECT r.code FROM user_roles ur \
         JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1::uuid",
    )
    .bind(caller.user_id())
    .fetch_all(&state.pool)
    .await?;
    Ok(roles)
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

/// One live session of the center plus the caller's relation to it
/// (assigned staff, actively enrolled student, already started).
struct SessionScope {
    session_id: String,
    class_id: String,
    class_code: String,
    class_name: String,
    starts_at: String,
    ends_at: String,
    status: String,
    topic: Option<String>,
    timing: SessionTiming,
    caller_assigned: bool,
    caller_enrolled: bool,
    /// Session-level assignment; falls back to the class assignment
    /// for the effective teacher/assistant of the session.
    teacher_id: Option<String>,
    assistant_id: Option<String>,
    class_teacher_id: Option<String>,
    class_assistant_id: Option<String>,
}

impl SessionScope {
    /// The teacher/assistant role of one user for this session, if
    /// they are assigned directly or through the class. Teacher
    /// wins when one account holds both assignments.
    fn staff_role_for(&self, user_id: &str) -> Option<&'static str> {
        if self.teacher_id.as_deref() == Some(user_id)
            || self.class_teacher_id.as_deref() == Some(user_id)
        {
            Some("teacher")
        } else if self.assistant_id.as_deref() == Some(user_id)
            || self.class_assistant_id.as_deref() == Some(user_id)
        {
            Some("assistant")
        } else {
            None
        }
    }

    /// Expected staff of the session: the effective teacher and
    /// assistant (session assignment, else class assignment),
    /// deduplicated when one account holds both.
    fn expected_staff(&self) -> Vec<(String, &'static str)> {
        let mut expected = Vec::new();
        if let Some(teacher) = self
            .teacher_id
            .clone()
            .or_else(|| self.class_teacher_id.clone())
        {
            expected.push((teacher, "teacher"));
        }
        if let Some(assistant) = self
            .assistant_id
            .clone()
            .or_else(|| self.class_assistant_id.clone())
        {
            if !expected.iter().any(|(id, _)| *id == assistant) {
                expected.push((assistant, "assistant"));
            }
        }
        expected
    }
}

async fn load_session_scope(
    pool: &sqlx::PgPool,
    center_id: &str,
    session_id: &str,
    caller_user_id: &str,
) -> Result<SessionScope, ApiError> {
    if uuid::Uuid::parse_str(session_id).is_err() {
        return Err(session_not_found());
    }
    let row = sqlx::query(
        "SELECT s.id::text AS session_id, s.class_id::text AS class_id, \
             c.code AS class_code, c.name AS class_name, \
             s.starts_at::text AS starts_at, s.ends_at::text AS ends_at, \
             s.status, s.topic, (s.starts_at <= now()) AS started, \
             s.teacher_id::text AS teacher_id, \
             s.assistant_id::text AS assistant_id, \
             c.teacher_id::text AS class_teacher_id, \
             c.assistant_id::text AS class_assistant_id, \
             COALESCE(s.teacher_id = $3::uuid \
                 OR s.assistant_id = $3::uuid \
                 OR c.teacher_id = $3::uuid \
                 OR c.assistant_id = $3::uuid, false) AS caller_assigned, \
             EXISTS( \
                 SELECT 1 FROM enrollments e \
                 WHERE e.class_id = s.class_id \
                   AND e.student_id = $3::uuid \
                   AND e.status = 'active' AND e.deleted_at IS NULL) \
                 AS caller_enrolled \
         FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL AND c.deleted_at IS NULL",
    )
    .bind(session_id)
    .bind(center_id)
    .bind(caller_user_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(session_not_found());
    };
    Ok(SessionScope {
        session_id: row.try_get("session_id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        starts_at: row.try_get("starts_at")?,
        ends_at: row.try_get("ends_at")?,
        status: row.try_get("status")?,
        topic: row.try_get("topic")?,
        timing: if row.try_get::<bool, _>("started")? {
            SessionTiming::Started
        } else {
            SessionTiming::NotStarted
        },
        caller_assigned: row.try_get("caller_assigned")?,
        caller_enrolled: row.try_get("caller_enrolled")?,
        teacher_id: row.try_get("teacher_id")?,
        assistant_id: row.try_get("assistant_id")?,
        class_teacher_id: row.try_get("class_teacher_id")?,
        class_assistant_id: row.try_get("class_assistant_id")?,
    })
}

/// Staff gate shared by attendance read/mark and feedback read: a
/// center manager reaches every session, TEACHER/TA only assigned
/// ones; anything else answers `SESSION_NOT_FOUND` so probing ids
/// reveals nothing.
fn require_staff_scope(scope: Option<StaffScope>, session: &SessionScope) -> Result<(), ApiError> {
    match scope {
        Some(StaffScope::Center) => Ok(()),
        Some(StaffScope::Assigned) if session.caller_assigned => Ok(()),
        _ => Err(session_not_found()),
    }
}

async fn load_attendance_sheet(
    pool: &sqlx::PgPool,
    center_id: &str,
    session: &SessionScope,
) -> Result<SessionAttendance, ApiError> {
    let rows = sqlx::query(
        "SELECT u.id::text AS student_user_id, u.full_name AS student_name, \
             u.email AS student_email, \
             COALESCE(e.status, 'withdrawn') AS enrollment_status, \
             a.status AS attendance_status, a.checkin_source, \
             a.teacher_note, \
             a.coordinator_note, m.full_name AS marked_by_name, \
             a.marked_at::text AS marked_at, \
             a.updated_at::text AS updated_at \
         FROM users u \
         LEFT JOIN LATERAL ( \
             SELECT status FROM enrollments \
             WHERE class_id = $1::uuid AND student_id = u.id \
               AND deleted_at IS NULL \
             ORDER BY (status = 'active') DESC, enrolled_at DESC \
             LIMIT 1) e ON true \
         LEFT JOIN student_attendance a \
             ON a.session_id = $2::uuid AND a.student_id = u.id \
            AND a.deleted_at IS NULL \
         LEFT JOIN users m ON m.id = a.marked_by \
         WHERE u.center_id = $3::uuid \
           AND (e.status = 'active' OR a.id IS NOT NULL) \
         ORDER BY u.full_name, u.email",
    )
    .bind(&session.class_id)
    .bind(&session.session_id)
    .bind(center_id)
    .fetch_all(pool)
    .await?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in &rows {
        entries.push(AttendanceEntry {
            student_user_id: row.try_get("student_user_id")?,
            student_name: row.try_get("student_name")?,
            student_email: row.try_get("student_email")?,
            enrollment_status: row.try_get("enrollment_status")?,
            status: row.try_get("attendance_status")?,
            checkin_source: row.try_get("checkin_source")?,
            teacher_note: row.try_get("teacher_note")?,
            coordinator_note: row.try_get("coordinator_note")?,
            marked_by_name: row.try_get("marked_by_name")?,
            marked_at: row.try_get("marked_at")?,
            updated_at: row.try_get("updated_at")?,
        });
    }
    Ok(SessionAttendance {
        session_id: session.session_id.clone(),
        class_id: session.class_id.clone(),
        class_code: session.class_code.clone(),
        class_name: session.class_name.clone(),
        starts_at: session.starts_at.clone(),
        ends_at: session.ends_at.clone(),
        session_status: session.status.clone(),
        topic: session.topic.clone(),
        summary: summarize(&entries),
        entries,
    })
}

// ---------------------------------------------------------------------
// Attendance endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/sessions/{id}/attendance` — the attendance sheet of
/// one session; TEACHER/TA only for assigned sessions.
#[utoipa::path(
    get,
    path = "/api/v1/sessions/{id}/attendance",
    tag = "attendance",
    description = "Attendance sheet of one class session: actively enrolled students with their marked status (null when unmarked) and present/absent/excused/late/unmarked summary; TEACHER/TA only see assigned sessions. Requires permission attendance:read.",
    params(("id" = String, Path, description = "Session id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Session attendance sheet", body = Envelope<SessionAttendance>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_session_attendance(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Json<Envelope<SessionAttendance>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "attendance:read").await?;
    let center_id = require_center(&caller)?;
    let session =
        load_session_scope(&state.pool, &center_id, &session_id, caller.user_id()).await?;
    require_staff_scope(staff_scope(&caller_roles(&state, &caller).await?), &session)?;
    Ok(Envelope::ok(
        load_attendance_sheet(&state.pool, &center_id, &session).await?,
    ))
}

/// `PUT /api/v1/sessions/{id}/attendance` — bulk upsert of the
/// attendance sheet, all-or-nothing; TEACHER/TA only for assigned
/// sessions, a cancelled session refuses marking.
#[utoipa::path(
    put,
    path = "/api/v1/sessions/{id}/attendance",
    tag = "attendance",
    description = "Mark student attendance for one class session in bulk (present/absent/excused/late, optional teacher/coordinator notes), all-or-nothing; students must be actively enrolled in the class (ATTENDANCE_STUDENT_NOT_ENROLLED), a cancelled session answers SESSION_CANCELLED, TEACHER/TA only mark assigned sessions. Requires permission attendance:update.",
    params(("id" = String, Path, description = "Session id (UUID)")),
    request_body = MarkAttendanceRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated session attendance sheet", body = Envelope<SessionAttendance>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn mark_session_attendance(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(request): Json<MarkAttendanceRequest>,
) -> Result<Json<Envelope<SessionAttendance>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "attendance:update").await?;
    let center_id = require_center(&caller)?;
    let entries = validate_mark_entries(request.entries)?;
    let session =
        load_session_scope(&state.pool, &center_id, &session_id, caller.user_id()).await?;
    require_staff_scope(staff_scope(&caller_roles(&state, &caller).await?), &session)?;

    let mut tx = state.pool.begin().await?;
    // Serialize marking of one session so the enrollment check and
    // the upserts are atomic against concurrent markers and
    // withdrawals.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("lms-attendance:{}", session.session_id))
        .execute(&mut *tx)
        .await?;
    // Re-read the session status under the lock: it may have been
    // cancelled after the scope load above.
    let live_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM class_sessions \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&session.session_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    match live_status.as_deref() {
        None => return Err(session_not_found()),
        Some("cancelled") => return Err(session_cancelled()),
        Some(_) => {}
    }
    // Markable students: actively enrolled in the class, plus anyone
    // who already has a row for this session (history correction).
    let markable: HashSet<String> = sqlx::query_scalar::<_, String>(
        "SELECT student_id::text FROM enrollments \
         WHERE class_id = $1::uuid AND status = 'active' \
           AND deleted_at IS NULL \
         UNION \
         SELECT student_id::text FROM student_attendance \
         WHERE session_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&session.class_id)
    .bind(&session.session_id)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .collect();
    let not_enrolled: Vec<&str> = entries
        .iter()
        .map(|entry| entry.student_id.as_str())
        .filter(|student_id| !markable.contains(*student_id))
        .collect();
    if !not_enrolled.is_empty() {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ATTENDANCE_STUDENT_NOT_ENROLLED",
            "Every marked student must be actively enrolled in the class.",
        );
        error.details = Some(serde_json::json!({ "studentUserIds": not_enrolled }));
        return Err(error);
    }
    // Previous statuses inside the same transaction decide
    // which entries transition into absent/late and therefore
    // alert the student and linked parents (phase 9 triggers).
    let previous_rows = sqlx::query(
        "SELECT student_id::text AS student_id, status \
         FROM student_attendance \
         WHERE session_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&session.session_id)
    .fetch_all(&mut *tx)
    .await?;
    let previous: std::collections::HashMap<String, String> = previous_rows
        .iter()
        .map(|row| {
            Ok::<(String, String), ApiError>((row.try_get("student_id")?, row.try_get("status")?))
        })
        .collect::<Result<_, _>>()?;
    let alert_transitions: Vec<(String, String)> = entries
        .iter()
        .filter(|entry| {
            triggers::attendance_alert_transition(
                previous.get(&entry.student_id).map(String::as_str),
                &entry.status,
            )
        })
        .map(|entry| (entry.student_id.clone(), entry.status.clone()))
        .collect();
    for entry in &entries {
        sqlx::query(
            "INSERT INTO student_attendance ( \
                 center_id, class_id, session_id, student_id, status, \
                 teacher_note, coordinator_note, marked_by, marked_at) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, $7, \
                 $8::uuid, now()) \
             ON CONFLICT (session_id, student_id) WHERE deleted_at IS NULL \
             DO UPDATE SET \
                 status = EXCLUDED.status, \
                 teacher_note = CASE WHEN $9 \
                     THEN EXCLUDED.teacher_note \
                     ELSE student_attendance.teacher_note END, \
                 coordinator_note = CASE WHEN $10 \
                     THEN EXCLUDED.coordinator_note \
                     ELSE student_attendance.coordinator_note END, \
                 marked_by = EXCLUDED.marked_by, \
                 checkin_source = 'staff', \
                 marked_at = now(), updated_at = now()",
        )
        .bind(&center_id)
        .bind(&session.class_id)
        .bind(&session.session_id)
        .bind(&entry.student_id)
        .bind(&entry.status)
        .bind(entry.teacher_note.as_ref().and_then(Option::as_deref))
        .bind(entry.coordinator_note.as_ref().and_then(Option::as_deref))
        .bind(caller.user_id())
        .bind(entry.teacher_note.is_some())
        .bind(entry.coordinator_note.is_some())
        .execute(&mut *tx)
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "attendance.marked",
        "session",
        &session.session_id,
    )
    .await?;
    let class_label = format!("{} ({})", session.class_name, session.class_code);
    let deliveries = triggers::attendance_alert_deliveries_tx(
        &mut tx,
        &center_id,
        &session.session_id,
        &class_label,
        &session.starts_at,
        &alert_transitions,
    )
    .await?;
    let trigger_events = triggers::emit_trigger_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        triggers::TriggerBatch {
            kind: "attendance_alert",
            category: "ATTENDANCE",
            link_path: Some("/dashboard/attendance"),
            deliveries,
        },
    )
    .await?;
    tx.commit().await?;
    triggers::publish_trigger_events(&state, &center_id, &trigger_events);
    Ok(Envelope::ok(
        load_attendance_sheet(&state.pool, &center_id, &session).await?,
    ))
}

// ---------------------------------------------------------------------
// Parent child attendance and computed absence/late alerts
// ---------------------------------------------------------------------

fn student_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "STUDENT_NOT_FOUND",
        "Student was not found.",
    )
}

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

/// Summary columns over the attendance alias `a` joined to its
/// session alias `s`, shared by the linked-children list and the
/// child history. Cancelled sessions never count.
const STUDENT_SUMMARY_COLUMNS: &str = "count(a.id) FILTER (WHERE s.status <> 'cancelled' AND cl.deleted_at IS NULL) \
     AS total_marked, \
     count(a.id) FILTER (WHERE s.status <> 'cancelled' AND cl.deleted_at IS NULL AND a.status IN ('present', 'made_up')) \
     AS present_count, \
     count(a.id) FILTER (WHERE s.status <> 'cancelled' AND cl.deleted_at IS NULL AND a.status = 'absent') \
     AS absent_count, \
     count(a.id) FILTER (WHERE s.status <> 'cancelled' AND cl.deleted_at IS NULL AND a.status = 'excused') \
     AS excused_count, \
     count(a.id) FILTER (WHERE s.status <> 'cancelled' AND cl.deleted_at IS NULL AND a.status = 'late') \
     AS late_count";

fn student_summary_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<StudentAttendanceSummary, ApiError> {
    let absent: i64 = row.try_get("absent_count")?;
    let late: i64 = row.try_get("late_count")?;
    Ok(StudentAttendanceSummary {
        total_marked: row.try_get("total_marked")?,
        present: row.try_get("present_count")?,
        absent,
        excused: row.try_get("excused_count")?,
        late,
        alert_count: absent + late,
    })
}

/// `GET /api/v1/attendance/my-children` — students actively linked
/// to the calling parent, each with an attendance summary. An
/// account without the PARENT role receives an empty page.
#[utoipa::path(
    get,
    path = "/api/v1/attendance/my-children",
    tag = "attendance",
    description = "Students actively linked to the calling parent account (CHILD scope), each with present/absent/excused/late counts and the computed absent+late alert count over non-cancelled sessions; page/perPage default 20 max 100 with meta. Accounts without the PARENT role receive an empty page. Requires permission attendance:read.",
    params(ListMyChildrenQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Linked children page", body = Envelope<Vec<LinkedChild>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_my_children(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListMyChildrenQuery>,
) -> Result<Json<Envelope<Vec<LinkedChild>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "attendance:read").await?;
    let center_id = require_center(&caller)?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    if !is_parent(&caller_roles(&state, &caller).await?) {
        return Ok(Envelope::paged(Vec::new(), page_meta(page, per_page, 0)));
    }
    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM parent_student_links l \
         JOIN users u ON u.id = l.student_user_id \
         WHERE l.parent_user_id = $1::uuid AND l.center_id = $2::uuid \
           AND l.deleted_at IS NULL AND u.center_id = $2::uuid",
    )
    .bind(caller.user_id())
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT u.id::text AS student_user_id, u.full_name AS student_name, \
             u.email AS student_email, l.relationship, {STUDENT_SUMMARY_COLUMNS} \
         FROM parent_student_links l \
         JOIN users u ON u.id = l.student_user_id \
         LEFT JOIN student_attendance a \
             ON a.student_id = u.id AND a.center_id = $2::uuid \
            AND a.deleted_at IS NULL \
         LEFT JOIN class_sessions s \
             ON s.id = a.session_id AND s.deleted_at IS NULL \
         LEFT JOIN classes cl ON cl.id = a.class_id \
         WHERE l.parent_user_id = $1::uuid AND l.center_id = $2::uuid \
           AND l.deleted_at IS NULL AND u.center_id = $2::uuid \
         GROUP BY u.id, u.full_name, u.email, l.relationship \
         ORDER BY u.full_name, u.email \
         LIMIT $3 OFFSET $4"
    )))
    .bind(caller.user_id())
    .bind(&center_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut children = Vec::with_capacity(rows.len());
    for row in &rows {
        children.push(LinkedChild {
            student_user_id: row.try_get("student_user_id")?,
            student_name: row.try_get("student_name")?,
            student_email: row.try_get("student_email")?,
            relationship: row.try_get("relationship")?,
            summary: student_summary_from_row(row)?,
        });
    }
    Ok(Envelope::paged(children, page_meta(page, per_page, total)))
}

/// `GET /api/v1/attendance/children/{studentId}` — marked
/// attendance history of one linked child, newest session first.
/// A student who is not actively linked to the caller, belongs to
/// another center, or does not exist answers the same
/// `STUDENT_NOT_FOUND`, so probing ids reveals nothing.
#[utoipa::path(
    get,
    path = "/api/v1/attendance/children/{studentId}",
    tag = "attendance",
    description = "Attendance history of one student actively linked to the calling parent (CHILD scope): identity, unfiltered present/absent/excused/late summary with computed alert count, and one page of marked rows (newest session first, page/perPage default 20 max 100 with meta, optional status filter; cancelled sessions excluded, coordinator care note not exposed). A student not linked to the caller, of another center, or missing answers STUDENT_NOT_FOUND. Requires permission attendance:read.",
    params(("studentId" = String, Path, description = "Linked student id (UUID)"), ChildAttendanceQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Child attendance history page", body = Envelope<ChildAttendance>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_child_attendance(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(student_id): Path<String>,
    Query(query): Query<ChildAttendanceQuery>,
) -> Result<Json<Envelope<ChildAttendance>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "attendance:read").await?;
    let center_id = require_center(&caller)?;
    let status_filter = validate_attendance_status_filter(query.status.as_deref())?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    if !is_parent(&caller_roles(&state, &caller).await?)
        || uuid::Uuid::parse_str(&student_id).is_err()
    {
        return Err(student_not_found());
    }
    // The link row is the authorization record: identity and
    // summary load through it, so an unlinked or cross-center
    // student never produces a row.
    let child = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT u.id::text AS student_user_id, u.full_name AS student_name, \
             u.email AS student_email, l.relationship, {STUDENT_SUMMARY_COLUMNS} \
         FROM parent_student_links l \
         JOIN users u ON u.id = l.student_user_id \
         LEFT JOIN student_attendance a \
             ON a.student_id = u.id AND a.center_id = $3::uuid \
            AND a.deleted_at IS NULL \
         LEFT JOIN class_sessions s \
             ON s.id = a.session_id AND s.deleted_at IS NULL \
         LEFT JOIN classes cl ON cl.id = a.class_id \
         WHERE l.parent_user_id = $1::uuid AND l.student_user_id = $2::uuid \
           AND l.center_id = $3::uuid AND l.deleted_at IS NULL \
           AND u.center_id = $3::uuid \
         GROUP BY u.id, u.full_name, u.email, l.relationship"
    )))
    .bind(caller.user_id())
    .bind(&student_id)
    .bind(&center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(child) = child else {
        return Err(student_not_found());
    };
    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM student_attendance a \
         JOIN class_sessions s ON s.id = a.session_id \
         JOIN classes c ON c.id = a.class_id \
         WHERE a.center_id = $1::uuid AND a.student_id = $2::uuid \
           AND a.deleted_at IS NULL AND s.deleted_at IS NULL \
           AND c.deleted_at IS NULL AND s.status <> 'cancelled' \
           AND ($3::text IS NULL OR a.status = $3)",
    )
    .bind(&center_id)
    .bind(&student_id)
    .bind(status_filter)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(
        "SELECT a.id::text AS id, a.session_id::text AS session_id, \
             a.class_id::text AS class_id, c.code AS class_code, \
             c.name AS class_name, s.starts_at::text AS starts_at, \
             s.ends_at::text AS ends_at, s.status AS session_status, \
             s.topic, a.status, a.checkin_source, a.teacher_note, \
             a.marked_at::text AS marked_at, \
             a.updated_at::text AS updated_at \
         FROM student_attendance a \
         JOIN class_sessions s ON s.id = a.session_id \
         JOIN classes c ON c.id = a.class_id \
         WHERE a.center_id = $1::uuid AND a.student_id = $2::uuid \
           AND a.deleted_at IS NULL AND s.deleted_at IS NULL \
           AND c.deleted_at IS NULL AND s.status <> 'cancelled' \
           AND ($3::text IS NULL OR a.status = $3) \
         ORDER BY s.starts_at DESC, a.marked_at DESC \
         LIMIT $4 OFFSET $5",
    )
    .bind(&center_id)
    .bind(&student_id)
    .bind(status_filter)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in &rows {
        entries.push(ChildAttendanceEntry {
            id: row.try_get("id")?,
            session_id: row.try_get("session_id")?,
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            starts_at: row.try_get("starts_at")?,
            ends_at: row.try_get("ends_at")?,
            session_status: row.try_get("session_status")?,
            topic: row.try_get("topic")?,
            status: row.try_get("status")?,
            checkin_source: row.try_get("checkin_source")?,
            teacher_note: row.try_get("teacher_note")?,
            marked_at: row.try_get("marked_at")?,
            updated_at: row.try_get("updated_at")?,
        });
    }
    Ok(Envelope::paged(
        ChildAttendance {
            student_user_id: child.try_get("student_user_id")?,
            student_name: child.try_get("student_name")?,
            student_email: child.try_get("student_email")?,
            relationship: child.try_get("relationship")?,
            summary: student_summary_from_row(&child)?,
            entries,
        },
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/attendance/alerts` — computed absence/late alert
/// list, newest session first. Center managers see the whole
/// center, TEACHER/TA only assigned classes, a PARENT only linked
/// children. Nothing is sent anywhere: email/Zalo delivery waits
/// for a notification channel.
#[utoipa::path(
    get,
    path = "/api/v1/attendance/alerts",
    tag = "attendance",
    description = "Computed absence/late alerts from marked attendance (absent or late rows of non-cancelled sessions, newest session first, page/perPage default 20 max 100 with meta, optional status absent/late and studentUserId filters). SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR see the whole center, TEACHER/TA only assigned classes, PARENT only linked children; a student outside the caller's scope yields an empty page. Alerts are derived on read with no stored state, and no email/Zalo message is sent until a notification channel exists. Requires permission attendance:read.",
    params(ListAttendanceAlertsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Attendance alert page", body = Envelope<Vec<AttendanceAlert>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_attendance_alerts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListAttendanceAlertsQuery>,
) -> Result<Json<Envelope<Vec<AttendanceAlert>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "attendance:read").await?;
    let center_id = require_center(&caller)?;
    let status_filter = validate_alert_status_filter(query.status.as_deref())?;
    let student_filter = match query.student_user_id.as_deref() {
        None => None,
        Some(value) if uuid::Uuid::parse_str(value.trim()).is_ok() => {
            Some(value.trim().to_string())
        }
        // A malformed student filter matches nobody instead of
        // revealing the expected id shape.
        Some(_) => {
            let (page, per_page) = normalize_pagination(query.page, query.per_page);
            return Ok(Envelope::paged(Vec::new(), page_meta(page, per_page, 0)));
        }
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = alert_scope(&caller_roles(&state, &caller).await?).ok_or_else(permission_denied)?;
    // Scope condition over aliases a (attendance), s (session) and
    // c (class); $2 is always the caller id.
    let scope_condition = match scope {
        AlertScope::Center => "true",
        AlertScope::Assigned => {
            "(s.teacher_id = $2::uuid OR s.assistant_id = $2::uuid \
              OR c.teacher_id = $2::uuid OR c.assistant_id = $2::uuid)"
        }
        AlertScope::Children => {
            "EXISTS( \
                 SELECT 1 FROM parent_student_links l \
                 WHERE l.parent_user_id = $2::uuid \
                   AND l.student_user_id = a.student_id \
                   AND l.center_id = $1::uuid AND l.deleted_at IS NULL)"
        }
    };
    let from_where = format!(
        "FROM student_attendance a \
         JOIN class_sessions s ON s.id = a.session_id \
         JOIN classes c ON c.id = a.class_id \
         JOIN users u ON u.id = a.student_id \
         WHERE a.center_id = $1::uuid AND a.deleted_at IS NULL \
           AND s.deleted_at IS NULL AND c.deleted_at IS NULL \
           AND s.status <> 'cancelled' \
           AND a.status IN ('absent', 'late') \
           AND ($3::text IS NULL OR a.status = $3) \
           AND ($4::uuid IS NULL OR a.student_id = $4::uuid) \
           AND {scope_condition}"
    );
    let total =
        sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!("SELECT count(*) {from_where}")))
            .bind(&center_id)
            .bind(caller.user_id())
            .bind(status_filter)
            .bind(&student_filter)
            .fetch_one(&state.pool)
            .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT a.id::text AS id, a.status AS kind, \
             a.student_id::text AS student_user_id, \
             u.full_name AS student_name, u.email AS student_email, \
             a.session_id::text AS session_id, \
             a.class_id::text AS class_id, c.code AS class_code, \
             c.name AS class_name, s.starts_at::text AS starts_at, \
             s.ends_at::text AS ends_at, s.topic, a.teacher_note, \
             a.marked_at::text AS marked_at \
         {from_where} \
         ORDER BY s.starts_at DESC, a.marked_at DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(status_filter)
    .bind(&student_filter)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut alerts = Vec::with_capacity(rows.len());
    for row in &rows {
        alerts.push(AttendanceAlert {
            id: row.try_get("id")?,
            kind: row.try_get("kind")?,
            student_user_id: row.try_get("student_user_id")?,
            student_name: row.try_get("student_name")?,
            student_email: row.try_get("student_email")?,
            session_id: row.try_get("session_id")?,
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            starts_at: row.try_get("starts_at")?,
            ends_at: row.try_get("ends_at")?,
            topic: row.try_get("topic")?,
            teacher_note: row.try_get("teacher_note")?,
            marked_at: row.try_get("marked_at")?,
        });
    }
    Ok(Envelope::paged(alerts, page_meta(page, per_page, total)))
}

// ---------------------------------------------------------------------
// Teacher/TA timesheet endpoints
// ---------------------------------------------------------------------

/// Columns of one recorded timesheet row with its session, class
/// and staff names, shared by every timesheet read.
const TIMESHEET_COLUMNS: &str = "t.id::text AS id, t.session_id::text AS session_id, \
     t.class_id::text AS class_id, c.code AS class_code, c.name AS class_name, \
     s.starts_at::text AS starts_at, s.ends_at::text AS ends_at, \
     s.status AS session_status, s.topic, \
     t.staff_user_id::text AS staff_user_id, u.full_name AS staff_name, \
     u.email AS staff_email, t.staff_role, t.status, \
     t.check_in_at::text AS check_in_at, t.check_out_at::text AS check_out_at, \
     t.late_minutes::bigint AS late_minutes, \
     t.actual_duration_minutes::bigint AS actual_duration_minutes, \
     t.note, t.check_out_note, r.full_name AS recorded_by_name, \
     x.full_name AS check_out_recorded_by_name";

const TIMESHEET_JOINS: &str = "FROM teacher_attendance t \
     JOIN class_sessions s ON s.id = t.session_id \
     JOIN classes c ON c.id = t.class_id \
     JOIN users u ON u.id = t.staff_user_id \
     LEFT JOIN users r ON r.id = t.recorded_by \
     LEFT JOIN users x ON x.id = t.check_out_recorded_by";

fn timesheet_entry_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<TeacherTimesheetEntry, ApiError> {
    Ok(TeacherTimesheetEntry {
        id: row.try_get("id")?,
        session_id: row.try_get("session_id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        starts_at: row.try_get("starts_at")?,
        ends_at: row.try_get("ends_at")?,
        session_status: row.try_get("session_status")?,
        topic: row.try_get("topic")?,
        staff_user_id: row.try_get("staff_user_id")?,
        staff_name: row.try_get("staff_name")?,
        staff_email: row.try_get("staff_email")?,
        staff_role: row.try_get("staff_role")?,
        status: row.try_get("status")?,
        check_in_at: row.try_get("check_in_at")?,
        check_out_at: row.try_get("check_out_at")?,
        late_minutes: row.try_get("late_minutes")?,
        actual_duration_minutes: row.try_get("actual_duration_minutes")?,
        note: row.try_get("note")?,
        check_out_note: row.try_get("check_out_note")?,
        recorded_by_name: row.try_get("recorded_by_name")?,
        check_out_recorded_by_name: row.try_get("check_out_recorded_by_name")?,
    })
}

async fn load_timesheet_entry(
    pool: &sqlx::PgPool,
    center_id: &str,
    record_id: &str,
) -> Result<TeacherTimesheetEntry, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {TIMESHEET_COLUMNS} {TIMESHEET_JOINS} \
         WHERE t.id = $1::uuid AND t.center_id = $2::uuid \
           AND t.deleted_at IS NULL"
    )))
    .bind(record_id)
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    timesheet_entry_from_row(&row)
}

/// Session timesheet: recorded rows plus a blank row for every
/// expected teacher/assistant who has not checked in yet, teacher
/// first, so a missing check-in is visible instead of absent.
async fn load_session_timesheet(
    pool: &sqlx::PgPool,
    center_id: &str,
    session: &SessionScope,
) -> Result<SessionTimesheet, ApiError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {TIMESHEET_COLUMNS} {TIMESHEET_JOINS} \
         WHERE t.session_id = $1::uuid AND t.center_id = $2::uuid \
           AND t.deleted_at IS NULL \
         ORDER BY (t.staff_role = 'teacher') DESC, u.full_name, u.email"
    )))
    .bind(&session.session_id)
    .bind(center_id)
    .fetch_all(pool)
    .await?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in &rows {
        entries.push(timesheet_entry_from_row(row)?);
    }
    let missing: Vec<(String, &'static str)> = session
        .expected_staff()
        .into_iter()
        .filter(|(id, _)| !entries.iter().any(|entry| entry.staff_user_id == *id))
        .collect();
    if !missing.is_empty() {
        let ids: Vec<String> = missing.iter().map(|(id, _)| id.clone()).collect();
        let users = sqlx::query(
            "SELECT id::text AS id, full_name, email FROM users \
             WHERE id::text = ANY($1) AND center_id = $2::uuid",
        )
        .bind(&ids)
        .bind(center_id)
        .fetch_all(pool)
        .await?;
        for (id, role) in &missing {
            let Some(user) = users.iter().find(|row| {
                row.try_get::<String, _>("id")
                    .is_ok_and(|value| value == *id)
            }) else {
                continue;
            };
            let blank = TeacherTimesheetEntry {
                id: None,
                session_id: session.session_id.clone(),
                class_id: session.class_id.clone(),
                class_code: session.class_code.clone(),
                class_name: session.class_name.clone(),
                starts_at: session.starts_at.clone(),
                ends_at: session.ends_at.clone(),
                session_status: session.status.clone(),
                topic: session.topic.clone(),
                staff_user_id: id.clone(),
                staff_name: user.try_get("full_name")?,
                staff_email: user.try_get("email")?,
                staff_role: (*role).to_string(),
                status: None,
                check_in_at: None,
                check_out_at: None,
                late_minutes: None,
                actual_duration_minutes: None,
                note: None,
                check_out_note: None,
                recorded_by_name: None,
                check_out_recorded_by_name: None,
            };
            // Teacher blank row first, assistant after recorded rows
            // of the teacher, mirroring the recorded ordering.
            if *role == "teacher" {
                entries.insert(0, blank);
            } else {
                entries.push(blank);
            }
        }
    }
    Ok(SessionTimesheet {
        session_id: session.session_id.clone(),
        class_id: session.class_id.clone(),
        class_code: session.class_code.clone(),
        class_name: session.class_name.clone(),
        starts_at: session.starts_at.clone(),
        ends_at: session.ends_at.clone(),
        session_status: session.status.clone(),
        topic: session.topic.clone(),
        entries,
    })
}

/// Shared check-in/check-out write: permission, target resolution
/// (self, or coordinator on behalf with a reason), assignment
/// scope, then the state gate and the write inside one transaction
/// serialized per (session, staff member).
async fn record_timesheet(
    state: &AppState,
    headers: &HeaderMap,
    request: TeacherCheckinRequest,
    action: TimesheetAction,
) -> Result<TeacherTimesheetEntry, ApiError> {
    let caller = rbac::require_permission(state, headers, "attendance:teacher-checkin").await?;
    let center_id = require_center(&caller)?;
    let request = validate_checkin_request(request)?;
    let roles = caller_roles(state, &caller).await?;
    let target_id = resolve_timesheet_target(caller.user_id(), &roles, &request)?;
    let session = load_session_scope(
        &state.pool,
        &center_id,
        &request.session_id,
        caller.user_id(),
    )
    .await?;
    // Only the session's teacher/assistant has a shift to record;
    // anyone else (including a coordinator naming an unassigned
    // colleague) sees the same not-found as a missing session.
    let Some(staff_role) = session.staff_role_for(&target_id) else {
        return Err(session_not_found());
    };

    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!(
            "lms-teacher-timesheet:{}:{target_id}",
            session.session_id
        ))
        .execute(&mut *tx)
        .await?;
    // Re-read the session under the lock: it may have been
    // cancelled after the scope load above. The server clock is
    // the only clock: clients never send check-in times.
    let live = sqlx::query(
        "SELECT status, \
             floor(extract(epoch from (now() - starts_at)))::bigint \
                 AS seconds_after_start \
         FROM class_sessions \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&session.session_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(live) = live else {
        return Err(session_not_found());
    };
    let live_status: String = live.try_get("status")?;
    let seconds_after_start: i64 = live.try_get("seconds_after_start")?;
    let existing = sqlx::query(
        "SELECT id::text AS id, check_out_at IS NOT NULL AS checked_out, \
             floor(extract(epoch from (now() - check_in_at)))::bigint \
                 AS seconds_since_check_in \
         FROM teacher_attendance \
         WHERE session_id = $1::uuid AND staff_user_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&session.session_id)
    .bind(&target_id)
    .fetch_optional(&mut *tx)
    .await?;
    let state_of_row = match &existing {
        None => TimesheetState::NotCheckedIn,
        Some(row) if row.try_get::<bool, _>("checked_out")? => TimesheetState::CheckedOut,
        Some(_) => TimesheetState::CheckedIn,
    };
    timesheet_gate(action, &live_status, state_of_row)?;

    let record_id = match action {
        TimesheetAction::CheckIn => {
            let (status, late_minutes) = checkin_assessment(seconds_after_start);
            sqlx::query_scalar::<_, String>(
                "INSERT INTO teacher_attendance ( \
                     center_id, class_id, session_id, staff_user_id, \
                     staff_role, status, check_in_at, late_minutes, \
                     note, recorded_by) \
                 VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, \
                     now(), $7, $8, $9::uuid) \
                 RETURNING id::text",
            )
            .bind(&center_id)
            .bind(&session.class_id)
            .bind(&session.session_id)
            .bind(&target_id)
            .bind(staff_role)
            .bind(status)
            .bind(i32::try_from(late_minutes).unwrap_or(i32::MAX))
            .bind(request.note.as_deref())
            .bind(caller.user_id())
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| match &error {
                // One live row per (session, staff member) unique
                // index, the backstop behind the advisory lock.
                sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
                    ApiError::new(
                        StatusCode::CONFLICT,
                        "TEACHER_ALREADY_CHECKED_IN",
                        "Teacher has already checked in for this session.",
                    )
                }
                _ => ApiError::from(error),
            })?
        }
        TimesheetAction::CheckOut => {
            // The gate above already refused check-out without a
            // checked-in row; this only satisfies the type checker.
            let Some(existing) = existing else {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "TEACHER_NOT_CHECKED_IN",
                    "Teacher has not checked in for this session.",
                ));
            };
            let seconds_since_check_in: i64 = existing.try_get("seconds_since_check_in")?;
            sqlx::query_scalar::<_, String>(
                "UPDATE teacher_attendance \
                 SET check_out_at = now(), \
                     actual_duration_minutes = $2, \
                     check_out_note = $3, \
                     check_out_recorded_by = $4::uuid, \
                     updated_at = now() \
                 WHERE id = $1::uuid \
                 RETURNING id::text",
            )
            .bind(existing.try_get::<String, _>("id")?)
            .bind(
                i32::try_from(actual_duration_minutes(seconds_since_check_in)).unwrap_or(i32::MAX),
            )
            .bind(request.note.as_deref())
            .bind(caller.user_id())
            .fetch_one(&mut *tx)
            .await?
        }
    };
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        match action {
            TimesheetAction::CheckIn => "teacher_attendance.checked_in",
            TimesheetAction::CheckOut => "teacher_attendance.checked_out",
        },
        "teacher_attendance",
        &record_id,
    )
    .await?;
    tx.commit().await?;
    load_timesheet_entry(&state.pool, &center_id, &record_id).await
}

/// `POST /api/v1/attendance/teacher-checkin` — the assigned
/// teacher/TA checks in to a teaching session (or a coordinator
/// records it on their behalf with a reason).
#[utoipa::path(
    post,
    path = "/api/v1/attendance/teacher-checkin",
    tag = "attendance",
    description = "Teacher/TA check-in for one class session: the caller must be the session teacher or assistant, or a CLASS_COORDINATOR recording on their behalf with staffUserId and a mandatory reason in note. The server derives on_time/late and lateMinutes from the scheduled start; a cancelled session answers SESSION_CANCELLED, a second check-in TEACHER_ALREADY_CHECKED_IN, an unassigned staff member SESSION_NOT_FOUND. Requires permission attendance:teacher-checkin.",
    request_body = TeacherCheckinRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded check-in", body = Envelope<TeacherTimesheetEntry>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn teacher_checkin(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<TeacherCheckinRequest>,
) -> Result<(StatusCode, Json<Envelope<TeacherTimesheetEntry>>), ApiError> {
    let entry = record_timesheet(&state, &headers, request, TimesheetAction::CheckIn).await?;
    Ok((StatusCode::CREATED, Envelope::ok(entry)))
}

/// `POST /api/v1/attendance/teacher-checkout` — completes the
/// shift and derives the actual taught minutes.
#[utoipa::path(
    post,
    path = "/api/v1/attendance/teacher-checkout",
    tag = "attendance",
    description = "Teacher/TA check-out for one class session, same caller rules as check-in; derives actualDurationMinutes from check-in to check-out. Check-out without check-in answers TEACHER_NOT_CHECKED_IN, a second check-out TEACHER_ALREADY_CHECKED_OUT, a cancelled session SESSION_CANCELLED. Requires permission attendance:teacher-checkin.",
    request_body = TeacherCheckinRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Recorded check-out", body = Envelope<TeacherTimesheetEntry>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn teacher_checkout(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<TeacherCheckinRequest>,
) -> Result<Json<Envelope<TeacherTimesheetEntry>>, ApiError> {
    let entry = record_timesheet(&state, &headers, request, TimesheetAction::CheckOut).await?;
    Ok(Envelope::ok(entry))
}

/// `GET /api/v1/sessions/{id}/timesheet` — expected and recorded
/// teacher/TA shifts of one session; TEACHER/TA only their own
/// sessions, managers the whole center.
#[utoipa::path(
    get,
    path = "/api/v1/sessions/{id}/timesheet",
    tag = "attendance",
    description = "Teacher/TA timesheet of one class session: expected teacher/assistant rows (status null before check-in) with on_time/late, lateMinutes, check-in/out times and actualDurationMinutes; TEACHER/TA only see assigned sessions. Requires permission timesheets:read.",
    params(("id" = String, Path, description = "Session id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Session timesheet", body = Envelope<SessionTimesheet>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_session_timesheet(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Json<Envelope<SessionTimesheet>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "timesheets:read").await?;
    let center_id = require_center(&caller)?;
    let session =
        load_session_scope(&state.pool, &center_id, &session_id, caller.user_id()).await?;
    require_staff_scope(staff_scope(&caller_roles(&state, &caller).await?), &session)?;
    Ok(Envelope::ok(
        load_session_timesheet(&state.pool, &center_id, &session).await?,
    ))
}

/// `GET /api/v1/attendance/my-timesheet` — the caller's own
/// recorded shifts, newest session first, paginated.
#[utoipa::path(
    get,
    path = "/api/v1/attendance/my-timesheet",
    tag = "attendance",
    description = "The caller's own teacher/TA timesheet rows (newest session first, page/perPage default 20 max 100 with meta); accounts without recorded shifts receive an empty page. Requires permission timesheets:read.",
    params(ListMyTimesheetQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Own timesheet page", body = Envelope<Vec<TeacherTimesheetEntry>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_my_timesheet(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListMyTimesheetQuery>,
) -> Result<Json<Envelope<Vec<TeacherTimesheetEntry>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "timesheets:read").await?;
    let center_id = require_center(&caller)?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM teacher_attendance \
         WHERE center_id = $1::uuid AND staff_user_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .bind(caller.user_id())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {TIMESHEET_COLUMNS} {TIMESHEET_JOINS} \
         WHERE t.center_id = $1::uuid AND t.staff_user_id = $2::uuid \
           AND t.deleted_at IS NULL \
         ORDER BY s.starts_at DESC, t.check_in_at DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in &rows {
        entries.push(timesheet_entry_from_row(row)?);
    }
    Ok(Envelope::paged(entries, page_meta(page, per_page, total)))
}

// ---------------------------------------------------------------------
// Student QR self check-in endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/sessions/{id}/attendance/qr-code` — opens (or
/// rotates) the QR check-in code of one session; the plain token
/// is returned exactly once and only its hash is stored.
#[utoipa::path(
    post,
    path = "/api/v1/sessions/{id}/attendance/qr-code",
    tag = "attendance",
    description = "Open or rotate the student QR check-in code of one class session: the plain token is returned exactly once (only its hash is stored), expires after 300 seconds, and opening a new code revokes the previous live code of the session. The assigned TEACHER/TA or a CLASS_COORDINATOR may open it; anyone else answers SESSION_NOT_FOUND, a cancelled session SESSION_CANCELLED. Requires permission attendance:qr-code-create.",
    params(("id" = String, Path, description = "Session id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Opened QR check-in code", body = Envelope<AttendanceQrCode>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_attendance_qr_code(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<(StatusCode, Json<Envelope<AttendanceQrCode>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "attendance:qr-code-create").await?;
    let center_id = require_center(&caller)?;
    let session =
        load_session_scope(&state.pool, &center_id, &session_id, caller.user_id()).await?;
    qr_create_scope(
        &caller_roles(&state, &caller).await?,
        if session.caller_assigned {
            CallerAssignment::Assigned
        } else {
            CallerAssignment::NotAssigned
        },
    )?;

    // The plain token leaves exactly once, in this response; the
    // database, the audit log and the server log only ever see its
    // peppered hash or the code row id.
    let plain_token = token::generate_one_time_code();
    let token_hash = token::hash_one_time_code(
        &state.config.refresh_token_pepper,
        QR_CODE_HASH_PURPOSE,
        &plain_token,
    );

    let mut tx = state.pool.begin().await?;
    // Serialize against marking and QR check-ins of the same
    // session, so rotation and a scan of the old code cannot
    // interleave into accepting a just-revoked code.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("lms-attendance:{}", session.session_id))
        .execute(&mut *tx)
        .await?;
    let live_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM class_sessions \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&session.session_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    match live_status.as_deref() {
        None => return Err(session_not_found()),
        Some("cancelled") => return Err(session_cancelled()),
        Some(_) => {}
    }
    // Rotation: the previous live code of the session stops
    // working the moment the new one opens.
    sqlx::query(
        "UPDATE attendance_qr_codes \
         SET revoked_at = now(), updated_at = now() \
         WHERE session_id = $1::uuid AND center_id = $2::uuid \
           AND revoked_at IS NULL AND deleted_at IS NULL",
    )
    .bind(&session.session_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    let row = sqlx::query(
        "INSERT INTO attendance_qr_codes ( \
             center_id, class_id, session_id, token_hash, created_by, \
             expires_at) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid, \
             now() + make_interval(secs => $6::double precision)) \
         RETURNING id::text AS id, expires_at::text AS expires_at",
    )
    .bind(&center_id)
    .bind(&session.class_id)
    .bind(&session.session_id)
    .bind(&token_hash)
    .bind(caller.user_id())
    .bind(QR_CODE_TTL_SECONDS)
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "attendance.qr_code_created",
        "attendance_qr_code",
        &row.try_get::<String, _>("id")?,
    )
    .await?;
    let expires_at: String = row.try_get("expires_at")?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(AttendanceQrCode {
            session_id: session.session_id.clone(),
            class_id: session.class_id.clone(),
            token: plain_token,
            expires_at,
            expires_in_seconds: QR_CODE_TTL_SECONDS,
        }),
    ))
}

/// `POST /api/v1/attendance/qr-checkin` — the signed-in student
/// checks themselves in with the session's live QR code.
#[utoipa::path(
    post,
    path = "/api/v1/attendance/qr-checkin",
    tag = "attendance",
    description = "Student QR self check-in: the caller must be actively enrolled in the class of the session the code belongs to (ATTENDANCE_STUDENT_NOT_ENROLLED otherwise) and checks in only themselves. The server derives present (at or before the scheduled start) or late with lateMinutes. A wrong code answers ATTENDANCE_QR_INVALID, an expired code ATTENDANCE_QR_EXPIRED, a rotated code ATTENDANCE_QR_REVOKED, a cancelled session SESSION_CANCELLED, and an already recorded attendance (second scan or staff record) ATTENDANCE_ALREADY_RECORDED without overwriting it. Requires permission attendance:self-checkin.",
    request_body = QrCheckinRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded self check-in", body = Envelope<QrCheckinResult>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn qr_checkin(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<QrCheckinRequest>,
) -> Result<(StatusCode, Json<Envelope<QrCheckinResult>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "attendance:self-checkin").await?;
    let center_id = require_center(&caller)?;
    let plain_token = validate_qr_token(&request.token)?;
    let token_hash = token::hash_one_time_code(
        &state.config.refresh_token_pepper,
        QR_CODE_HASH_PURPOSE,
        &plain_token,
    );
    // Resolve the code inside the caller's center only: a code of
    // another center answers the same invalid-code error as a
    // wrong code, so probing reveals nothing across tenants.
    let session_id = sqlx::query_scalar::<_, String>(
        "SELECT session_id::text FROM attendance_qr_codes \
         WHERE token_hash = $1 AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&token_hash)
    .bind(&center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(session_id) = session_id else {
        return Err(qr_code_invalid());
    };

    let mut tx = state.pool.begin().await?;
    // Same per-session lock as marking and code rotation: the
    // code state, enrollment and existing-row checks and the
    // insert are atomic against a rotation, a withdrawal, a staff
    // marking and a double scan.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("lms-attendance:{session_id}"))
        .execute(&mut *tx)
        .await?;
    let row = sqlx::query(
        "SELECT q.class_id::text AS class_id, \
             q.revoked_at IS NOT NULL AS revoked, \
             floor(extract(epoch from (q.expires_at - now())))::bigint \
                 AS seconds_until_expiry, \
             s.status AS session_status, \
             s.starts_at::text AS starts_at, s.ends_at::text AS ends_at, \
             floor(extract(epoch from (now() - s.starts_at)))::bigint \
                 AS seconds_after_start, \
             c.code AS class_code, c.name AS class_name, \
             EXISTS( \
                 SELECT 1 FROM enrollments e \
                 WHERE e.class_id = q.class_id \
                   AND e.student_id = $3::uuid \
                   AND e.status = 'active' AND e.deleted_at IS NULL) \
                 AS caller_enrolled, \
             a.status AS existing_status \
         FROM attendance_qr_codes q \
         JOIN class_sessions s ON s.id = q.session_id \
         JOIN classes c ON c.id = q.class_id \
         LEFT JOIN student_attendance a \
             ON a.session_id = q.session_id AND a.student_id = $3::uuid \
            AND a.deleted_at IS NULL \
         WHERE q.token_hash = $1 AND q.center_id = $2::uuid \
           AND q.deleted_at IS NULL AND s.deleted_at IS NULL \
           AND c.deleted_at IS NULL",
    )
    .bind(&token_hash)
    .bind(&center_id)
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(qr_code_invalid());
    };
    qr_code_gate(
        if row.try_get::<bool, _>("revoked")? {
            QrCodeRotation::RotatedAway
        } else {
            QrCodeRotation::Current
        },
        row.try_get::<i64, _>("seconds_until_expiry")?,
    )?;
    let session_status: String = row.try_get("session_status")?;
    let existing_status: Option<String> = row.try_get("existing_status")?;
    qr_checkin_gate(&session_status, existing_status.as_deref())?;
    if !row.try_get::<bool, _>("caller_enrolled")? {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ATTENDANCE_STUDENT_NOT_ENROLLED",
            "You are not actively enrolled in the class of this session.",
        ));
    }
    let class_id: String = row.try_get("class_id")?;
    let (status, late_minutes) =
        qr_attendance_status(row.try_get::<i64, _>("seconds_after_start")?);
    let inserted = sqlx::query(
        "INSERT INTO student_attendance ( \
             center_id, class_id, session_id, student_id, status, \
             checkin_source, marked_by, marked_at) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, 'qr', \
             $4::uuid, now()) \
         RETURNING id::text AS id, marked_at::text AS checked_in_at",
    )
    .bind(&center_id)
    .bind(&class_id)
    .bind(&session_id)
    .bind(caller.user_id())
    .bind(status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        // One live row per (session, student) unique index, the
        // backstop behind the advisory lock.
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            attendance_already_recorded()
        }
        _ => ApiError::from(error),
    })?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "attendance.qr_checked_in",
        "student_attendance",
        &inserted.try_get::<String, _>("id")?,
    )
    .await?;
    // A late QR self check-in alerts linked parents exactly
    // like a staff-marked late transition.
    let class_label = format!(
        "{} ({})",
        row.try_get::<String, _>("class_name")?,
        row.try_get::<String, _>("class_code")?
    );
    let starts_at: String = row.try_get("starts_at")?;
    let transitions = if triggers::attendance_alert_transition(None, status) {
        vec![(caller.user_id().to_string(), status.to_string())]
    } else {
        Vec::new()
    };
    let deliveries = triggers::attendance_alert_deliveries_tx(
        &mut tx,
        &center_id,
        &session_id,
        &class_label,
        &starts_at,
        &transitions,
    )
    .await?;
    let trigger_events = triggers::emit_trigger_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        triggers::TriggerBatch {
            kind: "attendance_alert",
            category: "ATTENDANCE",
            link_path: Some("/dashboard/attendance"),
            deliveries,
        },
    )
    .await?;
    let result = QrCheckinResult {
        session_id: session_id.clone(),
        class_id,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        starts_at: row.try_get("starts_at")?,
        ends_at: row.try_get("ends_at")?,
        status: status.to_string(),
        checked_in_at: inserted.try_get("checked_in_at")?,
        late_minutes,
    };
    tx.commit().await?;
    triggers::publish_trigger_events(&state, &center_id, &trigger_events);
    Ok((StatusCode::CREATED, Envelope::ok(result)))
}

// ---------------------------------------------------------------------
// Session feedback endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/sessions/{id}/feedback` — a student rates a
/// session they attended, once.
#[utoipa::path(
    post,
    path = "/api/v1/sessions/{id}/feedback",
    tag = "attendance",
    description = "Rate one class session as an actively enrolled student (rating 1-5, optional comment), once per session; a second rating answers FEEDBACK_ALREADY_SUBMITTED, a cancelled session SESSION_CANCELLED, a session that has not started SESSION_NOT_STARTED, a student marked absent/excused FEEDBACK_NOT_ATTENDED. Requires permission session-feedback:create.",
    params(("id" = String, Path, description = "Session id (UUID)")),
    request_body = CreateSessionFeedbackRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created", body = Envelope<SessionFeedback>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_session_feedback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(request): Json<CreateSessionFeedbackRequest>,
) -> Result<(StatusCode, Json<Envelope<SessionFeedback>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "session-feedback:create").await?;
    let center_id = require_center(&caller)?;
    let (rating, comment) = validate_feedback(request.rating, request.comment)?;
    let session =
        load_session_scope(&state.pool, &center_id, &session_id, caller.user_id()).await?;
    // Only actively enrolled students rate; everyone else sees the
    // same not-found as a missing session.
    if !session.caller_enrolled {
        return Err(session_not_found());
    }
    let attendance_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM student_attendance \
         WHERE session_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&session.session_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    feedback_gate(
        &session.status,
        session.timing,
        attendance_status.as_deref(),
    )?;

    let mut tx = state.pool.begin().await?;
    let feedback_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO session_feedback ( \
             center_id, class_id, session_id, student_id, rating, comment) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&session.class_id)
    .bind(&session.session_id)
    .bind(caller.user_id())
    .bind(rating)
    .bind(comment.as_deref())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        // One live feedback per (session, student) unique index.
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "FEEDBACK_ALREADY_SUBMITTED",
            "You have already rated this session.",
        ),
        _ => ApiError::from(error),
    })?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "session_feedback.created",
        "session_feedback",
        &feedback_id,
    )
    .await?;
    tx.commit().await?;
    let row = sqlx::query(
        "SELECT id::text AS id, rating, comment, created_at::text AS created_at \
         FROM session_feedback WHERE id = $1::uuid",
    )
    .bind(&feedback_id)
    .fetch_one(&state.pool)
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(SessionFeedback {
            id: row.try_get("id")?,
            rating: row.try_get("rating")?,
            comment: row.try_get("comment")?,
            created_at: row.try_get("created_at")?,
        }),
    ))
}

/// `GET /api/v1/sessions/{id}/feedback` — staff see the anonymized
/// aggregate and comments, a student only their own feedback.
#[utoipa::path(
    get,
    path = "/api/v1/sessions/{id}/feedback",
    tag = "attendance",
    description = "Session feedback view: staff receive feedbackCount, averageRating and anonymized comments (TEACHER/TA only for assigned sessions); an actively enrolled student receives only their own feedback and attendance status. Requires permission session-feedback:read.",
    params(("id" = String, Path, description = "Session id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Session feedback summary", body = Envelope<SessionFeedbackSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_session_feedback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Json<Envelope<SessionFeedbackSummary>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "session-feedback:read").await?;
    let center_id = require_center(&caller)?;
    let session =
        load_session_scope(&state.pool, &center_id, &session_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    // An account holding both staff and student roles gets the
    // staff view; the student view is for pure students.
    if let Some(scope) = staff_scope(&roles) {
        require_staff_scope(Some(scope), &session)?;
        let aggregate = sqlx::query_as::<_, (i64, Option<f64>)>(
            "SELECT count(*), avg(rating)::float8 FROM session_feedback \
             WHERE session_id = $1::uuid AND deleted_at IS NULL",
        )
        .bind(&session.session_id)
        .fetch_one(&state.pool)
        .await?;
        let rows = sqlx::query(
            "SELECT rating, comment, created_at::text AS created_at \
             FROM session_feedback \
             WHERE session_id = $1::uuid AND deleted_at IS NULL \
             ORDER BY created_at DESC LIMIT 100",
        )
        .bind(&session.session_id)
        .fetch_all(&state.pool)
        .await?;
        let mut comments = Vec::with_capacity(rows.len());
        for row in &rows {
            comments.push(FeedbackComment {
                rating: row.try_get("rating")?,
                comment: row.try_get("comment")?,
                created_at: row.try_get("created_at")?,
            });
        }
        return Ok(Envelope::ok(SessionFeedbackSummary {
            session_id: session.session_id.clone(),
            feedback_count: Some(aggregate.0),
            average_rating: aggregate.1,
            my_feedback: None,
            my_attendance_status: None,
            comments,
        }));
    }
    if !roles.iter().any(|role| role == "STUDENT") || !session.caller_enrolled {
        return Err(session_not_found());
    }
    let my_feedback = sqlx::query(
        "SELECT id::text AS id, rating, comment, created_at::text AS created_at \
         FROM session_feedback \
         WHERE session_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&session.session_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?
    .map(|row| -> Result<SessionFeedback, ApiError> {
        Ok(SessionFeedback {
            id: row.try_get("id")?,
            rating: row.try_get("rating")?,
            comment: row.try_get("comment")?,
            created_at: row.try_get("created_at")?,
        })
    })
    .transpose()?;
    let my_attendance_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM student_attendance \
         WHERE session_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&session.session_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    Ok(Envelope::ok(SessionFeedbackSummary {
        session_id: session.session_id.clone(),
        feedback_count: None,
        average_rating: None,
        my_feedback,
        my_attendance_status,
        comments: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(student: &str, status: &str) -> MarkAttendanceEntry {
        MarkAttendanceEntry {
            student_user_id: student.to_string(),
            status: status.to_string(),
            teacher_note: None,
            coordinator_note: None,
        }
    }

    const STUDENT_A: &str = "11111111-1111-4111-8111-111111111111";
    const STUDENT_B: &str = "22222222-2222-4222-8222-222222222222";

    #[test]
    fn mark_entries_are_allowlisted_and_deduplicated() {
        let validated = validate_mark_entries(vec![
            entry(STUDENT_A, " Present "),
            entry(STUDENT_B, "excused"),
        ])
        .unwrap();
        assert_eq!(validated[0].status, "present");
        assert_eq!(validated[1].status, "excused");
        // Empty batch, bad id, unknown status and a repeated student
        // are all plain validation errors before any database work.
        assert!(validate_mark_entries(Vec::new()).is_err());
        assert!(validate_mark_entries(vec![entry("not-a-uuid", "present")]).is_err());
        assert!(validate_mark_entries(vec![entry(STUDENT_A, "sick")]).is_err());
        assert!(
            validate_mark_entries(vec![entry(STUDENT_A, "present"), entry(STUDENT_A, "late")])
                .is_err()
        );
    }

    #[test]
    fn notes_are_tri_state_and_bounded() {
        let mut with_note = entry(STUDENT_A, "late");
        with_note.teacher_note = Some(Some("  Đến muộn 10 phút  ".to_string()));
        with_note.coordinator_note = Some(None);
        let validated = validate_mark_entries(vec![with_note]).unwrap();
        assert_eq!(
            validated[0].teacher_note,
            Some(Some("Đến muộn 10 phút".to_string()))
        );
        assert_eq!(validated[0].coordinator_note, Some(None));
        let mut long_note = entry(STUDENT_A, "present");
        long_note.teacher_note = Some(Some("x".repeat(MAX_NOTE_CHARS + 1)));
        assert!(validate_mark_entries(vec![long_note]).is_err());
        // Omitted note keeps the stored one.
        let validated = validate_mark_entries(vec![entry(STUDENT_A, "present")]).unwrap();
        assert_eq!(validated[0].teacher_note, None);
    }

    #[test]
    fn staff_scope_narrows_teacher_and_ta() {
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            staff_scope(&roles(&["SUPER_ADMIN"])),
            Some(StaffScope::Center)
        );
        assert_eq!(
            staff_scope(&roles(&["CLASS_COORDINATOR"])),
            Some(StaffScope::Center)
        );
        assert_eq!(
            staff_scope(&roles(&["TEACHER"])),
            Some(StaffScope::Assigned)
        );
        assert_eq!(staff_scope(&roles(&["TA"])), Some(StaffScope::Assigned));
        assert_eq!(staff_scope(&roles(&["STUDENT"])), None);
        assert_eq!(staff_scope(&roles(&["PARENT"])), None);
        // A manager role wins over a teaching role on the same account.
        assert_eq!(
            staff_scope(&roles(&["TEACHER", "ACADEMIC_MANAGER"])),
            Some(StaffScope::Center)
        );
    }

    #[test]
    fn feedback_gate_covers_cancelled_future_and_absent() {
        assert!(feedback_gate("scheduled", SessionTiming::Started, Some("present")).is_ok());
        assert!(feedback_gate("completed", SessionTiming::Started, None).is_ok());
        assert_eq!(
            feedback_gate("cancelled", SessionTiming::Started, Some("present"))
                .unwrap_err()
                .code,
            "SESSION_CANCELLED"
        );
        assert_eq!(
            feedback_gate("scheduled", SessionTiming::NotStarted, None)
                .unwrap_err()
                .code,
            "SESSION_NOT_STARTED"
        );
        for status in ["absent", "excused"] {
            assert_eq!(
                feedback_gate("completed", SessionTiming::Started, Some(status))
                    .unwrap_err()
                    .code,
                "FEEDBACK_NOT_ATTENDED"
            );
        }
        assert!(validate_feedback(5, Some("  Buổi học hay  ".to_string())).is_ok());
        assert!(validate_feedback(0, None).is_err());
        assert!(validate_feedback(6, None).is_err());
        assert!(validate_feedback(4, Some("x".repeat(MAX_COMMENT_CHARS + 1))).is_err());
    }

    #[test]
    fn summary_counts_every_status_and_unmarked() {
        let row = |status: Option<&str>| AttendanceEntry {
            student_user_id: STUDENT_A.to_string(),
            student_name: "Học viên".to_string(),
            student_email: "hocvien@example.com".to_string(),
            enrollment_status: "active".to_string(),
            status: status.map(str::to_string),
            checkin_source: status.map(|_| "staff".to_string()),
            teacher_note: None,
            coordinator_note: None,
            marked_by_name: None,
            marked_at: None,
            updated_at: None,
        };
        let summary = summarize(&[
            row(Some("present")),
            row(Some("present")),
            row(Some("absent")),
            row(Some("excused")),
            row(Some("late")),
            row(None),
        ]);
        assert_eq!(summary.total_students, 6);
        assert_eq!(summary.present, 2);
        assert_eq!(summary.absent, 1);
        assert_eq!(summary.excused, 1);
        assert_eq!(summary.late, 1);
        assert_eq!(summary.unmarked, 1);
    }

    #[test]
    fn checkin_assessment_derives_late_minutes_from_scheduled_start() {
        // Early and exactly-on-time check-ins are on time.
        assert_eq!(checkin_assessment(-600), ("on_time", 0));
        assert_eq!(checkin_assessment(0), ("on_time", 0));
        // Any second after the start is late, rounded up to whole
        // minutes so late never reports zero minutes.
        assert_eq!(checkin_assessment(1), ("late", 1));
        assert_eq!(checkin_assessment(60), ("late", 1));
        assert_eq!(checkin_assessment(61), ("late", 2));
        assert_eq!(checkin_assessment(10 * 60), ("late", 10));
        assert_eq!(checkin_assessment(25 * 60 + 30), ("late", 26));
    }

    #[test]
    fn actual_duration_counts_whole_taught_minutes() {
        assert_eq!(actual_duration_minutes(0), 0);
        assert_eq!(actual_duration_minutes(59), 0);
        assert_eq!(actual_duration_minutes(60), 1);
        assert_eq!(actual_duration_minutes(90 * 60 + 45), 90);
        assert_eq!(actual_duration_minutes(-30), 0);
    }

    #[test]
    fn timesheet_gate_covers_cancelled_and_double_taps() {
        use TimesheetAction::{CheckIn, CheckOut};
        use TimesheetState::{CheckedIn, CheckedOut, NotCheckedIn};
        assert!(timesheet_gate(CheckIn, "scheduled", NotCheckedIn).is_ok());
        assert!(timesheet_gate(CheckIn, "completed", NotCheckedIn).is_ok());
        assert!(timesheet_gate(CheckOut, "scheduled", CheckedIn).is_ok());
        assert_eq!(
            timesheet_gate(CheckIn, "cancelled", NotCheckedIn)
                .unwrap_err()
                .code,
            "SESSION_CANCELLED"
        );
        assert_eq!(
            timesheet_gate(CheckOut, "cancelled", CheckedIn)
                .unwrap_err()
                .code,
            "SESSION_CANCELLED"
        );
        // Double check-in stays a conflict even after check-out:
        // one session is one shift.
        for state in [CheckedIn, CheckedOut] {
            assert_eq!(
                timesheet_gate(CheckIn, "scheduled", state)
                    .unwrap_err()
                    .code,
                "TEACHER_ALREADY_CHECKED_IN"
            );
        }
        assert_eq!(
            timesheet_gate(CheckOut, "scheduled", NotCheckedIn)
                .unwrap_err()
                .code,
            "TEACHER_NOT_CHECKED_IN"
        );
        assert_eq!(
            timesheet_gate(CheckOut, "scheduled", CheckedOut)
                .unwrap_err()
                .code,
            "TEACHER_ALREADY_CHECKED_OUT"
        );
    }

    #[test]
    fn timesheet_target_is_self_or_coordinator_with_reason() {
        let request = |staff: Option<&str>, note: Option<&str>| ValidatedCheckin {
            session_id: STUDENT_A.to_string(),
            staff_user_id: staff.map(str::to_string),
            note: note.map(str::to_string),
        };
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        // Self check-in, with or without naming oneself.
        assert_eq!(
            resolve_timesheet_target(STUDENT_A, &roles(&["TEACHER"]), &request(None, None))
                .unwrap(),
            STUDENT_A
        );
        assert_eq!(
            resolve_timesheet_target(STUDENT_A, &roles(&["TA"]), &request(Some(STUDENT_A), None))
                .unwrap(),
            STUDENT_A
        );
        // A teacher naming a colleague is refused, not redirected.
        assert_eq!(
            resolve_timesheet_target(
                STUDENT_A,
                &roles(&["TEACHER"]),
                &request(Some(STUDENT_B), Some("Ghi hộ"))
            )
            .unwrap_err()
            .code,
            "PERMISSION_DENIED"
        );
        // Coordinator on behalf needs the reason.
        assert_eq!(
            resolve_timesheet_target(
                STUDENT_A,
                &roles(&["CLASS_COORDINATOR"]),
                &request(Some(STUDENT_B), None)
            )
            .unwrap_err()
            .code,
            "VALIDATION_FAILED"
        );
        assert_eq!(
            resolve_timesheet_target(
                STUDENT_A,
                &roles(&["CLASS_COORDINATOR"]),
                &request(Some(STUDENT_B), Some("Giáo viên quên điện thoại"))
            )
            .unwrap(),
            STUDENT_B
        );
        // Request shape: bad session id reads as not-found, bad
        // staff id and overlong note are validation errors.
        let raw =
            |session: &str, staff: Option<&str>, note: Option<String>| TeacherCheckinRequest {
                session_id: session.to_string(),
                staff_user_id: staff.map(str::to_string),
                note,
            };
        assert_eq!(
            validate_checkin_request(raw("not-a-uuid", None, None))
                .unwrap_err()
                .code,
            "SESSION_NOT_FOUND"
        );
        assert!(validate_checkin_request(raw(STUDENT_A, Some("nope"), None)).is_err());
        assert!(validate_checkin_request(raw(
            STUDENT_A,
            None,
            Some("x".repeat(MAX_NOTE_CHARS + 1))
        ))
        .is_err());
        let validated =
            validate_checkin_request(raw(STUDENT_A, None, Some("  Đến sớm  ".to_string())))
                .unwrap();
        assert_eq!(validated.note.as_deref(), Some("Đến sớm"));
    }
    #[test]
    fn qr_code_gate_distinguishes_live_expired_and_rotated() {
        // Live strictly before the expiry instant.
        assert!(qr_code_gate(QrCodeRotation::Current, QR_CODE_TTL_SECONDS).is_ok());
        assert!(qr_code_gate(QrCodeRotation::Current, 1).is_ok());
        assert_eq!(
            qr_code_gate(QrCodeRotation::Current, 0).unwrap_err().code,
            "ATTENDANCE_QR_EXPIRED"
        );
        assert_eq!(
            qr_code_gate(QrCodeRotation::Current, -120)
                .unwrap_err()
                .code,
            "ATTENDANCE_QR_EXPIRED"
        );
        // A rotated code reports revoked even while its original
        // expiry is still in the future, and after it too.
        assert_eq!(
            qr_code_gate(QrCodeRotation::RotatedAway, QR_CODE_TTL_SECONDS)
                .unwrap_err()
                .code,
            "ATTENDANCE_QR_REVOKED"
        );
        assert_eq!(
            qr_code_gate(QrCodeRotation::RotatedAway, -120)
                .unwrap_err()
                .code,
            "ATTENDANCE_QR_REVOKED"
        );
        // Malformed tokens answer the same invalid code as wrong
        // ones; a plausible token is trimmed and accepted for the
        // hash lookup.
        for raw in ["", "   ", &"x".repeat(129), "abc\ndef"] {
            assert_eq!(
                validate_qr_token(raw).unwrap_err().code,
                "ATTENDANCE_QR_INVALID"
            );
        }
        assert_eq!(validate_qr_token("  abc123  ").unwrap(), "abc123");
    }

    #[test]
    fn qr_status_derives_present_and_late_like_teacher_checkin() {
        assert_eq!(qr_attendance_status(-600), ("present", 0));
        assert_eq!(qr_attendance_status(0), ("present", 0));
        assert_eq!(qr_attendance_status(1), ("late", 1));
        assert_eq!(qr_attendance_status(60), ("late", 1));
        assert_eq!(qr_attendance_status(61), ("late", 2));
        assert_eq!(qr_attendance_status(15 * 60), ("late", 15));
    }

    #[test]
    fn qr_checkin_gate_never_overwrites_an_existing_record() {
        assert!(qr_checkin_gate("scheduled", None).is_ok());
        assert!(qr_checkin_gate("completed", None).is_ok());
        assert_eq!(
            qr_checkin_gate("cancelled", None).unwrap_err().code,
            "SESSION_CANCELLED"
        );
        // Second scan and staff records (including absent/excused)
        // are conflicts, never silent overwrites.
        for existing in ["present", "late", "absent", "excused"] {
            assert_eq!(
                qr_checkin_gate("scheduled", Some(existing))
                    .unwrap_err()
                    .code,
                "ATTENDANCE_ALREADY_RECORDED"
            );
        }
    }

    #[test]
    fn qr_create_scope_is_assigned_staff_or_coordinator() {
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        // Coordinator opens a code for any session of the center.
        assert!(qr_create_scope(
            &roles(&["CLASS_COORDINATOR"]),
            CallerAssignment::NotAssigned
        )
        .is_ok());
        // Teacher/TA only their assigned session.
        assert!(qr_create_scope(&roles(&["TEACHER"]), CallerAssignment::Assigned).is_ok());
        assert!(qr_create_scope(&roles(&["TA"]), CallerAssignment::Assigned).is_ok());
        assert_eq!(
            qr_create_scope(&roles(&["TEACHER"]), CallerAssignment::NotAssigned)
                .unwrap_err()
                .code,
            "SESSION_NOT_FOUND"
        );
        assert_eq!(
            qr_create_scope(&roles(&["TA"]), CallerAssignment::NotAssigned)
                .unwrap_err()
                .code,
            "SESSION_NOT_FOUND"
        );
        // Managers and students do not open codes, even assigned.
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER", "STUDENT", "PARENT"] {
            assert_eq!(
                qr_create_scope(&roles(&[role]), CallerAssignment::Assigned)
                    .unwrap_err()
                    .code,
                "SESSION_NOT_FOUND"
            );
        }
    }

    #[test]
    fn alert_scope_covers_center_assigned_and_children() {
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            alert_scope(&roles(&["SUPER_ADMIN"])),
            Some(AlertScope::Center)
        );
        assert_eq!(
            alert_scope(&roles(&["CLASS_COORDINATOR"])),
            Some(AlertScope::Center)
        );
        assert_eq!(
            alert_scope(&roles(&["TEACHER"])),
            Some(AlertScope::Assigned)
        );
        assert_eq!(alert_scope(&roles(&["TA"])), Some(AlertScope::Assigned));
        assert_eq!(alert_scope(&roles(&["PARENT"])), Some(AlertScope::Children));
        // Staff scope wins over parent scope on a dual-role account,
        // and roles outside the matrix reach nothing even if a
        // custom grant gave them attendance:read.
        assert_eq!(
            alert_scope(&roles(&["PARENT", "TEACHER"])),
            Some(AlertScope::Assigned)
        );
        assert_eq!(alert_scope(&roles(&["STUDENT"])), None);
        assert_eq!(alert_scope(&roles(&["EXAMINER"])), None);
        assert_eq!(alert_scope(&[]), None);
    }

    #[test]
    fn child_endpoints_require_the_parent_role() {
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert!(is_parent(&roles(&["PARENT"])));
        assert!(is_parent(&roles(&["TEACHER", "PARENT"])));
        // A link row without the role, and staff roles alone, do
        // not open the linked-child endpoints.
        assert!(!is_parent(&roles(&["TEACHER"])));
        assert!(!is_parent(&roles(&["SUPER_ADMIN"])));
        assert!(!is_parent(&[]));
    }

    #[test]
    fn only_absent_and_late_alert() {
        assert_eq!(alert_kind("absent"), Some("absent"));
        assert_eq!(alert_kind("late"), Some("late"));
        // Present and excused absence are history, not alerts.
        assert_eq!(alert_kind("present"), None);
        assert_eq!(alert_kind("excused"), None);
        assert_eq!(alert_kind("sick"), None);
    }

    #[test]
    fn alert_and_history_status_filters_are_allowlisted() {
        assert_eq!(validate_alert_status_filter(None).unwrap(), None);
        assert_eq!(
            validate_alert_status_filter(Some(" Late ")).unwrap(),
            Some("late")
        );
        assert!(validate_alert_status_filter(Some("excused")).is_err());
        assert!(validate_alert_status_filter(Some("present")).is_err());
        assert_eq!(validate_attendance_status_filter(None).unwrap(), None);
        assert_eq!(
            validate_attendance_status_filter(Some("EXCUSED")).unwrap(),
            Some("excused")
        );
        assert!(validate_attendance_status_filter(Some("sick")).is_err());
    }
}
