//! HTTP handlers for the live class cockpit and mini poll
//! (phase 6, issue #10, FR-COCKPIT-01/02).
//!
//! The cockpit is a computed read model, derived on read from
//! `class_sessions`, `teacher_attendance` and `student_attendance`
//! like the coordinator today board: no cockpit state is stored.
//! The one-click start is the only cockpit write besides the poll:
//! it records the teacher check-in in the existing
//! `teacher_attendance` table (the same on-time/late derivation
//! as the attendance module) and stores an optional meeting link
//! on the session. Pressing start again is idempotent: the
//! existing check-in is returned instead of a second shift or a
//! conflict, so a double tap or a page reload mid-class is safe.
//! A center manager starting a session they do not teach checks
//! in the effective teacher on their behalf (`recorded_by` names
//! the manager, and the audit row says who pressed start).
//!
//! The mini poll stores one question with 2-6 options per
//! session. It stays open for `durationSeconds` (120 by default,
//! the two minutes of FR-COCKPIT-02) and then expires; the
//! teaching staff may also close it early. At most one poll is
//! live per session: creating a new one while another is still
//! open answers `POLL_ALREADY_OPEN`, and expired polls are
//! auto-closed first so they never block the next question. A
//! student actively enrolled in the session's class votes once
//! and may change that vote while the poll is open. Result
//! counts are visible to staff immediately, and to a student only
//! after they vote or the poll closes, so early voters do not
//! herd the rest of the class. There is no WebSocket push in
//! this slice: clients poll the poll/cockpit endpoints every few
//! seconds, which the response supports with `secondsRemaining`.
//!
//! Tenant isolation mirrors the coordinator slices: the caller's
//! `center_id` scopes every row, platform accounts are refused,
//! and a session or poll outside the caller's scope answers the
//! same not-found as a missing one. RBAC matrix section 3.3:
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER`/`CLASS_COORDINATOR` act for
//! the whole center, `TEACHER`/`TA` only for sessions they teach
//! or assist, `STUDENT` only for sessions of classes they are
//! actively enrolled in (read + poll read/vote, never start or
//! poll creation). The dedicated `teacher-cockpit:*` permissions
//! keep `EXAMINER`/`PARENT` out entirely.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that use the cockpit for the whole center (RBAC matrix
/// section 3.3). The permission alone is not enough: a custom
/// role granted a `teacher-cockpit:*` permission without one of
/// the matrix roles still reaches nothing, the same precedence
/// as the coordinator slices.
pub(crate) const MANAGER_ROLES: [&str; 3] =
    ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Teaching staff roles, narrowed to their own sessions.
const STAFF_ROLES: [&str; 2] = ["TEACHER", "TA"];
/// Timezone the "today" session list resolves in. Centers have
/// no timezone column yet and the product operates in Vietnam,
/// the same constant as the coordinator today board.
const COCKPIT_TIMEZONE: &str = "Asia/Ho_Chi_Minh";
/// One day of one center for one caller; the cap only guards a
/// pathological schedule.
const MAX_TODAY_SESSIONS: i64 = 200;
/// Poll question/option caps, mirrored by the CHECK constraints
/// in migration 0037.
const MAX_QUESTION_CHARS: usize = 300;
const MAX_OPTION_CHARS: usize = 120;
const MIN_POLL_OPTIONS: usize = 2;
const MAX_POLL_OPTIONS: usize = 6;
/// The two minutes of FR-COCKPIT-02, and the accepted window
/// around it: long enough to read the question, short enough to
/// stay a pulse check inside one session.
const DEFAULT_POLL_DURATION_SECONDS: i64 = 120;
const MIN_POLL_DURATION_SECONDS: i64 = 10;
const MAX_POLL_DURATION_SECONDS: i64 = 1800;
const MAX_MEETING_URL_CHARS: usize = 500;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Quick attendance summary of one session: marked counts plus
/// the still-unmarked remainder of the active roster. Counts
/// only, no student names, so the same shape is safe for the
/// student view of the cockpit.
#[derive(Serialize, ToSchema, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct CockpitAttendanceSummary {
    pub present_count: i64,
    pub absent_count: i64,
    pub late_count: i64,
    pub excused_count: i64,
    /// Actively enrolled students with no attendance row yet.
    pub unmarked_count: i64,
}

/// One option of a mini poll with its result. `voteCount` and
/// `percent` are null while results are hidden from the caller
/// (a student who has not voted yet in a still-open poll).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MiniPollOption {
    pub id: String,
    pub label: String,
    pub sort_order: i64,
    pub vote_count: Option<i64>,
    /// Share of all votes, 0-100 with one decimal; null while
    /// results are hidden.
    pub percent: Option<f64>,
}

/// One mini poll of a class session with its options and, when
/// visible to the caller, its results.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MiniPoll {
    pub id: String,
    pub session_id: String,
    pub class_id: String,
    pub question: String,
    /// Effective status: `open` while votes are accepted,
    /// `closed` after an early close or after expiry.
    pub status: String,
    /// True when the poll closed by running out of time rather
    /// than by the teaching staff closing it early.
    pub expired: bool,
    pub duration_seconds: i64,
    pub expires_at: String,
    /// Seconds until expiry while open; 0 once closed. Clients
    /// poll with this instead of trusting their own clock.
    pub seconds_remaining: i64,
    pub closed_at: Option<String>,
    pub created_at: String,
    pub created_by_name: Option<String>,
    /// Whether vote counts are shown to this caller: always for
    /// staff, for a student only after voting or once closed.
    pub results_visible: bool,
    /// Total votes cast; null while results are hidden.
    pub total_votes: Option<i64>,
    /// The caller's own current vote, for students; null for
    /// staff and before voting.
    pub my_option_id: Option<String>,
    pub options: Vec<MiniPollOption>,
}

/// One row of the caller's today list: enough to pick the
/// session to open in the cockpit.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CockpitTodaySession {
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub course_name: String,
    pub campus_name: String,
    pub room_code: Option<String>,
    pub room_name: Option<String>,
    pub teacher_name: Option<String>,
    pub assistant_name: Option<String>,
    pub starts_at: String,
    pub ends_at: String,
    pub topic: Option<String>,
    /// Stored session status: `scheduled`, `completed` or
    /// `cancelled`.
    pub session_status: String,
    /// Derived status: `upcoming`, `in_progress`, `ended` or
    /// `cancelled`.
    pub board_status: String,
    /// How the caller relates to this session: `manager`,
    /// `teacher`, `assistant` or `student`.
    pub caller_relation: String,
    pub teacher_checked_in: bool,
    /// A mini poll is accepting votes in this session right now.
    pub has_open_poll: bool,
}

/// The caller's sessions for one day, in start order.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CockpitToday {
    /// Resolved date `YYYY-MM-DD` in `timezone`.
    pub date: String,
    pub timezone: String,
    pub sessions: Vec<CockpitTodaySession>,
}

/// The live cockpit of one session: class/session/room/meeting
/// link, teacher and assistant check-in state, roster size with
/// the quick attendance summary, and the session's latest mini
/// poll (open or most recently closed) when one exists.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct LiveCockpit {
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub course_name: String,
    pub campus_name: String,
    pub room_id: Option<String>,
    pub room_code: Option<String>,
    pub room_name: Option<String>,
    /// Online meeting link stored on the session; null for
    /// in-person sessions or until the teacher pastes one at
    /// start.
    pub meeting_url: Option<String>,
    pub teacher_id: Option<String>,
    pub teacher_name: Option<String>,
    pub assistant_id: Option<String>,
    pub assistant_name: Option<String>,
    pub starts_at: String,
    pub ends_at: String,
    pub topic: Option<String>,
    pub session_status: String,
    pub board_status: String,
    pub caller_relation: String,
    pub capacity: i64,
    /// Actively enrolled students of the class.
    pub enrolled_count: i64,
    pub attendance: CockpitAttendanceSummary,
    pub teacher_checked_in: bool,
    pub teacher_check_in_at: Option<String>,
    /// `on_time` or `late`, as derived at check-in.
    pub teacher_check_in_status: Option<String>,
    pub teacher_late_minutes: Option<i64>,
    pub assistant_checked_in: bool,
    pub assistant_check_in_at: Option<String>,
    /// Latest mini poll of the session, open or closed; null
    /// until the first poll is created.
    pub poll: Option<MiniPoll>,
}

/// Start-session request body. `meetingUrl` omitted keeps the
/// stored link, an empty string clears it, and an http(s) URL
/// replaces it.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct StartCockpitRequest {
    pub meeting_url: Option<String>,
}

/// Result of the one-click start: the refreshed cockpit plus
/// whose check-in it recorded. `alreadyStarted` is true when
/// the check-in already existed and start changed nothing but
/// (optionally) the meeting link.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct StartCockpitResult {
    pub already_started: bool,
    pub checked_in_staff_user_id: String,
    /// `teacher` or `assistant`.
    pub checked_in_staff_role: String,
    pub check_in_at: String,
    /// `on_time` or `late`.
    pub check_in_status: String,
    pub late_minutes: i64,
    pub cockpit: LiveCockpit,
}

/// Create-poll request body.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreatePollRequest {
    /// Question text, 1-300 characters after trimming.
    pub question: String,
    /// 2-6 distinct option labels, each 1-120 characters after
    /// trimming.
    pub options: Vec<String>,
    /// Open window in seconds, 10-1800; defaults to 120.
    pub duration_seconds: Option<i64>,
}

/// Vote request body: the chosen option of the poll.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VotePollRequest {
    pub option_id: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct CockpitTodayQuery {
    /// Date `YYYY-MM-DD`; defaults to today in the cockpit
    /// timezone.
    pub date: Option<String>,
}

// ---------------------------------------------------------------------
// Pure decisions
// ---------------------------------------------------------------------

/// How the caller relates to one session; drives both scope and
/// what the response may show. Manager wins over a teaching
/// assignment, teaching over enrollment, so one account holding
/// several roles gets the widest legitimate view.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallerRelation {
    Manager,
    Teacher,
    Assistant,
    Student,
    None,
}

impl CallerRelation {
    fn as_str(self) -> &'static str {
        match self {
            CallerRelation::Manager => "manager",
            CallerRelation::Teacher => "teacher",
            CallerRelation::Assistant => "assistant",
            CallerRelation::Student => "student",
            CallerRelation::None => "none",
        }
    }

    /// Staff relations see poll results immediately and may run
    /// the session (start, create/close polls).
    fn is_staff(self) -> bool {
        matches!(
            self,
            CallerRelation::Manager | CallerRelation::Teacher | CallerRelation::Assistant
        )
    }
}

/// Whether the caller holds any of the given matrix roles.
pub(crate) fn has_role(roles: &[String], allowed: &[&str]) -> bool {
    roles.iter().any(|role| allowed.contains(&role.as_str()))
}

/// Caller relation to one session from their roles, the
/// effective teacher/assistant assignment and their active
/// enrollment. A teaching assignment only counts with a
/// TEACHER/TA role and enrollment only with STUDENT, so a
/// custom permission grant alone never widens scope.
fn caller_relation(
    roles: &[String],
    caller_id: &str,
    teacher_id: Option<&str>,
    assistant_id: Option<&str>,
    enrolled: Enrollment,
) -> CallerRelation {
    if has_role(roles, &MANAGER_ROLES) {
        return CallerRelation::Manager;
    }
    if has_role(roles, &STAFF_ROLES) {
        if teacher_id == Some(caller_id) {
            return CallerRelation::Teacher;
        }
        if assistant_id == Some(caller_id) {
            return CallerRelation::Assistant;
        }
    }
    if enrolled == Enrollment::Active && has_role(roles, &["STUDENT"]) {
        return CallerRelation::Student;
    }
    CallerRelation::None
}

/// Whether the caller is actively enrolled in the session's
/// class, as a two-variant enum instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Enrollment {
    Active,
    NotEnrolled,
}

/// Derived board status of one session, the same rule as the
/// coordinator today board.
fn board_status(
    session_status: &str,
    seconds_since_start: i64,
    seconds_until_end: i64,
) -> &'static str {
    match session_status {
        "cancelled" => "cancelled",
        "completed" => "ended",
        _ if seconds_since_start < 0 => "upcoming",
        _ if seconds_until_end > 0 => "in_progress",
        _ => "ended",
    }
}

/// On-time/late assessment at check-in, the same derivation as
/// the attendance module: at or before the scheduled start is
/// on time, afterwards late with minutes rounded up.
fn checkin_assessment(seconds_after_start: i64) -> (&'static str, i64) {
    if seconds_after_start <= 0 {
        ("on_time", 0)
    } else {
        ("late", (seconds_after_start + 59) / 60)
    }
}

/// What a start press does about the target staff member's
/// existing timesheet row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StartDecision {
    /// No row yet: record the check-in now.
    CheckIn,
    /// Row exists and is still open: idempotent repeat press.
    AlreadyStarted,
    /// Row exists and was checked out: the shift is over.
    AlreadyCheckedOut,
}

/// Existing timesheet state for the start target.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TimesheetState {
    NotCheckedIn,
    CheckedIn,
    CheckedOut,
}

fn start_decision(state: TimesheetState) -> StartDecision {
    match state {
        TimesheetState::NotCheckedIn => StartDecision::CheckIn,
        TimesheetState::CheckedIn => StartDecision::AlreadyStarted,
        TimesheetState::CheckedOut => StartDecision::AlreadyCheckedOut,
    }
}

/// Effective poll state from the stored status and the clock: a
/// stored-open poll past its expiry is closed by expiry, and
/// only a stored-open poll inside its window accepts votes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PollState {
    Open,
    ClosedEarly,
    Expired,
}

impl PollState {
    fn status_str(self) -> &'static str {
        match self {
            PollState::Open => "open",
            PollState::ClosedEarly | PollState::Expired => "closed",
        }
    }
}

fn poll_state(stored_status: &str, seconds_remaining: i64) -> PollState {
    if stored_status != "open" {
        PollState::ClosedEarly
    } else if seconds_remaining > 0 {
        PollState::Open
    } else {
        PollState::Expired
    }
}

/// Whether poll result counts are shown to this caller: staff
/// always, a student only after voting or once the poll is no
/// longer open.
fn results_visible(relation: CallerRelation, state: PollState, my_vote: MyVote) -> bool {
    relation.is_staff() || state != PollState::Open || my_vote == MyVote::Cast
}

/// Whether the caller has a vote in the poll.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MyVote {
    Cast,
    NotCast,
}

/// One option's share of all votes, percent with one decimal;
/// zero votes is 0.0 rather than a division by zero.
fn vote_percent(vote_count: i64, total_votes: i64) -> f64 {
    if total_votes <= 0 {
        return 0.0;
    }
    // Integer tenths of a percent, rounded half up, so the
    // result never depends on float cast precision.
    let tenths = (vote_count * 1000 + total_votes / 2) / total_votes;
    f64::from(i32::try_from(tenths).unwrap_or(1000)) / 10.0
}

/// One validated poll ready to store.
struct ValidatedPoll {
    question: String,
    options: Vec<String>,
    duration_seconds: i64,
}

fn validate_poll(
    question: &str,
    options: &[String],
    duration_seconds: Option<i64>,
) -> Result<ValidatedPoll, ApiError> {
    let question = question.trim();
    if question.is_empty() || question.chars().count() > MAX_QUESTION_CHARS {
        return Err(ApiError::validation(
            "question must be between 1 and 300 characters.",
        ));
    }
    if options.len() < MIN_POLL_OPTIONS || options.len() > MAX_POLL_OPTIONS {
        return Err(ApiError::validation(
            "options must contain between 2 and 6 labels.",
        ));
    }
    let mut labels: Vec<String> = Vec::with_capacity(options.len());
    for option in options {
        let label = option.trim();
        if label.is_empty() || label.chars().count() > MAX_OPTION_CHARS {
            return Err(ApiError::validation(
                "each option label must be between 1 and 120 characters.",
            ));
        }
        if labels
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(label))
        {
            return Err(ApiError::validation("option labels must be distinct."));
        }
        labels.push(label.to_string());
    }
    let duration_seconds = duration_seconds.unwrap_or(DEFAULT_POLL_DURATION_SECONDS);
    if !(MIN_POLL_DURATION_SECONDS..=MAX_POLL_DURATION_SECONDS).contains(&duration_seconds) {
        return Err(ApiError::validation(
            "durationSeconds must be between 10 and 1800.",
        ));
    }
    Ok(ValidatedPoll {
        question: question.to_string(),
        options: labels,
        duration_seconds,
    })
}

/// Meeting-link update carried by a start request.
#[derive(Clone, PartialEq, Eq, Debug)]
enum MeetingUrlUpdate {
    Keep,
    Clear,
    Set(String),
}

fn validate_meeting_url(raw: Option<&str>) -> Result<MeetingUrlUpdate, ApiError> {
    let Some(value) = raw else {
        return Ok(MeetingUrlUpdate::Keep);
    };
    let value = value.trim();
    if value.is_empty() {
        return Ok(MeetingUrlUpdate::Clear);
    }
    let valid = (value.starts_with("https://") || value.starts_with("http://"))
        && value.chars().count() <= MAX_MEETING_URL_CHARS
        && !value.chars().any(char::is_whitespace);
    if !valid {
        return Err(ApiError::validation(
            "meetingUrl must be an http(s) URL of at most 500 characters.",
        ));
    }
    Ok(MeetingUrlUpdate::Set(value.to_string()))
}

/// Validates an optional `YYYY-MM-DD` date, including real
/// calendar days, and returns it normalized. The date reaches
/// SQL as a bound parameter cast to `date`, so this check keeps
/// a malformed value a plain validation error.
fn validate_date(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.trim();
    let invalid = || ApiError::validation("date must be a valid YYYY-MM-DD date.");
    let mut parts = value.split('-');
    let (Some(year), Some(month), Some(day), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(invalid());
    };
    if year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return Err(invalid());
    }
    let year: i64 = year.parse().map_err(|_| invalid())?;
    let month: u32 = month.parse().map_err(|_| invalid())?;
    let day: u32 = day.parse().map_err(|_| invalid())?;
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return Err(invalid()),
    };
    if day == 0 || day > days_in_month {
        return Err(invalid());
    }
    Ok(Some(format!("{year:04}-{month:02}-{day:02}")))
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

pub(crate) fn require_center(caller: &Authorized) -> Result<String, ApiError> {
    caller.center_id().map(str::to_string).ok_or_else(|| {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "PERMISSION_DENIED",
            "You do not have permission to perform this action.",
        )
    })
}

pub(crate) fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

pub(crate) fn session_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SESSION_NOT_FOUND",
        "Class session not found.",
    )
}

fn poll_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "POLL_NOT_FOUND",
        "Mini poll not found.",
    )
}

pub(crate) async fn caller_roles(
    state: &AppState,
    caller: &Authorized,
) -> Result<Vec<String>, ApiError> {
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

/// Requires the given cockpit permission, a center scope and a
/// cockpit matrix role; returns the caller, their center id and
/// their role codes (the scope checks use them again).
async fn require_cockpit(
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

pub(crate) async fn audit_tx(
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

/// Session fields every cockpit endpoint scopes on, loaded once
/// per request. `enrolled` is the caller's own active enrollment
/// in the session's class.
struct SessionScope {
    class_id: String,
    teacher_id: Option<String>,
    assistant_id: Option<String>,
    relation: CallerRelation,
}

/// Loads one live session of the center and resolves the
/// caller's relation to it. A missing or other-center session
/// answers `SESSION_NOT_FOUND`; callers then decide which
/// relations their endpoint accepts, answering the same
/// not-found for relations outside it so existence never leaks.
async fn load_session_scope(
    state: &AppState,
    center_id: &str,
    session_id: &str,
    caller: &Authorized,
    roles: &[String],
) -> Result<SessionScope, ApiError> {
    if uuid::Uuid::parse_str(session_id).is_err() {
        return Err(session_not_found());
    }
    let row = sqlx::query(
        "SELECT s.class_id::text AS class_id, \
             COALESCE(s.teacher_id, c.teacher_id)::text AS teacher_id, \
             COALESCE(s.assistant_id, c.assistant_id)::text AS assistant_id, \
             EXISTS ( \
                 SELECT 1 FROM enrollments e \
                 WHERE e.class_id = s.class_id \
                   AND e.student_id = $3::uuid \
                   AND e.status = 'active' AND e.deleted_at IS NULL \
             ) AS enrolled \
         FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL AND c.deleted_at IS NULL",
    )
    .bind(session_id)
    .bind(center_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(session_not_found());
    };
    let teacher_id: Option<String> = row.try_get("teacher_id")?;
    let assistant_id: Option<String> = row.try_get("assistant_id")?;
    let enrolled = if row.try_get::<bool, _>("enrolled")? {
        Enrollment::Active
    } else {
        Enrollment::NotEnrolled
    };
    let relation = caller_relation(
        roles,
        caller.user_id(),
        teacher_id.as_deref(),
        assistant_id.as_deref(),
        enrolled,
    );
    Ok(SessionScope {
        class_id: row.try_get("class_id")?,
        teacher_id,
        assistant_id,
        relation,
    })
}

/// Poll fields the poll endpoints scope on, resolved through
/// the poll's session exactly like the cockpit itself.
struct PollScope {
    relation: CallerRelation,
}

async fn load_poll_scope(
    state: &AppState,
    center_id: &str,
    poll_id: &str,
    caller: &Authorized,
    roles: &[String],
) -> Result<PollScope, ApiError> {
    if uuid::Uuid::parse_str(poll_id).is_err() {
        return Err(poll_not_found());
    }
    let session_id: Option<String> = sqlx::query_scalar(
        "SELECT session_id::text FROM session_polls \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(poll_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(session_id) = session_id else {
        return Err(poll_not_found());
    };
    // The session scope load answers SESSION_NOT_FOUND for a
    // session deleted after the poll; from the poll endpoints
    // that is the same not-found family, remapped so clients see
    // the poll code they asked about.
    let scope = load_session_scope(state, center_id, &session_id, caller, roles)
        .await
        .map_err(|error| {
            if error.code == "SESSION_NOT_FOUND" {
                poll_not_found()
            } else {
                error
            }
        })?;
    Ok(PollScope {
        relation: scope.relation,
    })
}

/// Loads one poll with its options, vote counts and the
/// caller's own vote, applying the result-visibility rule for
/// the caller's relation. The caller must already be scoped.
async fn load_poll(
    state: &AppState,
    center_id: &str,
    poll_id: &str,
    caller_id: &str,
    relation: CallerRelation,
) -> Result<MiniPoll, ApiError> {
    let row = sqlx::query(
        "SELECT p.id::text AS id, p.session_id::text AS session_id, \
             p.class_id::text AS class_id, p.question, p.status, \
             p.duration_seconds::bigint AS duration_seconds, \
             p.expires_at::text AS expires_at, \
             floor(extract(epoch FROM (p.expires_at - now())))::bigint \
                 AS seconds_remaining, \
             p.closed_at::text AS closed_at, \
             p.created_at::text AS created_at, \
             creator.full_name AS created_by_name, \
             mine.option_id::text AS my_option_id \
         FROM session_polls p \
         LEFT JOIN users creator ON creator.id = p.created_by \
         LEFT JOIN session_poll_votes mine \
             ON mine.poll_id = p.id AND mine.student_id = $3::uuid \
             AND mine.deleted_at IS NULL \
         WHERE p.id = $1::uuid AND p.center_id = $2::uuid \
           AND p.deleted_at IS NULL",
    )
    .bind(poll_id)
    .bind(center_id)
    .bind(caller_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(poll_not_found());
    };
    let stored_status: String = row.try_get("status")?;
    let seconds_remaining: i64 = row.try_get("seconds_remaining")?;
    let state_of_poll = poll_state(&stored_status, seconds_remaining);
    let my_option_id: Option<String> = row.try_get("my_option_id")?;
    let my_vote = if my_option_id.is_some() {
        MyVote::Cast
    } else {
        MyVote::NotCast
    };
    let visible = results_visible(relation, state_of_poll, my_vote);
    let option_rows = sqlx::query(
        "SELECT o.id::text AS id, o.label, \
             o.sort_order::bigint AS sort_order, \
             count(v.id)::bigint AS vote_count \
         FROM session_poll_options o \
         LEFT JOIN session_poll_votes v \
             ON v.option_id = o.id AND v.deleted_at IS NULL \
         WHERE o.poll_id = $1::uuid AND o.center_id = $2::uuid \
           AND o.deleted_at IS NULL \
         GROUP BY o.id, o.label, o.sort_order \
         ORDER BY o.sort_order",
    )
    .bind(poll_id)
    .bind(center_id)
    .fetch_all(&state.pool)
    .await?;
    let total_votes: i64 = option_rows
        .iter()
        .map(|option| option.try_get::<i64, _>("vote_count").unwrap_or(0))
        .sum();
    let mut options = Vec::with_capacity(option_rows.len());
    for option in &option_rows {
        let vote_count: i64 = option.try_get("vote_count")?;
        options.push(MiniPollOption {
            id: option.try_get("id")?,
            label: option.try_get("label")?,
            sort_order: option.try_get("sort_order")?,
            vote_count: visible.then_some(vote_count),
            percent: visible.then(|| vote_percent(vote_count, total_votes)),
        });
    }
    Ok(MiniPoll {
        id: row.try_get("id")?,
        session_id: row.try_get("session_id")?,
        class_id: row.try_get("class_id")?,
        question: row.try_get("question")?,
        status: state_of_poll.status_str().to_string(),
        expired: state_of_poll == PollState::Expired,
        duration_seconds: row.try_get("duration_seconds")?,
        expires_at: row.try_get("expires_at")?,
        seconds_remaining: if state_of_poll == PollState::Open {
            seconds_remaining.max(0)
        } else {
            0
        },
        closed_at: row.try_get("closed_at")?,
        created_at: row.try_get("created_at")?,
        created_by_name: row.try_get("created_by_name")?,
        results_visible: visible,
        total_votes: visible.then_some(total_votes),
        my_option_id,
        options,
    })
}

/// Loads the full cockpit read model of one session the caller
/// is already scoped to, including its latest poll.
async fn load_cockpit(
    state: &AppState,
    center_id: &str,
    session_id: &str,
    caller_id: &str,
    relation: CallerRelation,
) -> Result<LiveCockpit, ApiError> {
    let row = sqlx::query(
        "SELECT s.class_id::text AS class_id, \
             c.code AS class_code, c.name AS class_name, \
             co.name AS course_name, ca.name AS campus_name, \
             s.room_id::text AS room_id, r.code AS room_code, \
             r.name AS room_name, s.meeting_url, \
             COALESCE(s.teacher_id, c.teacher_id)::text AS teacher_id, \
             t.full_name AS teacher_name, \
             COALESCE(s.assistant_id, c.assistant_id)::text AS assistant_id, \
             a.full_name AS assistant_name, \
             s.starts_at::text AS starts_at, \
             s.ends_at::text AS ends_at, s.topic, \
             s.status AS session_status, \
             floor(extract(epoch FROM (now() - s.starts_at)))::bigint \
                 AS seconds_since_start, \
             floor(extract(epoch FROM (s.ends_at - now())))::bigint \
                 AS seconds_until_end, \
             c.capacity::bigint AS capacity, \
             (SELECT count(*) FROM enrollments e \
              WHERE e.class_id = s.class_id AND e.status = 'active' \
                AND e.deleted_at IS NULL)::bigint AS enrolled_count, \
             att.present_count, att.absent_count, \
             att.late_count, att.excused_count, \
             ta.check_in_at::text AS teacher_check_in_at, \
             ta.status AS teacher_check_in_status, \
             ta.late_minutes::bigint AS teacher_late_minutes, \
             aa.check_in_at::text AS assistant_check_in_at, \
             (SELECT p.id::text FROM session_polls p \
              WHERE p.session_id = s.id AND p.deleted_at IS NULL \
              ORDER BY p.created_at DESC, p.id DESC \
              LIMIT 1) AS latest_poll_id \
         FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id \
         JOIN courses co ON co.id = c.course_id \
         JOIN campuses ca ON ca.id = c.campus_id \
         LEFT JOIN rooms r ON r.id = s.room_id \
         LEFT JOIN users t ON t.id = COALESCE(s.teacher_id, c.teacher_id) \
         LEFT JOIN users a ON a.id = COALESCE(s.assistant_id, c.assistant_id) \
         LEFT JOIN teacher_attendance ta \
             ON ta.session_id = s.id AND ta.deleted_at IS NULL \
             AND ta.staff_role = 'teacher' \
             AND ta.staff_user_id = COALESCE(s.teacher_id, c.teacher_id) \
         LEFT JOIN teacher_attendance aa \
             ON aa.session_id = s.id AND aa.deleted_at IS NULL \
             AND aa.staff_role = 'assistant' \
             AND aa.staff_user_id = COALESCE(s.assistant_id, c.assistant_id) \
         LEFT JOIN LATERAL ( \
             SELECT \
                 count(*) FILTER (WHERE sa.status IN ('present', 'made_up')) AS present_count, \
                 count(*) FILTER (WHERE sa.status = 'absent') AS absent_count, \
                 count(*) FILTER (WHERE sa.status = 'late') AS late_count, \
                 count(*) FILTER (WHERE sa.status = 'excused') AS excused_count \
             FROM student_attendance sa \
             WHERE sa.session_id = s.id AND sa.deleted_at IS NULL \
         ) att ON true \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL AND c.deleted_at IS NULL",
    )
    .bind(session_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(session_not_found());
    };
    let session_status: String = row.try_get("session_status")?;
    let teacher_id: Option<String> = row.try_get("teacher_id")?;
    let assistant_id: Option<String> = row.try_get("assistant_id")?;
    let teacher_check_in_at: Option<String> = row.try_get("teacher_check_in_at")?;
    let mut assistant_check_in_at: Option<String> = row.try_get("assistant_check_in_at")?;
    // One account holding both assignments checks in once, as
    // teacher; mirror that check-in onto the assistant side,
    // the same rule as the coordinator today board.
    if assistant_check_in_at.is_none() && assistant_id.is_some() && assistant_id == teacher_id {
        assistant_check_in_at.clone_from(&teacher_check_in_at);
    }
    let enrolled_count: i64 = row.try_get("enrolled_count")?;
    let present_count: i64 = row.try_get("present_count")?;
    let absent_count: i64 = row.try_get("absent_count")?;
    let late_count: i64 = row.try_get("late_count")?;
    let excused_count: i64 = row.try_get("excused_count")?;
    let marked = present_count + absent_count + late_count + excused_count;
    let latest_poll_id: Option<String> = row.try_get("latest_poll_id")?;
    let poll = match latest_poll_id {
        Some(poll_id) => Some(load_poll(state, center_id, &poll_id, caller_id, relation).await?),
        None => None,
    };
    Ok(LiveCockpit {
        session_id: session_id.to_string(),
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        course_name: row.try_get("course_name")?,
        campus_name: row.try_get("campus_name")?,
        room_id: row.try_get("room_id")?,
        room_code: row.try_get("room_code")?,
        room_name: row.try_get("room_name")?,
        meeting_url: row.try_get("meeting_url")?,
        teacher_id,
        teacher_name: row.try_get("teacher_name")?,
        assistant_id,
        assistant_name: row.try_get("assistant_name")?,
        starts_at: row.try_get("starts_at")?,
        ends_at: row.try_get("ends_at")?,
        topic: row.try_get("topic")?,
        board_status: board_status(
            &session_status,
            row.try_get("seconds_since_start")?,
            row.try_get("seconds_until_end")?,
        )
        .to_string(),
        session_status,
        caller_relation: relation.as_str().to_string(),
        capacity: row.try_get("capacity")?,
        enrolled_count,
        attendance: CockpitAttendanceSummary {
            present_count,
            absent_count,
            late_count,
            excused_count,
            unmarked_count: (enrolled_count - marked).max(0),
        },
        teacher_checked_in: teacher_check_in_at.is_some(),
        teacher_check_in_at,
        teacher_check_in_status: row.try_get("teacher_check_in_status")?,
        teacher_late_minutes: row.try_get("teacher_late_minutes")?,
        assistant_checked_in: assistant_check_in_at.is_some(),
        assistant_check_in_at,
        poll,
    })
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/teacher/cockpit/today` — the caller's sessions
/// for one day, to pick the one to open in the cockpit.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/cockpit/today",
    tag = "teacher",
    description = "Sessions starting on one day (optional date YYYY-MM-DD, default today in Asia/Ho_Chi_Minh) that the caller may open in the live cockpit (FR-COCKPIT-01), in start order: center managers see the whole center, TEACHER/TA sessions they teach or assist, STUDENT sessions of classes they are actively enrolled in. Each row carries class/course/campus/room, effective teacher/assistant, derived board status, the caller's relation, teacher check-in state and whether a mini poll is currently accepting votes. Requires permission teacher-cockpit:read.",
    params(CockpitTodayQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Today sessions for the cockpit", body = Envelope<CockpitToday>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cockpit_today(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CockpitTodayQuery>,
) -> Result<Json<Envelope<CockpitToday>>, ApiError> {
    let (caller, center_id, roles) = require_cockpit(
        &state,
        &headers,
        "teacher-cockpit:read",
        &[
            "SUPER_ADMIN",
            "ACADEMIC_MANAGER",
            "CLASS_COORDINATOR",
            "TEACHER",
            "TA",
            "STUDENT",
        ],
    )
    .await?;
    let date = validate_date(query.date.as_deref())?;
    let manager = has_role(&roles, &MANAGER_ROLES);
    let staff = has_role(&roles, &STAFF_ROLES);
    let student = has_role(&roles, &["STUDENT"]);
    let rows = sqlx::query(
        "WITH board_day AS ( \
             SELECT COALESCE($2::date, (now() AT TIME ZONE $3)::date) AS day \
         ) \
         SELECT (SELECT day::text FROM board_day) AS board_date, \
             s.id::text AS session_id, s.class_id::text AS class_id, \
             c.code AS class_code, c.name AS class_name, \
             co.name AS course_name, ca.name AS campus_name, \
             r.code AS room_code, r.name AS room_name, \
             COALESCE(s.teacher_id, c.teacher_id)::text AS teacher_id, \
             t.full_name AS teacher_name, \
             COALESCE(s.assistant_id, c.assistant_id)::text AS assistant_id, \
             a.full_name AS assistant_name, \
             s.starts_at::text AS starts_at, \
             s.ends_at::text AS ends_at, s.topic, \
             s.status AS session_status, \
             floor(extract(epoch FROM (now() - s.starts_at)))::bigint \
                 AS seconds_since_start, \
             floor(extract(epoch FROM (s.ends_at - now())))::bigint \
                 AS seconds_until_end, \
             EXISTS ( \
                 SELECT 1 FROM teacher_attendance ta \
                 WHERE ta.session_id = s.id AND ta.deleted_at IS NULL \
                   AND ta.staff_role = 'teacher' \
                   AND ta.staff_user_id = COALESCE(s.teacher_id, c.teacher_id) \
             ) AS teacher_checked_in, \
             EXISTS ( \
                 SELECT 1 FROM session_polls p \
                 WHERE p.session_id = s.id AND p.deleted_at IS NULL \
                   AND p.status = 'open' AND p.expires_at > now() \
             ) AS has_open_poll, \
             EXISTS ( \
                 SELECT 1 FROM enrollments e \
                 WHERE e.class_id = s.class_id \
                   AND e.student_id = $4::uuid \
                   AND e.status = 'active' AND e.deleted_at IS NULL \
             ) AS enrolled \
         FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id \
         JOIN courses co ON co.id = c.course_id \
         JOIN campuses ca ON ca.id = c.campus_id \
         LEFT JOIN rooms r ON r.id = s.room_id \
         LEFT JOIN users t ON t.id = COALESCE(s.teacher_id, c.teacher_id) \
         LEFT JOIN users a ON a.id = COALESCE(s.assistant_id, c.assistant_id) \
         WHERE s.center_id = $1::uuid \
           AND s.deleted_at IS NULL AND c.deleted_at IS NULL \
           AND s.starts_at >= ((SELECT day FROM board_day)::timestamp \
               AT TIME ZONE $3) \
           AND s.starts_at < (((SELECT day FROM board_day) + 1)::timestamp \
               AT TIME ZONE $3) \
           AND ($5 OR ($6 AND (COALESCE(s.teacher_id, c.teacher_id) = $4::uuid \
                 OR COALESCE(s.assistant_id, c.assistant_id) = $4::uuid)) \
                OR ($7 AND EXISTS ( \
                 SELECT 1 FROM enrollments e \
                 WHERE e.class_id = s.class_id \
                   AND e.student_id = $4::uuid \
                   AND e.status = 'active' AND e.deleted_at IS NULL))) \
         ORDER BY s.starts_at, c.code \
         LIMIT $8",
    )
    .bind(&center_id)
    .bind(&date)
    .bind(COCKPIT_TIMEZONE)
    .bind(caller.user_id())
    .bind(manager)
    .bind(staff)
    .bind(student)
    .bind(MAX_TODAY_SESSIONS)
    .fetch_all(&state.pool)
    .await?;
    let mut resolved_date = date.clone();
    let mut sessions = Vec::with_capacity(rows.len());
    for row in &rows {
        resolved_date = Some(row.try_get::<String, _>("board_date")?);
        let session_status: String = row.try_get("session_status")?;
        let teacher_id: Option<String> = row.try_get("teacher_id")?;
        let assistant_id: Option<String> = row.try_get("assistant_id")?;
        let enrolled = if row.try_get::<bool, _>("enrolled")? {
            Enrollment::Active
        } else {
            Enrollment::NotEnrolled
        };
        let relation = caller_relation(
            &roles,
            caller.user_id(),
            teacher_id.as_deref(),
            assistant_id.as_deref(),
            enrolled,
        );
        sessions.push(CockpitTodaySession {
            session_id: row.try_get("session_id")?,
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            course_name: row.try_get("course_name")?,
            campus_name: row.try_get("campus_name")?,
            room_code: row.try_get("room_code")?,
            room_name: row.try_get("room_name")?,
            teacher_name: row.try_get("teacher_name")?,
            assistant_name: row.try_get("assistant_name")?,
            starts_at: row.try_get("starts_at")?,
            ends_at: row.try_get("ends_at")?,
            topic: row.try_get("topic")?,
            board_status: board_status(
                &session_status,
                row.try_get("seconds_since_start")?,
                row.try_get("seconds_until_end")?,
            )
            .to_string(),
            session_status,
            caller_relation: relation.as_str().to_string(),
            teacher_checked_in: row.try_get("teacher_checked_in")?,
            has_open_poll: row.try_get("has_open_poll")?,
        });
    }
    let date = match resolved_date {
        Some(date) => date,
        None => {
            sqlx::query_scalar::<_, String>("SELECT (now() AT TIME ZONE $1)::date::text")
                .bind(COCKPIT_TIMEZONE)
                .fetch_one(&state.pool)
                .await?
        }
    };
    Ok(Envelope::ok(CockpitToday {
        date,
        timezone: COCKPIT_TIMEZONE.to_string(),
        sessions,
    }))
}

/// `GET /api/v1/teacher/cockpit/{sessionId}` — the live cockpit
/// of one session.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/cockpit/{sessionId}",
    tag = "teacher",
    description = "Live class cockpit of one session (FR-COCKPIT-01): class/course/campus/room and stored meeting link, effective teacher/assistant with their check-in state, capacity and actively enrolled count, quick attendance summary counts (present including made_up, absent, late, excused, unmarked; counts only, no student names), derived board status, the caller's relation, and the session's latest mini poll with results under the visibility rule (staff always, a student only after voting or once the poll closes). Center managers read the whole center, TEACHER/TA only sessions they teach or assist, STUDENT only sessions of classes they are actively enrolled in; anything outside that scope answers SESSION_NOT_FOUND. Requires permission teacher-cockpit:read.",
    params(("sessionId" = String, Path, description = "Class session id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Live cockpit of the session", body = Envelope<LiveCockpit>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_cockpit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Json<Envelope<LiveCockpit>>, ApiError> {
    let (caller, center_id, roles) = require_cockpit(
        &state,
        &headers,
        "teacher-cockpit:read",
        &[
            "SUPER_ADMIN",
            "ACADEMIC_MANAGER",
            "CLASS_COORDINATOR",
            "TEACHER",
            "TA",
            "STUDENT",
        ],
    )
    .await?;
    let session_id = session_id.trim();
    let scope = load_session_scope(&state, &center_id, session_id, &caller, &roles).await?;
    if scope.relation == CallerRelation::None {
        return Err(session_not_found());
    }
    let cockpit = load_cockpit(
        &state,
        &center_id,
        session_id,
        caller.user_id(),
        scope.relation,
    )
    .await?;
    Ok(Envelope::ok(cockpit))
}

/// `POST /api/v1/teacher/cockpit/{sessionId}/start` — one-click
/// session start with automatic teacher check-in.
#[utoipa::path(
    post,
    path = "/api/v1/teacher/cockpit/{sessionId}/start",
    tag = "teacher",
    description = "One-click start of one session from the live cockpit (FR-COCKPIT-01): records the teacher check-in in teacher_attendance with the usual on_time/late derivation and returns the refreshed cockpit with room and meeting link. TEACHER/TA start sessions they teach or assist and check themselves in; a center manager starting a session they do not teach checks in the effective teacher on their behalf (recorded_by and the audit row name the manager). Pressing start again is idempotent (alreadyStarted true, the existing check-in returned, no second shift); a checked-out shift answers TEACHER_ALREADY_CHECKED_OUT, a cancelled session SESSION_CANCELLED, a completed session or a session with no teacher assigned INVALID_STATE_TRANSITION. Optional meetingUrl: omitted keeps the stored link, empty clears it, an http(s) URL of at most 500 characters replaces it. A session outside the caller's scope answers SESSION_NOT_FOUND. Requires permission teacher-cockpit:start (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR whole center, TEACHER/TA own sessions).",
    params(("sessionId" = String, Path, description = "Class session id")),
    request_body = StartCockpitRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Started session with the recorded check-in", body = Envelope<StartCockpitResult>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn start_cockpit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(body): Json<StartCockpitRequest>,
) -> Result<Json<Envelope<StartCockpitResult>>, ApiError> {
    let (caller, center_id, roles) = require_cockpit(
        &state,
        &headers,
        "teacher-cockpit:start",
        &[
            "SUPER_ADMIN",
            "ACADEMIC_MANAGER",
            "CLASS_COORDINATOR",
            "TEACHER",
            "TA",
        ],
    )
    .await?;
    let meeting_url = validate_meeting_url(body.meeting_url.as_deref())?;
    let session_id = session_id.trim();
    let scope = load_session_scope(&state, &center_id, session_id, &caller, &roles).await?;
    if !scope.relation.is_staff() {
        return Err(session_not_found());
    }
    // Whose shift this start records: the caller when they teach
    // or assist the session, else (manager on behalf) the
    // effective teacher.
    let (target_id, target_role) = if scope.teacher_id.as_deref() == Some(caller.user_id()) {
        (caller.user_id().to_string(), "teacher")
    } else if scope.assistant_id.as_deref() == Some(caller.user_id()) {
        (caller.user_id().to_string(), "assistant")
    } else if let Some(teacher_id) = &scope.teacher_id {
        (teacher_id.clone(), "teacher")
    } else {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Session has no teacher assigned to check in.",
        ));
    };

    let mut tx = state.pool.begin().await?;
    // Serialize starts of the same shift, the same advisory lock
    // key the attendance check-in uses, so a cockpit start and a
    // timesheet check-in cannot race into two rows.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("lms-teacher-timesheet:{session_id}:{target_id}"))
        .execute(&mut *tx)
        .await?;
    // Re-read the session under the lock: it may have been
    // cancelled or reassigned after the scope load above. The
    // server clock is the only clock.
    let live = sqlx::query(
        "SELECT s.status, s.class_id::text AS class_id, \
             floor(extract(epoch FROM (now() - s.starts_at)))::bigint \
                 AS seconds_after_start \
         FROM class_sessions s \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL \
         FOR UPDATE OF s",
    )
    .bind(session_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(live) = live else {
        return Err(session_not_found());
    };
    let live_status: String = live.try_get("status")?;
    let class_id: String = live.try_get("class_id")?;
    let seconds_after_start: i64 = live.try_get("seconds_after_start")?;
    if live_status == "cancelled" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "SESSION_CANCELLED",
            "Class session has been cancelled.",
        ));
    }
    if live_status == "completed" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Session is already completed.",
        ));
    }
    let existing = sqlx::query(
        "SELECT id::text AS id, staff_role, status, \
             check_in_at::text AS check_in_at, \
             late_minutes::bigint AS late_minutes, \
             check_out_at IS NOT NULL AS checked_out \
         FROM teacher_attendance \
         WHERE session_id = $1::uuid AND staff_user_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(session_id)
    .bind(&target_id)
    .fetch_optional(&mut *tx)
    .await?;
    let timesheet_state = match &existing {
        None => TimesheetState::NotCheckedIn,
        Some(row) if row.try_get::<bool, _>("checked_out")? => TimesheetState::CheckedOut,
        Some(_) => TimesheetState::CheckedIn,
    };
    let (already_started, record_id, check_in_at, check_in_status, late_minutes, staff_role) =
        match start_decision(timesheet_state) {
            StartDecision::AlreadyCheckedOut => {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "TEACHER_ALREADY_CHECKED_OUT",
                    "Teacher has already checked out of this session.",
                ));
            }
            StartDecision::AlreadyStarted => {
                let row = existing.expect("checked-in row exists");
                (
                    true,
                    row.try_get::<String, _>("id")?,
                    row.try_get::<String, _>("check_in_at")?,
                    row.try_get::<String, _>("status")?,
                    row.try_get::<i64, _>("late_minutes")?,
                    row.try_get::<String, _>("staff_role")?,
                )
            }
            StartDecision::CheckIn => {
                let (status, late_minutes) = checkin_assessment(seconds_after_start);
                let row = sqlx::query(
                    "INSERT INTO teacher_attendance ( \
                         center_id, class_id, session_id, staff_user_id, \
                         staff_role, status, check_in_at, late_minutes, \
                         note, recorded_by) \
                     VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, \
                         now(), $7, $8, $9::uuid) \
                     RETURNING id::text AS id, \
                         check_in_at::text AS check_in_at",
                )
                .bind(&center_id)
                .bind(&class_id)
                .bind(session_id)
                .bind(&target_id)
                .bind(target_role)
                .bind(status)
                .bind(i32::try_from(late_minutes).unwrap_or(i32::MAX))
                .bind("Live cockpit start")
                .bind(caller.user_id())
                .fetch_one(&mut *tx)
                .await
                .map_err(|error| match &error {
                    // One live row per (session, staff member)
                    // unique index, the backstop behind the lock.
                    sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
                        ApiError::new(
                            StatusCode::CONFLICT,
                            "TEACHER_ALREADY_CHECKED_IN",
                            "Teacher has already checked in for this session.",
                        )
                    }
                    _ => ApiError::from(error),
                })?;
                (
                    false,
                    row.try_get::<String, _>("id")?,
                    row.try_get::<String, _>("check_in_at")?,
                    status.to_string(),
                    late_minutes,
                    target_role.to_string(),
                )
            }
        };
    match &meeting_url {
        MeetingUrlUpdate::Keep => {}
        MeetingUrlUpdate::Clear => {
            sqlx::query(
                "UPDATE class_sessions SET meeting_url = NULL, \
                     updated_at = now() \
                 WHERE id = $1::uuid AND center_id = $2::uuid",
            )
            .bind(session_id)
            .bind(&center_id)
            .execute(&mut *tx)
            .await?;
        }
        MeetingUrlUpdate::Set(url) => {
            sqlx::query(
                "UPDATE class_sessions SET meeting_url = $3, \
                     updated_at = now() \
                 WHERE id = $1::uuid AND center_id = $2::uuid",
            )
            .bind(session_id)
            .bind(&center_id)
            .bind(url)
            .execute(&mut *tx)
            .await?;
        }
    }
    if !already_started {
        audit_tx(
            &mut tx,
            &center_id,
            caller.user_id(),
            "teacher_cockpit.started",
            "teacher_attendance",
            &record_id,
        )
        .await?;
    }
    tx.commit().await?;
    let cockpit = load_cockpit(
        &state,
        &center_id,
        session_id,
        caller.user_id(),
        scope.relation,
    )
    .await?;
    Ok(Envelope::ok(StartCockpitResult {
        already_started,
        checked_in_staff_user_id: target_id,
        checked_in_staff_role: staff_role,
        check_in_at,
        check_in_status,
        late_minutes,
        cockpit,
    }))
}

/// `POST /api/v1/teacher/cockpit/{sessionId}/quick-poll` —
/// launch a mini poll in one session.
#[utoipa::path(
    post,
    path = "/api/v1/teacher/cockpit/{sessionId}/quick-poll",
    tag = "teacher",
    description = "Launch a mini poll in one class session (FR-COCKPIT-02): question 1-300 characters, 2-6 distinct option labels of 1-120 characters, durationSeconds 10-1800 defaulting to 120 (the two-minute pulse check). At most one poll is live per session: a still-open poll answers 409 POLL_ALREADY_OPEN, while expired polls are auto-closed first and never block the next question. A cancelled session answers SESSION_CANCELLED, a completed one INVALID_STATE_TRANSITION. Center managers create for the whole center, TEACHER/TA only in sessions they teach or assist; a session outside that scope answers SESSION_NOT_FOUND. Requires permission teacher-cockpit:poll-create. Students vote via POST /api/v1/teacher/cockpit/polls/{pollId}/vote; there is no WebSocket push yet, clients poll the result endpoint.",
    params(("sessionId" = String, Path, description = "Class session id")),
    request_body = CreatePollRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Created mini poll, open for voting", body = Envelope<MiniPoll>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_poll(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(body): Json<CreatePollRequest>,
) -> Result<Json<Envelope<MiniPoll>>, ApiError> {
    let (caller, center_id, roles) = require_cockpit(
        &state,
        &headers,
        "teacher-cockpit:poll-create",
        &[
            "SUPER_ADMIN",
            "ACADEMIC_MANAGER",
            "CLASS_COORDINATOR",
            "TEACHER",
            "TA",
        ],
    )
    .await?;
    let validated = validate_poll(&body.question, &body.options, body.duration_seconds)?;
    let session_id = session_id.trim();
    let scope = load_session_scope(&state, &center_id, session_id, &caller, &roles).await?;
    if !scope.relation.is_staff() {
        return Err(session_not_found());
    }
    let mut tx = state.pool.begin().await?;
    // Lock the session row so two staff members cannot launch
    // competing polls at once; the partial unique index on
    // stored-open polls is the backstop.
    let live = sqlx::query(
        "SELECT status FROM class_sessions \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(session_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(live) = live else {
        return Err(session_not_found());
    };
    let live_status: String = live.try_get("status")?;
    if live_status == "cancelled" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "SESSION_CANCELLED",
            "Class session has been cancelled.",
        ));
    }
    if live_status == "completed" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Session is already completed.",
        ));
    }
    // Expired polls close by expiry (closed_by stays null) so
    // the one-live-poll rule only ever blocks on a poll that is
    // genuinely still accepting votes.
    sqlx::query(
        "UPDATE session_polls \
         SET status = 'closed', closed_at = expires_at, \
             updated_at = now() \
         WHERE session_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL AND status = 'open' \
           AND expires_at <= now()",
    )
    .bind(session_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    let open_poll: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM session_polls \
         WHERE session_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL AND status = 'open'",
    )
    .bind(session_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    if open_poll.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "POLL_ALREADY_OPEN",
            "A mini poll is already open in this session.",
        ));
    }
    let poll_id: String = sqlx::query_scalar(
        "INSERT INTO session_polls ( \
             center_id, session_id, class_id, question, \
             duration_seconds, expires_at, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, \
             now() + make_interval(secs => $5::double precision), \
             $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(session_id)
    .bind(&scope.class_id)
    .bind(&validated.question)
    .bind(i32::try_from(validated.duration_seconds).unwrap_or(i32::MAX))
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "POLL_ALREADY_OPEN",
            "A mini poll is already open in this session.",
        ),
        _ => ApiError::from(error),
    })?;
    for (index, label) in validated.options.iter().enumerate() {
        sqlx::query(
            "INSERT INTO session_poll_options ( \
                 center_id, poll_id, label, sort_order, \
                 created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3, $4, $5::uuid, $5::uuid)",
        )
        .bind(&center_id)
        .bind(&poll_id)
        .bind(label)
        .bind(i32::try_from(index).unwrap_or(i32::MAX))
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "teacher_cockpit.poll_created",
        "session_poll",
        &poll_id,
    )
    .await?;
    tx.commit().await?;
    let poll = load_poll(
        &state,
        &center_id,
        &poll_id,
        caller.user_id(),
        scope.relation,
    )
    .await?;
    Ok(Envelope::ok(poll))
}

/// `GET /api/v1/teacher/cockpit/polls/{pollId}` — one mini poll
/// with its results under the visibility rule.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/cockpit/polls/{pollId}",
    tag = "teacher",
    description = "One mini poll with its options and results (FR-COCKPIT-02): per-option vote counts, percent share with one decimal, total votes, effective status (open/closed, expired flag when time ran out) and secondsRemaining for client polling. Staff (center managers whole center, TEACHER/TA own sessions) always see counts; a student actively enrolled in the session's class sees counts only after voting or once the poll closes, with voteCount/percent/totalVotes null until then. A poll outside the caller's scope answers POLL_NOT_FOUND. Requires permission teacher-cockpit:poll-read.",
    params(("pollId" = String, Path, description = "Mini poll id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Mini poll with results", body = Envelope<MiniPoll>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_poll(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(poll_id): Path<String>,
) -> Result<Json<Envelope<MiniPoll>>, ApiError> {
    let (caller, center_id, roles) = require_cockpit(
        &state,
        &headers,
        "teacher-cockpit:poll-read",
        &[
            "SUPER_ADMIN",
            "ACADEMIC_MANAGER",
            "CLASS_COORDINATOR",
            "TEACHER",
            "TA",
            "STUDENT",
        ],
    )
    .await?;
    let poll_id = poll_id.trim();
    let scope = load_poll_scope(&state, &center_id, poll_id, &caller, &roles).await?;
    if scope.relation == CallerRelation::None {
        return Err(poll_not_found());
    }
    let poll = load_poll(
        &state,
        &center_id,
        poll_id,
        caller.user_id(),
        scope.relation,
    )
    .await?;
    Ok(Envelope::ok(poll))
}

/// `POST /api/v1/teacher/cockpit/polls/{pollId}/vote` — cast or
/// change the caller's vote while the poll is open.
#[utoipa::path(
    post,
    path = "/api/v1/teacher/cockpit/polls/{pollId}/vote",
    tag = "teacher",
    description = "Vote in one mini poll (FR-COCKPIT-02) as a student actively enrolled in the session's class: one live vote per student, changeable while the poll is still open by voting again with another option. The response is the poll with results now visible to the voter. A closed or expired poll answers 409 POLL_CLOSED, an option that does not belong to the poll 404 POLL_OPTION_NOT_FOUND, and a poll outside the caller's enrollment scope POLL_NOT_FOUND. Requires permission teacher-cockpit:poll-vote (STUDENT only).",
    params(("pollId" = String, Path, description = "Mini poll id")),
    request_body = VotePollRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Poll with the recorded vote and visible results", body = Envelope<MiniPoll>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn vote_poll(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(poll_id): Path<String>,
    Json(body): Json<VotePollRequest>,
) -> Result<Json<Envelope<MiniPoll>>, ApiError> {
    let (caller, center_id, roles) =
        require_cockpit(&state, &headers, "teacher-cockpit:poll-vote", &["STUDENT"]).await?;
    let poll_id = poll_id.trim();
    let option_id = body.option_id.trim();
    let scope = load_poll_scope(&state, &center_id, poll_id, &caller, &roles).await?;
    if scope.relation != CallerRelation::Student {
        return Err(poll_not_found());
    }
    if uuid::Uuid::parse_str(option_id).is_err() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "POLL_OPTION_NOT_FOUND",
            "Mini poll option not found.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    // Lock the poll row so a vote cannot land after a concurrent
    // early close, and re-check expiry against the server clock.
    let live = sqlx::query(
        "SELECT status, \
             floor(extract(epoch FROM (expires_at - now())))::bigint \
                 AS seconds_remaining \
         FROM session_polls \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(poll_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(live) = live else {
        return Err(poll_not_found());
    };
    let stored_status: String = live.try_get("status")?;
    let seconds_remaining: i64 = live.try_get("seconds_remaining")?;
    if poll_state(&stored_status, seconds_remaining) != PollState::Open {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "POLL_CLOSED",
            "Mini poll is closed.",
        ));
    }
    let option_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM session_poll_options \
             WHERE id = $1::uuid AND poll_id = $2::uuid \
               AND center_id = $3::uuid AND deleted_at IS NULL)",
    )
    .bind(option_id)
    .bind(poll_id)
    .bind(&center_id)
    .fetch_one(&mut *tx)
    .await?;
    if !option_exists {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "POLL_OPTION_NOT_FOUND",
            "Mini poll option not found.",
        ));
    }
    // One live vote per student: voting again while open moves
    // the same row to the new option.
    sqlx::query(
        "INSERT INTO session_poll_votes ( \
             center_id, poll_id, option_id, student_id, \
             created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, \
             $4::uuid, $4::uuid) \
         ON CONFLICT (poll_id, student_id) \
             WHERE deleted_at IS NULL \
         DO UPDATE SET option_id = EXCLUDED.option_id, \
             updated_at = now(), updated_by = EXCLUDED.updated_by",
    )
    .bind(&center_id)
    .bind(poll_id)
    .bind(option_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let poll = load_poll(
        &state,
        &center_id,
        poll_id,
        caller.user_id(),
        scope.relation,
    )
    .await?;
    Ok(Envelope::ok(poll))
}

/// `PUT /api/v1/teacher/cockpit/polls/{pollId}/close` — close a
/// mini poll early.
#[utoipa::path(
    put,
    path = "/api/v1/teacher/cockpit/polls/{pollId}/close",
    tag = "teacher",
    description = "Close one mini poll early (FR-COCKPIT-02) and return it with final results. Closing an already closed or expired poll is idempotent and returns the poll unchanged. Center managers close for the whole center, TEACHER/TA only polls of sessions they teach or assist; a poll outside that scope answers POLL_NOT_FOUND. Requires permission teacher-cockpit:poll-create.",
    params(("pollId" = String, Path, description = "Mini poll id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Closed mini poll with final results", body = Envelope<MiniPoll>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn close_poll(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(poll_id): Path<String>,
) -> Result<Json<Envelope<MiniPoll>>, ApiError> {
    let (caller, center_id, roles) = require_cockpit(
        &state,
        &headers,
        "teacher-cockpit:poll-create",
        &[
            "SUPER_ADMIN",
            "ACADEMIC_MANAGER",
            "CLASS_COORDINATOR",
            "TEACHER",
            "TA",
        ],
    )
    .await?;
    let poll_id = poll_id.trim();
    let scope = load_poll_scope(&state, &center_id, poll_id, &caller, &roles).await?;
    if !scope.relation.is_staff() {
        return Err(poll_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let live = sqlx::query(
        "SELECT status, \
             floor(extract(epoch FROM (expires_at - now())))::bigint \
                 AS seconds_remaining \
         FROM session_polls \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(poll_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(live) = live else {
        return Err(poll_not_found());
    };
    let stored_status: String = live.try_get("status")?;
    let seconds_remaining: i64 = live.try_get("seconds_remaining")?;
    if stored_status == "open" {
        if seconds_remaining > 0 {
            sqlx::query(
                "UPDATE session_polls \
                 SET status = 'closed', closed_at = now(), \
                     closed_by = $3::uuid, updated_at = now(), \
                     updated_by = $3::uuid \
                 WHERE id = $1::uuid AND center_id = $2::uuid",
            )
            .bind(poll_id)
            .bind(&center_id)
            .bind(caller.user_id())
            .execute(&mut *tx)
            .await?;
            audit_tx(
                &mut tx,
                &center_id,
                caller.user_id(),
                "teacher_cockpit.poll_closed",
                "session_poll",
                poll_id,
            )
            .await?;
        } else {
            // Already expired: record the expiry close so the
            // stored state catches up, without claiming a manual
            // close or an audit row for it.
            sqlx::query(
                "UPDATE session_polls \
                 SET status = 'closed', closed_at = expires_at, \
                     updated_at = now() \
                 WHERE id = $1::uuid AND center_id = $2::uuid",
            )
            .bind(poll_id)
            .bind(&center_id)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    let poll = load_poll(
        &state,
        &center_id,
        poll_id,
        caller.user_id(),
        scope.relation,
    )
    .await?;
    Ok(Envelope::ok(poll))
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn relation_prefers_manager_then_assignment_then_enrollment() {
        let teacher = Some("user-1");
        assert_eq!(
            caller_relation(
                &roles(&["SUPER_ADMIN", "TEACHER"]),
                "user-1",
                teacher,
                None,
                Enrollment::Active,
            ),
            CallerRelation::Manager
        );
        assert_eq!(
            caller_relation(
                &roles(&["TEACHER"]),
                "user-1",
                teacher,
                Some("user-1"),
                Enrollment::NotEnrolled,
            ),
            CallerRelation::Teacher
        );
        assert_eq!(
            caller_relation(
                &roles(&["TA"]),
                "user-1",
                Some("user-2"),
                Some("user-1"),
                Enrollment::NotEnrolled,
            ),
            CallerRelation::Assistant
        );
        assert_eq!(
            caller_relation(
                &roles(&["STUDENT"]),
                "user-1",
                teacher,
                None,
                Enrollment::Active,
            ),
            CallerRelation::Student
        );
    }

    #[test]
    fn relation_never_widens_without_the_matrix_role() {
        // Assigned as teacher but holding no TEACHER/TA role, or
        // enrolled without STUDENT: no relation, so the session
        // answers not-found.
        assert_eq!(
            caller_relation(
                &roles(&["EXAMINER"]),
                "user-1",
                Some("user-1"),
                None,
                Enrollment::Active,
            ),
            CallerRelation::None
        );
        assert_eq!(
            caller_relation(
                &roles(&["PARENT"]),
                "user-1",
                None,
                None,
                Enrollment::Active,
            ),
            CallerRelation::None
        );
        assert_eq!(
            caller_relation(
                &roles(&["TEACHER"]),
                "user-1",
                Some("user-2"),
                None,
                Enrollment::NotEnrolled,
            ),
            CallerRelation::None
        );
    }

    #[test]
    fn start_is_idempotent_until_checkout() {
        assert_eq!(
            start_decision(TimesheetState::NotCheckedIn),
            StartDecision::CheckIn
        );
        assert_eq!(
            start_decision(TimesheetState::CheckedIn),
            StartDecision::AlreadyStarted
        );
        assert_eq!(
            start_decision(TimesheetState::CheckedOut),
            StartDecision::AlreadyCheckedOut
        );
    }

    #[test]
    fn checkin_assessment_matches_attendance_derivation() {
        assert_eq!(checkin_assessment(-300), ("on_time", 0));
        assert_eq!(checkin_assessment(0), ("on_time", 0));
        assert_eq!(checkin_assessment(1), ("late", 1));
        assert_eq!(checkin_assessment(60), ("late", 1));
        assert_eq!(checkin_assessment(61), ("late", 2));
    }

    #[test]
    fn poll_state_distinguishes_open_early_close_and_expiry() {
        assert_eq!(poll_state("open", 120), PollState::Open);
        assert_eq!(poll_state("open", 1), PollState::Open);
        assert_eq!(poll_state("open", 0), PollState::Expired);
        assert_eq!(poll_state("open", -30), PollState::Expired);
        assert_eq!(poll_state("closed", 120), PollState::ClosedEarly);
        assert_eq!(PollState::Open.status_str(), "open");
        assert_eq!(PollState::Expired.status_str(), "closed");
    }

    #[test]
    fn results_hidden_from_student_until_vote_or_close() {
        assert!(results_visible(
            CallerRelation::Teacher,
            PollState::Open,
            MyVote::NotCast
        ));
        assert!(results_visible(
            CallerRelation::Manager,
            PollState::Open,
            MyVote::NotCast
        ));
        assert!(!results_visible(
            CallerRelation::Student,
            PollState::Open,
            MyVote::NotCast
        ));
        assert!(results_visible(
            CallerRelation::Student,
            PollState::Open,
            MyVote::Cast
        ));
        assert!(results_visible(
            CallerRelation::Student,
            PollState::Expired,
            MyVote::NotCast
        ));
        assert!(results_visible(
            CallerRelation::Student,
            PollState::ClosedEarly,
            MyVote::NotCast
        ));
    }

    #[test]
    fn vote_percent_rounds_to_one_decimal() {
        assert_eq!(vote_percent(0, 0), 0.0);
        assert_eq!(vote_percent(1, 3), 33.3);
        assert_eq!(vote_percent(2, 3), 66.7);
        assert_eq!(vote_percent(3, 3), 100.0);
        assert_eq!(vote_percent(1, 8), 12.5);
    }

    #[test]
    fn validate_poll_defaults_to_two_minutes_and_trims() {
        let validated = validate_poll(
            "  Đã hiểu bài chưa? ",
            &[" Rồi ".to_string(), "Chưa".to_string()],
            None,
        )
        .unwrap();
        assert_eq!(validated.question, "Đã hiểu bài chưa?");
        assert_eq!(validated.options, vec!["Rồi", "Chưa"]);
        assert_eq!(validated.duration_seconds, 120);
    }

    #[test]
    fn validate_poll_rejects_bad_shapes() {
        let two = vec!["A".to_string(), "B".to_string()];
        assert!(validate_poll("", &two, None).is_err());
        assert!(validate_poll(&"x".repeat(301), &two, None).is_err());
        assert!(validate_poll("Q?", &["A".to_string()], None).is_err());
        assert!(validate_poll(
            "Q?",
            &(0..7).map(|index| index.to_string()).collect::<Vec<_>>(),
            None,
        )
        .is_err());
        assert!(validate_poll("Q?", &["A".to_string(), " a ".to_string()], None).is_err());
        assert!(validate_poll("Q?", &["A".to_string(), " ".to_string()], None).is_err());
        assert!(validate_poll("Q?", &two, Some(9)).is_err());
        assert!(validate_poll("Q?", &two, Some(1801)).is_err());
        assert!(validate_poll("Q?", &two, Some(10)).is_ok());
        assert!(validate_poll("Q?", &two, Some(1800)).is_ok());
    }

    #[test]
    fn meeting_url_update_is_tri_state() {
        assert_eq!(validate_meeting_url(None).unwrap(), MeetingUrlUpdate::Keep);
        assert_eq!(
            validate_meeting_url(Some("  ")).unwrap(),
            MeetingUrlUpdate::Clear
        );
        assert_eq!(
            validate_meeting_url(Some(" https://meet.example.com/abc ")).unwrap(),
            MeetingUrlUpdate::Set("https://meet.example.com/abc".to_string())
        );
        assert!(validate_meeting_url(Some("meet.example.com/abc")).is_err());
        assert!(validate_meeting_url(Some("javascript:alert(1)")).is_err());
        assert!(validate_meeting_url(Some("https://meet.example.com/a b")).is_err());
    }

    #[test]
    fn board_status_follows_session_status_and_clock() {
        assert_eq!(board_status("cancelled", 100, 100), "cancelled");
        assert_eq!(board_status("completed", -100, 100), "ended");
        assert_eq!(board_status("scheduled", -1, 100), "upcoming");
        assert_eq!(board_status("scheduled", 0, 100), "in_progress");
        assert_eq!(board_status("scheduled", 100, 0), "ended");
    }

    #[test]
    fn validate_date_checks_real_calendar_days() {
        assert_eq!(validate_date(None).unwrap(), None);
        assert_eq!(
            validate_date(Some("2026-12-17")).unwrap(),
            Some("2026-12-17".to_string())
        );
        assert!(validate_date(Some("2026-02-29")).is_err());
        assert!(validate_date(Some("2028-02-29")).is_ok());
        assert!(validate_date(Some("17/12/2026")).is_err());
    }
}
