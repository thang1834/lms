//! HTTP handler for the coordinator today board (phase 5, issue
//! #9, FR-COORD-SHIFT-01/02).
//!
//! The board is a computed read model, derived on read from
//! `class_sessions`, `teacher_attendance` and `student_attendance`
//! like the absence/late alert list: no board or alert state is
//! stored, and nothing is sent anywhere yet (the SMS/Zalo reminder
//! and substitute-teacher dispatch of FR-COORD-SHIFT-02 wait for a
//! notification channel; the red flag on this board is the alert
//! surface until then). Tenant isolation mirrors scheduling and
//! attendance: the caller's `center_id` scopes every row and
//! platform-level accounts are refused. RBAC matrix section 3.3:
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and `CLASS_COORDINATOR` read
//! the whole center (the coordinator campus-assignment scope waits
//! for campus assignment, like the other center-wide coordinator
//! reads); the dedicated `coordinator:today-read` permission keeps
//! TEACHER/TA, who hold `sessions:read`/`timesheets:read` for
//! their own scope, off the center-wide board.
//!
//! Board status is derived from the stored session status and the
//! clock: `cancelled` stays cancelled, a `completed` session is
//! `ended`, and a `scheduled` session is `upcoming`, `in_progress`
//! or `ended` by its start/end. The check-in watchdog raises its
//! red flag when a scheduled session has an effective teacher
//! (session assignment, else class assignment) who still has no
//! teacher check-in once the session started at least
//! [`WATCHDOG_THRESHOLD_MINUTES`] ago; it stays raised after the
//! scheduled end so the missing timesheet is still chased, and a
//! checked-in teacher (however late) or a cancelled/completed
//! session never flags. The threshold is a named constant because
//! no per-center operations settings table exists yet
//! (`website_settings` is branding only); the board date likewise
//! resolves in [`BOARD_TIMEZONE`] because centers carry no
//! timezone column yet. Both become per-center configuration when
//! that infrastructure lands.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that read the today board for the whole center (RBAC
/// matrix section 3.3). The permission alone is not enough: a
/// custom role granted `coordinator:today-read` without one of
/// these matrix roles still reaches nothing, the same precedence
/// as the attendance alert scope.
const BOARD_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Minutes after the scheduled start without a teacher check-in
/// before the watchdog raises its red flag (FR-COORD-SHIFT-02).
/// A named constant, not per-center configuration: no operations
/// settings table exists yet.
const WATCHDOG_THRESHOLD_MINUTES: i64 = 10;
/// Timezone the board date resolves in. Centers have no timezone
/// column yet and the product operates in Vietnam; this becomes
/// per-center configuration with that column.
const BOARD_TIMEZONE: &str = "Asia/Ho_Chi_Minh";
/// One board page is one day of one center; the cap only guards a
/// pathological schedule, and `truncated` says when it bit instead
/// of silently dropping shifts.
const MAX_BOARD_SHIFTS: i64 = 500;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One shift of the today board: a class session with its class,
/// campus, room, effective teacher/assistant, their check-in state,
/// the watchdog flag and the marked student attendance counts.
/// `boardStatus` and `watchdogAlert` are derived on read; nothing
/// here is stored board state.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CoordinatorShift {
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub course_name: String,
    pub campus_id: String,
    pub campus_name: String,
    /// Null for online sessions without a room.
    pub room_id: Option<String>,
    pub room_code: Option<String>,
    pub room_name: Option<String>,
    /// Effective teacher: session assignment, else class assignment.
    /// Null when nobody is assigned yet.
    pub teacher_id: Option<String>,
    pub teacher_name: Option<String>,
    /// Effective assistant, same fallback as the teacher.
    pub assistant_id: Option<String>,
    pub assistant_name: Option<String>,
    pub starts_at: String,
    pub ends_at: String,
    pub topic: Option<String>,
    /// Stored session status: `scheduled`, `completed` or
    /// `cancelled`.
    pub session_status: String,
    /// Derived board status: `upcoming`, `in_progress`, `ended` or
    /// `cancelled`.
    pub board_status: String,
    pub teacher_checked_in: bool,
    pub teacher_check_in_at: Option<String>,
    /// `on_time` or `late`, as derived at check-in; null until the
    /// teacher checks in.
    pub teacher_check_in_status: Option<String>,
    pub teacher_late_minutes: Option<i64>,
    pub assistant_checked_in: bool,
    pub assistant_check_in_at: Option<String>,
    /// Red flag: scheduled session, teacher assigned, still no
    /// teacher check-in at least the watchdog threshold after the
    /// scheduled start.
    pub watchdog_alert: bool,
    /// Signed minutes from the scheduled start to now; negative
    /// while the shift is still upcoming.
    pub minutes_since_start: i64,
    pub present_count: i64,
    pub absent_count: i64,
    pub late_count: i64,
    pub excused_count: i64,
}

/// Shift counts of the whole (campus-filtered) day, computed before
/// the board-status filter so the filter chips keep their totals.
#[derive(Serialize, ToSchema, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct CoordinatorBoardSummary {
    pub total: i64,
    pub upcoming: i64,
    pub in_progress: i64,
    pub ended: i64,
    pub cancelled: i64,
    pub watchdog_alerts: i64,
}

/// The today board of one center: resolved date, watchdog
/// threshold, day summary and the shifts in start order.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CoordinatorTodayBoard {
    /// Board date `YYYY-MM-DD` in `timezone`.
    pub date: String,
    pub timezone: String,
    pub watchdog_threshold_minutes: i64,
    pub summary: CoordinatorBoardSummary,
    pub shifts: Vec<CoordinatorShift>,
    /// True when the day held more shifts than the board cap and
    /// the tail was cut; summary counts then cover returned rows
    /// only.
    pub truncated: bool,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct TodayBoardQuery {
    /// Board date `YYYY-MM-DD`; defaults to today in the board
    /// timezone.
    pub date: Option<String>,
    /// Optional campus filter; a campus of another center simply
    /// yields an empty board.
    pub campus_id: Option<String>,
    /// Optional board-status filter: `upcoming`, `in_progress`,
    /// `ended`, `cancelled`, or `watchdog` for red-flagged shifts
    /// only.
    pub status: Option<String>,
}

// ---------------------------------------------------------------------
// Pure board decisions
// ---------------------------------------------------------------------

/// Derived board status of one session.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BoardStatus {
    Upcoming,
    InProgress,
    Ended,
    Cancelled,
}

impl BoardStatus {
    fn as_str(self) -> &'static str {
        match self {
            BoardStatus::Upcoming => "upcoming",
            BoardStatus::InProgress => "in_progress",
            BoardStatus::Ended => "ended",
            BoardStatus::Cancelled => "cancelled",
        }
    }
}

/// Whether the effective teacher has checked in, as a two-variant
/// enum instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TeacherCheckIn {
    CheckedIn,
    NotCheckedIn,
}

/// Board status from the stored session status and the clock.
/// A cancelled session never becomes anything else, a completed
/// one is ended even before its scheduled end, and a scheduled
/// one follows start/end (start inclusive, end exclusive).
fn board_status(
    session_status: &str,
    seconds_since_start: i64,
    seconds_until_end: i64,
) -> BoardStatus {
    match session_status {
        "cancelled" => BoardStatus::Cancelled,
        "completed" => BoardStatus::Ended,
        _ if seconds_since_start < 0 => BoardStatus::Upcoming,
        _ if seconds_until_end > 0 => BoardStatus::InProgress,
        _ => BoardStatus::Ended,
    }
}

/// The check-in watchdog red flag (FR-COORD-SHIFT-02): a scheduled
/// session whose assigned teacher still has not checked in once
/// the threshold after the scheduled start is reached. Before the
/// start and inside the threshold there is no flag, a checked-in
/// teacher never flags however late the check-in was, an
/// unassigned session has nobody to flag, and cancelled/completed
/// sessions are history. The flag intentionally survives the
/// scheduled end: the missing timesheet still needs chasing.
fn watchdog_alert(
    session_status: &str,
    teacher_id: Option<&str>,
    check_in: TeacherCheckIn,
    seconds_since_start: i64,
    threshold_minutes: i64,
) -> bool {
    session_status == "scheduled"
        && teacher_id.is_some()
        && check_in == TeacherCheckIn::NotCheckedIn
        && seconds_since_start >= threshold_minutes * 60
}

/// Whether the caller holds a board role at all.
fn can_read_board(roles: &[String]) -> bool {
    roles
        .iter()
        .any(|role| BOARD_ROLES.contains(&role.as_str()))
}

/// Validates the optional board-status filter. `watchdog` is a
/// filter value, not a board status: it keeps only red-flagged
/// shifts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StatusFilter {
    Board(BoardStatus),
    Watchdog,
}

fn validate_status_filter(raw: Option<&str>) -> Result<Option<StatusFilter>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) => match value.trim().to_lowercase().as_str() {
            "upcoming" => Ok(Some(StatusFilter::Board(BoardStatus::Upcoming))),
            "in_progress" => Ok(Some(StatusFilter::Board(BoardStatus::InProgress))),
            "ended" => Ok(Some(StatusFilter::Board(BoardStatus::Ended))),
            "cancelled" => Ok(Some(StatusFilter::Board(BoardStatus::Cancelled))),
            "watchdog" => Ok(Some(StatusFilter::Watchdog)),
            _ => Err(ApiError::validation(
                "status must be upcoming, in_progress, ended, cancelled or watchdog.",
            )),
        },
    }
}

/// Validates an optional `YYYY-MM-DD` board date, including real
/// calendar days (leap years included), and returns it normalized.
/// The date reaches SQL as a bound parameter cast to `date`, so
/// this check is what keeps a malformed value a plain validation
/// error instead of a database error.
fn validate_board_date(raw: Option<&str>) -> Result<Option<String>, ApiError> {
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

/// Day summary over the returned shifts, before the status filter.
fn summarize(shifts: &[CoordinatorShift]) -> CoordinatorBoardSummary {
    let mut summary = CoordinatorBoardSummary::default();
    for shift in shifts {
        summary.total += 1;
        match shift.board_status.as_str() {
            "upcoming" => summary.upcoming += 1,
            "in_progress" => summary.in_progress += 1,
            "ended" => summary.ended += 1,
            "cancelled" => summary.cancelled += 1,
            _ => {}
        }
        if shift.watchdog_alert {
            summary.watchdog_alerts += 1;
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

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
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

// ---------------------------------------------------------------------
// Endpoint
// ---------------------------------------------------------------------

/// `GET /api/v1/coordinator/shifts/today` — the today shift board
/// with the teacher check-in watchdog, shifts in start order.
/// Center managers and coordinators see the whole center; nothing
/// is sent anywhere yet.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/shifts/today",
    tag = "coordinator",
    description = "Today shift board for class operations (FR-COORD-SHIFT-01/02): every session of the caller's center starting on the board date (optional date YYYY-MM-DD, default today in Asia/Ho_Chi_Minh; optional campusId and status upcoming/in_progress/ended/cancelled/watchdog filters), in start order, with class, course, campus, room, effective teacher/assistant, teacher/assistant check-in state, marked student attendance counts, derived board status and the check-in watchdog red flag (scheduled session, teacher assigned, no teacher check-in 10 minutes after the scheduled start; the flag survives the scheduled end and never fires for checked-in, unassigned, cancelled or completed sessions). The board is computed on read with no stored alert state and no SMS/Zalo message is sent until a notification channel exists. Summary counts cover the campus-filtered day before the status filter. Requires permission coordinator:today-read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(TodayBoardQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Today shift board", body = Envelope<CoordinatorTodayBoard>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn today_board(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TodayBoardQuery>,
) -> Result<Json<Envelope<CoordinatorTodayBoard>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "coordinator:today-read").await?;
    let center_id = require_center(&caller)?;
    if !can_read_board(&caller_roles(&state, &caller).await?) {
        return Err(permission_denied());
    }
    let board_date = validate_board_date(query.date.as_deref())?;
    let status_filter = validate_status_filter(query.status.as_deref())?;
    let campus_filter = match query.campus_id.as_deref() {
        None => None,
        Some(value) if uuid::Uuid::parse_str(value.trim()).is_ok() => {
            Some(value.trim().to_string())
        }
        // A malformed campus filter is a plain validation error:
        // campus ids are listed to the same roles by campuses:read,
        // so nothing is revealed by saying the shape is wrong.
        Some(_) => return Err(ApiError::validation("campusId must be a campus id.")),
    };
    // One extra row past the cap tells `truncated` apart from a
    // day that exactly fills the board.
    let rows = sqlx::query(
        "WITH board_day AS ( \
             SELECT COALESCE($2::date, (now() AT TIME ZONE $3)::date) AS day \
         ) \
         SELECT (SELECT day::text FROM board_day) AS board_date, \
             s.id::text AS session_id, s.class_id::text AS class_id, \
             c.code AS class_code, c.name AS class_name, \
             co.name AS course_name, \
             c.campus_id::text AS campus_id, ca.name AS campus_name, \
             s.room_id::text AS room_id, r.code AS room_code, \
             r.name AS room_name, \
             COALESCE(s.teacher_id, c.teacher_id)::text AS teacher_id, \
             t.full_name AS teacher_name, \
             COALESCE(s.assistant_id, c.assistant_id)::text AS assistant_id, \
             a.full_name AS assistant_name, \
             s.starts_at::text AS starts_at, s.ends_at::text AS ends_at, \
             s.topic, s.status AS session_status, \
             floor(extract(epoch FROM (now() - s.starts_at)))::bigint \
                 AS seconds_since_start, \
             floor(extract(epoch FROM (s.ends_at - now())))::bigint \
                 AS seconds_until_end, \
             ta.check_in_at::text AS teacher_check_in_at, \
             ta.status AS teacher_check_in_status, \
             ta.late_minutes::bigint AS teacher_late_minutes, \
             aa.check_in_at::text AS assistant_check_in_at, \
             att.present_count, att.absent_count, \
             att.late_count, att.excused_count \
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
                 count(*) FILTER (WHERE sa.status = 'present') AS present_count, \
                 count(*) FILTER (WHERE sa.status = 'absent') AS absent_count, \
                 count(*) FILTER (WHERE sa.status = 'late') AS late_count, \
                 count(*) FILTER (WHERE sa.status = 'excused') AS excused_count \
             FROM student_attendance sa \
             WHERE sa.session_id = s.id AND sa.deleted_at IS NULL \
         ) att ON true \
         WHERE s.center_id = $1::uuid \
           AND s.deleted_at IS NULL AND c.deleted_at IS NULL \
           AND s.starts_at >= ((SELECT day FROM board_day)::timestamp \
               AT TIME ZONE $3) \
           AND s.starts_at < (((SELECT day FROM board_day) + 1)::timestamp \
               AT TIME ZONE $3) \
           AND ($4::uuid IS NULL OR c.campus_id = $4::uuid) \
         ORDER BY s.starts_at, c.code \
         LIMIT $5",
    )
    .bind(&center_id)
    .bind(&board_date)
    .bind(BOARD_TIMEZONE)
    .bind(&campus_filter)
    .bind(MAX_BOARD_SHIFTS + 1)
    .fetch_all(&state.pool)
    .await?;
    let truncated = i64::try_from(rows.len()).unwrap_or(i64::MAX) > MAX_BOARD_SHIFTS;
    let mut resolved_date = board_date.clone();
    let mut shifts = Vec::with_capacity(rows.len());
    for row in rows
        .iter()
        .take(usize::try_from(MAX_BOARD_SHIFTS).unwrap_or(usize::MAX))
    {
        resolved_date = Some(row.try_get::<String, _>("board_date")?);
        let session_status: String = row.try_get("session_status")?;
        let seconds_since_start: i64 = row.try_get("seconds_since_start")?;
        let seconds_until_end: i64 = row.try_get("seconds_until_end")?;
        let teacher_id: Option<String> = row.try_get("teacher_id")?;
        let assistant_id: Option<String> = row.try_get("assistant_id")?;
        let teacher_check_in_at: Option<String> = row.try_get("teacher_check_in_at")?;
        let mut assistant_check_in_at: Option<String> = row.try_get("assistant_check_in_at")?;
        // One account holding both assignments checks in once, as
        // teacher; mirror that check-in onto the assistant side
        // instead of showing the same person as missing.
        if assistant_check_in_at.is_none() && assistant_id.is_some() && assistant_id == teacher_id {
            assistant_check_in_at.clone_from(&teacher_check_in_at);
        }
        let check_in = if teacher_check_in_at.is_some() {
            TeacherCheckIn::CheckedIn
        } else {
            TeacherCheckIn::NotCheckedIn
        };
        shifts.push(CoordinatorShift {
            session_id: row.try_get("session_id")?,
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            course_name: row.try_get("course_name")?,
            campus_id: row.try_get("campus_id")?,
            campus_name: row.try_get("campus_name")?,
            room_id: row.try_get("room_id")?,
            room_code: row.try_get("room_code")?,
            room_name: row.try_get("room_name")?,
            watchdog_alert: watchdog_alert(
                &session_status,
                teacher_id.as_deref(),
                check_in,
                seconds_since_start,
                WATCHDOG_THRESHOLD_MINUTES,
            ),
            teacher_id,
            teacher_name: row.try_get("teacher_name")?,
            assistant_id,
            assistant_name: row.try_get("assistant_name")?,
            starts_at: row.try_get("starts_at")?,
            ends_at: row.try_get("ends_at")?,
            topic: row.try_get("topic")?,
            board_status: board_status(&session_status, seconds_since_start, seconds_until_end)
                .as_str()
                .to_string(),
            session_status,
            teacher_checked_in: teacher_check_in_at.is_some(),
            teacher_check_in_at,
            teacher_check_in_status: row.try_get("teacher_check_in_status")?,
            teacher_late_minutes: row.try_get("teacher_late_minutes")?,
            assistant_checked_in: assistant_check_in_at.is_some(),
            assistant_check_in_at,
            minutes_since_start: seconds_since_start.div_euclid(60),
            present_count: row.try_get("present_count")?,
            absent_count: row.try_get("absent_count")?,
            late_count: row.try_get("late_count")?,
            excused_count: row.try_get("excused_count")?,
        });
    }
    // An empty day still reports the resolved date: the query
    // parameter when given, else today in the board timezone.
    let date = match resolved_date {
        Some(date) => date,
        None => {
            sqlx::query_scalar::<_, String>("SELECT (now() AT TIME ZONE $1)::date::text")
                .bind(BOARD_TIMEZONE)
                .fetch_one(&state.pool)
                .await?
        }
    };
    let summary = summarize(&shifts);
    if let Some(filter) = status_filter {
        shifts.retain(|shift| match filter {
            StatusFilter::Board(status) => shift.board_status == status.as_str(),
            StatusFilter::Watchdog => shift.watchdog_alert,
        });
    }
    Ok(Envelope::ok(CoordinatorTodayBoard {
        date,
        timezone: BOARD_TIMEZONE.to_string(),
        watchdog_threshold_minutes: WATCHDOG_THRESHOLD_MINUTES,
        summary,
        shifts,
        truncated,
    }))
}

// ---------------------------------------------------------------------
// Class broadcast (FR-COORD-SHIFT-03)
// ---------------------------------------------------------------------

/// Roles that send broadcasts and read a session's broadcast
/// history for the whole center (RBAC matrix section 3.3); same
/// matrix-role precedence as the today board.
const BROADCAST_SENDER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Title/message caps, mirrored by the CHECK constraints in
/// migration 0031 so a stored broadcast is always displayable in
/// an inbox list and a push-sized preview.
const MAX_BROADCAST_TITLE_CHARS: usize = 160;
const MAX_BROADCAST_MESSAGE_CHARS: usize = 2000;

/// Urgent-broadcast kinds the coordinator picks from; the kind
/// drives the inbox icon/label and, later, the external channel
/// template. `general` is the free-form fallback.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BroadcastKind {
    RoomChange,
    OnlineLink,
    TeacherLate,
    ScheduleChange,
    General,
}

impl BroadcastKind {
    fn as_str(self) -> &'static str {
        match self {
            BroadcastKind::RoomChange => "room_change",
            BroadcastKind::OnlineLink => "online_link",
            BroadcastKind::TeacherLate => "teacher_late",
            BroadcastKind::ScheduleChange => "schedule_change",
            BroadcastKind::General => "general",
        }
    }

    fn parse(raw: &str) -> Result<Self, ApiError> {
        match raw.trim().to_lowercase().as_str() {
            "room_change" => Ok(BroadcastKind::RoomChange),
            "online_link" => Ok(BroadcastKind::OnlineLink),
            "teacher_late" => Ok(BroadcastKind::TeacherLate),
            "schedule_change" => Ok(BroadcastKind::ScheduleChange),
            "general" => Ok(BroadcastKind::General),
            _ => Err(ApiError::validation(
                "kind must be room_change, online_link, teacher_late, \
                 schedule_change or general.",
            )),
        }
    }
}

/// One validated broadcast ready to store: parsed kind plus
/// trimmed, non-empty, length-capped title and message.
struct ValidatedBroadcast {
    kind: BroadcastKind,
    title: String,
    message: String,
}

fn validate_broadcast(
    kind: &str,
    title: &str,
    message: &str,
) -> Result<ValidatedBroadcast, ApiError> {
    let kind = BroadcastKind::parse(kind)?;
    let title = title.trim();
    if title.is_empty() || title.chars().count() > MAX_BROADCAST_TITLE_CHARS {
        return Err(ApiError::validation(
            "title must be between 1 and 160 characters.",
        ));
    }
    let message = message.trim();
    if message.is_empty() || message.chars().count() > MAX_BROADCAST_MESSAGE_CHARS {
        return Err(ApiError::validation(
            "message must be between 1 and 2000 characters.",
        ));
    }
    Ok(ValidatedBroadcast {
        kind,
        title: title.to_string(),
        message: message.to_string(),
    })
}

/// Why an account receives a broadcast. One account can match
/// several kinds at once (a parent who also assists the class);
/// the snapshot keeps exactly one row per account under the
/// highest-precedence kind.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RecipientKind {
    Student,
    Parent,
    Teacher,
    Assistant,
}

impl RecipientKind {
    fn as_str(self) -> &'static str {
        match self {
            RecipientKind::Student => "student",
            RecipientKind::Parent => "parent",
            RecipientKind::Teacher => "teacher",
            RecipientKind::Assistant => "assistant",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "student" => Some(RecipientKind::Student),
            "parent" => Some(RecipientKind::Parent),
            "teacher" => Some(RecipientKind::Teacher),
            "assistant" => Some(RecipientKind::Assistant),
            _ => None,
        }
    }

    /// Lower wins when one account matches several kinds: the
    /// enrolled student is the primary audience, then their
    /// parent, then the teaching staff.
    fn precedence(self) -> u8 {
        match self {
            RecipientKind::Student => 0,
            RecipientKind::Parent => 1,
            RecipientKind::Teacher => 2,
            RecipientKind::Assistant => 3,
        }
    }
}

/// Deduplicates candidate recipients to one row per account,
/// keeping the highest-precedence kind, and drops the sender (the
/// sender wrote the message; an inbox copy would only confuse the
/// read counts). Input order is preserved for first sightings so
/// the snapshot order stays stable.
fn dedupe_recipients(
    candidates: Vec<(String, RecipientKind)>,
    sender_id: &str,
) -> Vec<(String, RecipientKind)> {
    let mut recipients: Vec<(String, RecipientKind)> = Vec::new();
    for (user_id, kind) in candidates {
        if user_id == sender_id {
            continue;
        }
        match recipients.iter_mut().find(|(id, _)| *id == user_id) {
            Some((_, existing)) => {
                if kind.precedence() < existing.precedence() {
                    *existing = kind;
                }
            }
            None => recipients.push((user_id, kind)),
        }
    }
    recipients
}

/// Whether the caller holds a broadcast sender role at all.
fn can_send_broadcast(roles: &[String]) -> bool {
    roles
        .iter()
        .any(|role| BROADCAST_SENDER_ROLES.contains(&role.as_str()))
}

/// Send-broadcast request body.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SendBroadcastRequest {
    /// `room_change`, `online_link`, `teacher_late`,
    /// `schedule_change` or `general`.
    pub kind: String,
    /// Short headline, 1-160 characters after trimming.
    pub title: String,
    /// Full message, 1-2000 characters after trimming.
    pub message: String,
}

/// One sent broadcast as the sender side sees it, with the
/// recipient snapshot size and how many recipients already read
/// it in-app.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ClassBroadcast {
    pub id: String,
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub kind: String,
    pub title: String,
    pub message: String,
    pub sender_id: String,
    pub sender_name: String,
    pub recipient_count: i64,
    pub read_count: i64,
    pub created_at: String,
}

/// One broadcast in the caller's own inbox.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct InboxBroadcast {
    pub id: String,
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub session_starts_at: String,
    pub kind: String,
    pub title: String,
    pub message: String,
    pub sender_name: String,
    /// Why the caller received it: `student`, `parent`, `teacher`
    /// or `assistant`.
    pub recipient_kind: String,
    /// First in-app read; null while unread.
    pub read_at: Option<String>,
    pub created_at: String,
}

/// Mark-read receipt: the broadcast id and its first-read time
/// (marking twice keeps the first time).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastReadReceipt {
    pub id: String,
    pub read_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct BroadcastPageQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct BroadcastInboxQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// True keeps only broadcasts the caller has not read yet.
    pub unread_only: Option<bool>,
}

fn session_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SESSION_NOT_FOUND",
        "Class session not found.",
    )
}

fn broadcast_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "BROADCAST_NOT_FOUND",
        "Broadcast not found.",
    )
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

/// Requires the broadcast-send permission, a center scope and a
/// sender matrix role; returns the caller and their center id.
async fn require_broadcast_sender(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(Authorized, String), ApiError> {
    let caller = rbac::require_permission(state, headers, "coordinator:broadcast-send").await?;
    let center_id = require_center(&caller)?;
    if !can_send_broadcast(&caller_roles(state, &caller).await?) {
        return Err(permission_denied());
    }
    Ok((caller, center_id))
}

/// `POST /api/v1/coordinator/sessions/{id}/broadcast` — one-click
/// urgent broadcast to the whole class of one session. The
/// recipient snapshot (active students, their linked parents, the
/// effective teacher/assistant) is stored with the message;
/// delivery is in-app inbox only until the phase-9 notification
/// channel exists.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/sessions/{id}/broadcast",
    tag = "coordinator",
    description = "Send an urgent class broadcast for one session (FR-COORD-SHIFT-03): kind room_change/online_link/teacher_late/schedule_change/general, title 1-160 and message 1-2000 characters after trimming. Recipients are snapshotted at send time: actively enrolled students of the session's class, their actively linked parents in the same center and the effective teacher/assistant (session assignment, else class assignment), deduplicated per account (student > parent > teacher > assistant) with the sender excluded; inactive accounts receive nothing. Delivery is the in-app inbox only in this slice (no Zalo/SMS/push until the phase-9 channel); recipients read via GET /api/v1/coordinator/broadcasts. A session of another center answers SESSION_NOT_FOUND, a cancelled session SESSION_CANCELLED. Requires permission coordinator:broadcast-send (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(("id" = String, Path, description = "Class session id")),
    request_body = SendBroadcastRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Sent broadcast with recipient count", body = Envelope<ClassBroadcast>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn send_broadcast(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(body): Json<SendBroadcastRequest>,
) -> Result<Json<Envelope<ClassBroadcast>>, ApiError> {
    let (caller, center_id) = require_broadcast_sender(&state, &headers).await?;
    let validated = validate_broadcast(&body.kind, &body.title, &body.message)?;
    if uuid::Uuid::parse_str(session_id.trim()).is_err() {
        return Err(session_not_found());
    }
    let mut tx = state.pool.begin().await?;
    // Lock the session row so a concurrent cancel cannot slip
    // between the status check and the snapshot.
    let session = sqlx::query(
        "SELECT s.class_id::text AS class_id, s.status, \
             c.code AS class_code, c.name AS class_name, \
             COALESCE(s.teacher_id, c.teacher_id)::text AS teacher_id, \
             COALESCE(s.assistant_id, c.assistant_id)::text AS assistant_id \
         FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id AND c.deleted_at IS NULL \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL \
         FOR UPDATE OF s",
    )
    .bind(session_id.trim())
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(session) = session else {
        return Err(session_not_found());
    };
    if session.try_get::<String, _>("status")? == "cancelled" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "SESSION_CANCELLED",
            "Class session has been cancelled.",
        ));
    }
    let class_id: String = session.try_get("class_id")?;
    let class_code: String = session.try_get("class_code")?;
    let class_name: String = session.try_get("class_name")?;
    let teacher_id: Option<String> = session.try_get("teacher_id")?;
    let assistant_id: Option<String> = session.try_get("assistant_id")?;

    // Recipient candidates: active students, their linked parents,
    // then the effective teacher/assistant. Only active accounts
    // of this center receive the broadcast.
    let candidate_rows = sqlx::query(
        "SELECT e.student_id::text AS user_id, 'student' AS kind \
         FROM enrollments e \
         JOIN users u ON u.id = e.student_id \
         WHERE e.class_id = $1::uuid AND e.center_id = $2::uuid \
           AND e.status = 'active' AND e.deleted_at IS NULL \
           AND u.center_id = $2::uuid AND u.status = 'active' \
         UNION ALL \
         SELECT l.parent_user_id::text, 'parent' \
         FROM parent_student_links l \
         JOIN enrollments e ON e.student_id = l.student_user_id \
           AND e.class_id = $1::uuid AND e.center_id = $2::uuid \
           AND e.status = 'active' AND e.deleted_at IS NULL \
         JOIN users u ON u.id = l.parent_user_id \
         WHERE l.center_id = $2::uuid AND l.deleted_at IS NULL \
           AND u.center_id = $2::uuid AND u.status = 'active' \
         UNION ALL \
         SELECT u.id::text, 'teacher' FROM users u \
         WHERE u.id = $3::uuid AND u.center_id = $2::uuid \
           AND u.status = 'active' \
         UNION ALL \
         SELECT u.id::text, 'assistant' FROM users u \
         WHERE u.id = $4::uuid AND u.center_id = $2::uuid \
           AND u.status = 'active'",
    )
    .bind(&class_id)
    .bind(&center_id)
    .bind(&teacher_id)
    .bind(&assistant_id)
    .fetch_all(&mut *tx)
    .await?;
    let mut candidates = Vec::with_capacity(candidate_rows.len());
    for row in &candidate_rows {
        let user_id: String = row.try_get("user_id")?;
        let kind: String = row.try_get("kind")?;
        if let Some(kind) = RecipientKind::parse(&kind) {
            candidates.push((user_id, kind));
        }
    }
    let recipients = dedupe_recipients(candidates, caller.user_id());

    let broadcast = sqlx::query(
        "INSERT INTO broadcasts \
             (center_id, session_id, class_id, kind, title, message, \
              sender_id, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, \
                 $7::uuid, $7::uuid, $7::uuid) \
         RETURNING id::text AS id, created_at::text AS created_at",
    )
    .bind(&center_id)
    .bind(session_id.trim())
    .bind(&class_id)
    .bind(validated.kind.as_str())
    .bind(&validated.title)
    .bind(&validated.message)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    let broadcast_id: String = broadcast.try_get("id")?;
    let created_at: String = broadcast.try_get("created_at")?;
    for (user_id, kind) in &recipients {
        sqlx::query(
            "INSERT INTO broadcast_recipients \
                 (center_id, broadcast_id, recipient_user_id, \
                  recipient_kind, created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid, $5::uuid)",
        )
        .bind(&center_id)
        .bind(&broadcast_id)
        .bind(user_id)
        .bind(kind.as_str())
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "coordinator.broadcast_sent",
        "broadcast",
        &broadcast_id,
    )
    .await?;
    let sender_name: String = sqlx::query_scalar("SELECT full_name FROM users WHERE id = $1::uuid")
        .bind(caller.user_id())
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Envelope::ok(ClassBroadcast {
        id: broadcast_id,
        session_id: session_id.trim().to_string(),
        class_id,
        class_code,
        class_name,
        kind: validated.kind.as_str().to_string(),
        title: validated.title,
        message: validated.message,
        sender_id: caller.user_id().to_string(),
        sender_name,
        recipient_count: i64::try_from(recipients.len()).unwrap_or(i64::MAX),
        read_count: 0,
        created_at,
    }))
}

/// `GET /api/v1/coordinator/sessions/{id}/broadcasts` — broadcast
/// history of one session for the sender side, newest first,
/// paginated 20 by default.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/sessions/{id}/broadcasts",
    tag = "coordinator",
    description = "Broadcast history of one session, newest first, with recipient snapshot size and in-app read count per broadcast; paginated page/perPage (default 20, max 100). A session of another center answers SESSION_NOT_FOUND. Requires permission coordinator:broadcast-send (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(("id" = String, Path, description = "Class session id"), BroadcastPageQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Session broadcast history page", body = Envelope<Vec<ClassBroadcast>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_session_broadcasts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Query(query): Query<BroadcastPageQuery>,
) -> Result<Json<Envelope<Vec<ClassBroadcast>>>, ApiError> {
    let (_caller, center_id) = require_broadcast_sender(&state, &headers).await?;
    if uuid::Uuid::parse_str(session_id.trim()).is_err() {
        return Err(session_not_found());
    }
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM class_sessions \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL)",
    )
    .bind(session_id.trim())
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    if !exists {
        return Err(session_not_found());
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM broadcasts \
         WHERE session_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(session_id.trim())
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(
        "SELECT b.id::text AS id, b.session_id::text AS session_id, \
             b.class_id::text AS class_id, c.code AS class_code, \
             c.name AS class_name, b.kind, b.title, b.message, \
             b.sender_id::text AS sender_id, u.full_name AS sender_name, \
             b.created_at::text AS created_at, \
             counts.recipient_count, counts.read_count \
         FROM broadcasts b \
         JOIN classes c ON c.id = b.class_id \
         JOIN users u ON u.id = b.sender_id \
         LEFT JOIN LATERAL ( \
             SELECT count(*) AS recipient_count, \
                 count(*) FILTER (WHERE br.read_at IS NOT NULL) AS read_count \
             FROM broadcast_recipients br \
             WHERE br.broadcast_id = b.id AND br.deleted_at IS NULL \
         ) counts ON true \
         WHERE b.session_id = $1::uuid AND b.center_id = $2::uuid \
           AND b.deleted_at IS NULL \
         ORDER BY b.created_at DESC, b.id DESC \
         LIMIT $3 OFFSET $4",
    )
    .bind(session_id.trim())
    .bind(&center_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(ClassBroadcast {
            id: row.try_get("id")?,
            session_id: row.try_get("session_id")?,
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            kind: row.try_get("kind")?,
            title: row.try_get("title")?,
            message: row.try_get("message")?,
            sender_id: row.try_get("sender_id")?,
            sender_name: row.try_get("sender_name")?,
            recipient_count: row.try_get("recipient_count")?,
            read_count: row.try_get("read_count")?,
            created_at: row.try_get("created_at")?,
        });
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `GET /api/v1/coordinator/broadcasts` — the caller's own
/// broadcast inbox, newest first, paginated 20 by default.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/broadcasts",
    tag = "coordinator",
    description = "The caller's own class broadcast inbox (only broadcasts snapshotted to the caller as student, linked parent, teacher or assistant), newest first; optional unreadOnly=true keeps unread ones; paginated page/perPage (default 20, max 100). Requires permission coordinator:broadcast-read.",
    params(BroadcastInboxQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Broadcast inbox page", body = Envelope<Vec<InboxBroadcast>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_broadcast_inbox(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BroadcastInboxQuery>,
) -> Result<Json<Envelope<Vec<InboxBroadcast>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "coordinator:broadcast-read").await?;
    let center_id = require_center(&caller)?;
    let unread_only = query.unread_only.unwrap_or(false);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM broadcast_recipients br \
         JOIN broadcasts b ON b.id = br.broadcast_id \
             AND b.deleted_at IS NULL \
         WHERE br.recipient_user_id = $1::uuid \
           AND br.center_id = $2::uuid AND br.deleted_at IS NULL \
           AND (NOT $3 OR br.read_at IS NULL)",
    )
    .bind(caller.user_id())
    .bind(&center_id)
    .bind(unread_only)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(
        "SELECT b.id::text AS id, b.session_id::text AS session_id, \
             b.class_id::text AS class_id, c.code AS class_code, \
             c.name AS class_name, s.starts_at::text AS session_starts_at, \
             b.kind, b.title, b.message, u.full_name AS sender_name, \
             br.recipient_kind, br.read_at::text AS read_at, \
             b.created_at::text AS created_at \
         FROM broadcast_recipients br \
         JOIN broadcasts b ON b.id = br.broadcast_id \
             AND b.deleted_at IS NULL \
         JOIN classes c ON c.id = b.class_id \
         JOIN class_sessions s ON s.id = b.session_id \
         JOIN users u ON u.id = b.sender_id \
         WHERE br.recipient_user_id = $1::uuid \
           AND br.center_id = $2::uuid AND br.deleted_at IS NULL \
           AND (NOT $3 OR br.read_at IS NULL) \
         ORDER BY b.created_at DESC, b.id DESC \
         LIMIT $4 OFFSET $5",
    )
    .bind(caller.user_id())
    .bind(&center_id)
    .bind(unread_only)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(InboxBroadcast {
            id: row.try_get("id")?,
            session_id: row.try_get("session_id")?,
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            session_starts_at: row.try_get("session_starts_at")?,
            kind: row.try_get("kind")?,
            title: row.try_get("title")?,
            message: row.try_get("message")?,
            sender_name: row.try_get("sender_name")?,
            recipient_kind: row.try_get("recipient_kind")?,
            read_at: row.try_get("read_at")?,
            created_at: row.try_get("created_at")?,
        });
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `PUT /api/v1/coordinator/broadcasts/{id}/read` — mark one inbox
/// broadcast read; idempotent, the first read time wins.
#[utoipa::path(
    put,
    path = "/api/v1/coordinator/broadcasts/{id}/read",
    tag = "coordinator",
    description = "Mark one broadcast in the caller's own inbox as read; idempotent (the first read time is kept). A broadcast not snapshotted to the caller answers BROADCAST_NOT_FOUND. Requires permission coordinator:broadcast-read.",
    params(("id" = String, Path, description = "Broadcast id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Read receipt", body = Envelope<BroadcastReadReceipt>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn mark_broadcast_read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(broadcast_id): Path<String>,
) -> Result<Json<Envelope<BroadcastReadReceipt>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "coordinator:broadcast-read").await?;
    let center_id = require_center(&caller)?;
    if uuid::Uuid::parse_str(broadcast_id.trim()).is_err() {
        return Err(broadcast_not_found());
    }
    let read_at: Option<String> = sqlx::query_scalar(
        "UPDATE broadcast_recipients br \
         SET read_at = COALESCE(br.read_at, now()), \
             updated_at = now(), updated_by = $1::uuid \
         FROM broadcasts b \
         WHERE b.id = br.broadcast_id AND b.deleted_at IS NULL \
           AND br.broadcast_id = $2::uuid \
           AND br.recipient_user_id = $1::uuid \
           AND br.center_id = $3::uuid AND br.deleted_at IS NULL \
         RETURNING br.read_at::text",
    )
    .bind(caller.user_id())
    .bind(broadcast_id.trim())
    .bind(&center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(read_at) = read_at else {
        return Err(broadcast_not_found());
    };
    Ok(Envelope::ok(BroadcastReadReceipt {
        id: broadcast_id.trim().to_string(),
        read_at,
    }))
}

// ---------------------------------------------------------------------
// Student care logs and churn intervention queue (FR-COORD-CARE-01/02)
// ---------------------------------------------------------------------

/// Roles that work the churn queue and care logs for the whole
/// center (RBAC matrix section 3.4 care-logs rows); same
/// matrix-role precedence as the today board and broadcasts.
/// TEACHER class-scope care notes and PARENT shared content wait
/// for their own slices.
const CARE_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Note/agreed-action caps, mirrored by the CHECK constraints in
/// migration 0032 so a stored care log stays readable in the
/// history list.
const MAX_CARE_NOTE_CHARS: usize = 2000;
const MAX_CARE_AGREED_ACTION_CHARS: usize = 1000;
/// Churn radar thresholds (FR-COORD-CARE-01): this many consecutive
/// unexcused absences among the most recent marked sessions, or
/// this many overdue published assignments without a submission,
/// puts an actively enrolled student in the intervention queue at
/// CRITICAL severity. Named constants, not per-center
/// configuration: no operations settings table exists yet, like
/// the watchdog threshold.
const CHURN_CONSECUTIVE_ABSENCE_THRESHOLD: i64 = 2;
const CHURN_MISSING_ASSIGNMENT_THRESHOLD: i64 = 3;

/// Who the coordinator actually reached during outreach.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ContactedParty {
    Student,
    Parent,
}

impl ContactedParty {
    fn as_str(self) -> &'static str {
        match self {
            ContactedParty::Student => "student",
            ContactedParty::Parent => "parent",
        }
    }

    fn parse(raw: &str) -> Result<Self, ApiError> {
        match raw.trim().to_lowercase().as_str() {
            "student" => Ok(ContactedParty::Student),
            "parent" => Ok(ContactedParty::Parent),
            _ => Err(ApiError::validation(
                "contactedParty must be student or parent.",
            )),
        }
    }
}

/// Classified reason behind the churn risk, as reported during
/// outreach; `other` is the free-form fallback explained in the
/// note.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CareReasonCategory {
    Illness,
    ExamBusy,
    PaceTooFast,
    WorkShift,
    Other,
}

impl CareReasonCategory {
    fn as_str(self) -> &'static str {
        match self {
            CareReasonCategory::Illness => "illness",
            CareReasonCategory::ExamBusy => "exam_busy",
            CareReasonCategory::PaceTooFast => "pace_too_fast",
            CareReasonCategory::WorkShift => "work_shift",
            CareReasonCategory::Other => "other",
        }
    }

    fn parse(raw: &str) -> Result<Self, ApiError> {
        match raw.trim().to_lowercase().as_str() {
            "illness" => Ok(CareReasonCategory::Illness),
            "exam_busy" => Ok(CareReasonCategory::ExamBusy),
            "pace_too_fast" => Ok(CareReasonCategory::PaceTooFast),
            "work_shift" => Ok(CareReasonCategory::WorkShift),
            "other" => Ok(CareReasonCategory::Other),
            _ => Err(ApiError::validation(
                "reasonCategory must be illness, exam_busy, pace_too_fast, \
                 work_shift or other.",
            )),
        }
    }
}

/// One validated care log ready to store: parsed enums plus
/// trimmed, non-empty, length-capped note and agreed action and an
/// optional follow-up timestamp.
struct ValidatedCareLog {
    contacted_party: ContactedParty,
    reason_category: CareReasonCategory,
    note: String,
    agreed_action: String,
    next_follow_up_at: Option<String>,
}

fn validate_care_log(
    contacted_party: &str,
    reason_category: &str,
    note: &str,
    agreed_action: &str,
    next_follow_up_at: Option<&str>,
) -> Result<ValidatedCareLog, ApiError> {
    let contacted_party = ContactedParty::parse(contacted_party)?;
    let reason_category = CareReasonCategory::parse(reason_category)?;
    let note = note.trim();
    if note.is_empty() || note.chars().count() > MAX_CARE_NOTE_CHARS {
        return Err(ApiError::validation(
            "note must be between 1 and 2000 characters.",
        ));
    }
    let agreed_action = agreed_action.trim();
    if agreed_action.is_empty() || agreed_action.chars().count() > MAX_CARE_AGREED_ACTION_CHARS {
        return Err(ApiError::validation(
            "agreedAction must be between 1 and 1000 characters.",
        ));
    }
    // An empty follow-up means "no appointment" (form convenience);
    // a present one must carry an offset so the reminder moment is
    // unambiguous. PostgreSQL parses it for storage; this shape
    // check only keeps a malformed value a validation error
    // instead of a database error.
    let next_follow_up_at = match next_follow_up_at.map(str::trim) {
        None | Some("") => None,
        Some(value) if is_iso_timestamp(value) => Some(value.to_string()),
        Some(_) => {
            return Err(ApiError::validation(
                "nextFollowUpAt must be an ISO-8601 timestamp with offset.",
            ))
        }
    };
    Ok(ValidatedCareLog {
        contacted_party,
        reason_category,
        note: note.to_string(),
        agreed_action: agreed_action.to_string(),
        next_follow_up_at,
    })
}

/// Shape check for an ISO-8601 timestamp with offset
/// (`2026-12-20T09:00:00+07:00` or `...Z`), same rule as the
/// assignment deadline validator.
fn is_iso_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    // YYYY-MM-DDTHH:MM with optional :SS, then Z or +HH:MM / -HH:MM.
    if bytes.len() < 17 {
        return false;
    }
    let digit = |index: usize| bytes.get(index).is_some_and(u8::is_ascii_digit);
    let shape = digit(0)
        && digit(1)
        && digit(2)
        && digit(3)
        && bytes.get(4) == Some(&b'-')
        && digit(5)
        && digit(6)
        && bytes.get(7) == Some(&b'-')
        && digit(8)
        && digit(9)
        && bytes.get(10) == Some(&b'T')
        && digit(11)
        && digit(12)
        && bytes.get(13) == Some(&b':')
        && digit(14)
        && digit(15);
    if !shape {
        return false;
    }
    let rest = &value[16..];
    let rest = rest.strip_prefix(':').map_or(rest, |after_colon| {
        // Optional seconds: exactly two digits before the offset.
        if after_colon.len() >= 2 && after_colon.as_bytes()[..2].iter().all(u8::is_ascii_digit) {
            &after_colon[2..]
        } else {
            rest
        }
    });
    if rest == "Z" {
        return true;
    }
    let offset = rest.as_bytes();
    offset.len() == 6
        && matches!(offset.first(), Some(b'+' | b'-'))
        && offset.get(1).is_some_and(u8::is_ascii_digit)
        && offset.get(2).is_some_and(u8::is_ascii_digit)
        && offset.get(3) == Some(&b':')
        && offset.get(4).is_some_and(u8::is_ascii_digit)
        && offset.get(5).is_some_and(u8::is_ascii_digit)
}

/// Why a student is in the churn intervention queue. A student can
/// carry both reasons at once; either one alone is already
/// CRITICAL (FR-COORD-CARE-01 red flag).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ChurnReason {
    ConsecutiveAbsences,
    MissingAssignments,
}

impl ChurnReason {
    fn as_str(self) -> &'static str {
        match self {
            ChurnReason::ConsecutiveAbsences => "consecutive_absences",
            ChurnReason::MissingAssignments => "missing_assignments",
        }
    }
}

/// Pure churn classification over the two radar metrics: the
/// leading run of unexcused absences among the most recent marked
/// sessions and the count of overdue published assignments without
/// a submission. Thresholds are inclusive; below both, the student
/// stays out of the queue.
fn churn_reasons(
    consecutive_absence_count: i64,
    missing_assignment_count: i64,
) -> Vec<ChurnReason> {
    let mut reasons = Vec::new();
    if consecutive_absence_count >= CHURN_CONSECUTIVE_ABSENCE_THRESHOLD {
        reasons.push(ChurnReason::ConsecutiveAbsences);
    }
    if missing_assignment_count >= CHURN_MISSING_ASSIGNMENT_THRESHOLD {
        reasons.push(ChurnReason::MissingAssignments);
    }
    reasons
}

/// Whether the caller holds a care role at all.
fn can_work_care(roles: &[String]) -> bool {
    roles.iter().any(|role| CARE_ROLES.contains(&role.as_str()))
}

/// Record-care-log request body.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateCareLogRequest {
    /// Student the outreach was about; must be an active STUDENT
    /// account of the caller's center.
    pub student_id: String,
    /// `student` or `parent`.
    pub contacted_party: String,
    /// `illness`, `exam_busy`, `pace_too_fast`, `work_shift` or
    /// `other`.
    pub reason_category: String,
    /// What was learned during outreach, 1-2000 characters after
    /// trimming.
    pub note: String,
    /// The agreed next step, 1-1000 characters after trimming.
    pub agreed_action: String,
    /// Optional follow-up appointment, ISO-8601 with offset.
    pub next_follow_up_at: Option<String>,
}

/// One recorded care log, as the coordinator side sees it.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct StudentCareLog {
    pub id: String,
    pub student_id: String,
    pub student_name: String,
    /// `student` or `parent`.
    pub contacted_party: String,
    /// `illness`, `exam_busy`, `pace_too_fast`, `work_shift` or
    /// `other`.
    pub reason_category: String,
    pub note: String,
    pub agreed_action: String,
    /// Follow-up appointment; null when none was agreed.
    pub next_follow_up_at: Option<String>,
    pub created_by: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
}

/// One actively enrolled class of a queue student.
#[derive(Serialize, Deserialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CareQueueClass {
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
}

/// One student in the churn intervention queue, computed on read:
/// the reasons that flagged them, the underlying radar metrics and
/// the latest care log with its follow-up appointment.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CareQueueItem {
    pub student_id: String,
    pub student_name: String,
    pub student_email: String,
    /// Planned/ongoing classes the student is actively enrolled in.
    pub classes: Vec<CareQueueClass>,
    /// Always `CRITICAL` in this slice: either radar reason alone
    /// is the red flag of FR-COORD-CARE-01.
    pub severity: String,
    /// `consecutive_absences` and/or `missing_assignments`.
    pub reasons: Vec<String>,
    /// Leading run of unexcused absences among the most recent
    /// marked sessions of actively enrolled classes (present, late
    /// or excused breaks the run; unmarked sessions do not count).
    pub consecutive_absence_count: i64,
    /// Published assignments of actively enrolled classes whose
    /// deadline passed after enrollment without a live submission.
    pub missing_assignment_count: i64,
    /// Start of the most recent marked session when it was an
    /// unexcused absence; null otherwise.
    pub last_absent_session_at: Option<String>,
    /// Earliest deadline among the missing assignments; null when
    /// none are missing.
    pub oldest_missing_assignment_due_at: Option<String>,
    /// Latest care log time; null when outreach was never recorded.
    pub last_care_log_at: Option<String>,
    /// Who the latest care log contacted; null with no care log.
    pub last_contacted_party: Option<String>,
    /// Reason category of the latest care log; null with no log.
    pub last_reason_category: Option<String>,
    /// Follow-up appointment of the latest care log; null when
    /// none was agreed.
    pub next_follow_up_at: Option<String>,
    /// True when that follow-up appointment is already past.
    pub follow_up_overdue: bool,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct CarePageQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

fn student_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "STUDENT_NOT_FOUND",
        "Student not found.",
    )
}

/// Requires the given care permission, a center scope and a care
/// matrix role; returns the caller and their center id.
async fn require_care(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<(Authorized, String), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    if !can_work_care(&caller_roles(state, &caller).await?) {
        return Err(permission_denied());
    }
    Ok((caller, center_id))
}

/// `POST /api/v1/coordinator/care-logs` — record one outreach in
/// the student's care history, with the audit row in the same
/// transaction.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/care-logs",
    tag = "coordinator",
    description = "Record a student care log after outreach (FR-COORD-CARE-02): contactedParty student/parent, reasonCategory illness/exam_busy/pace_too_fast/work_shift/other, note 1-2000 and agreedAction 1-1000 characters after trimming, optional nextFollowUpAt ISO-8601 with offset. The student must be an active STUDENT account of the caller's center; a missing or other-center student answers STUDENT_NOT_FOUND, a same-center account that is not an active student VALIDATION_FAILED. No Zalo/SMS follow-up reminder is sent yet (phase-9 channel); the appointment surfaces in the care queue. Requires permission coordinator:care-write (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    request_body = CreateCareLogRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Recorded care log", body = Envelope<StudentCareLog>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_care_log(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateCareLogRequest>,
) -> Result<Json<Envelope<StudentCareLog>>, ApiError> {
    let (caller, center_id) = require_care(&state, &headers, "coordinator:care-write").await?;
    let validated = validate_care_log(
        &body.contacted_party,
        &body.reason_category,
        &body.note,
        &body.agreed_action,
        body.next_follow_up_at.as_deref(),
    )?;
    let student_id = body.student_id.trim();
    if uuid::Uuid::parse_str(student_id).is_err() {
        return Err(student_not_found());
    }
    let mut tx = state.pool.begin().await?;
    // Same student rule as enrollment: a missing or other-center
    // account answers STUDENT_NOT_FOUND like a missing record,
    // while a same-center account that is not an active student is
    // a plain validation error. FOR SHARE keeps the account row
    // stable until the log is written.
    let student = sqlx::query(
        "SELECT u.full_name, u.status, EXISTS( \
             SELECT 1 FROM user_roles ur \
             JOIN roles r ON r.id = ur.role_id \
             WHERE ur.user_id = u.id AND r.code = 'STUDENT') AS is_student \
         FROM users u \
         WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
         FOR SHARE OF u",
    )
    .bind(student_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(student) = student else {
        return Err(student_not_found());
    };
    let student_name: String = student.try_get("full_name")?;
    let student_status: String = student.try_get("status")?;
    let is_student: bool = student.try_get("is_student")?;
    if student_status != "active" || !is_student {
        return Err(ApiError::validation(
            "studentId must be an active student of this center.",
        ));
    }
    let log = sqlx::query(
        "INSERT INTO student_care_logs \
             (center_id, student_id, contacted_party, reason_category, \
              note, agreed_action, next_follow_up_at, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7::timestamptz, $8::uuid, $8::uuid) \
         RETURNING id::text AS id, created_at::text AS created_at, \
             next_follow_up_at::text AS next_follow_up_at",
    )
    .bind(&center_id)
    .bind(student_id)
    .bind(validated.contacted_party.as_str())
    .bind(validated.reason_category.as_str())
    .bind(&validated.note)
    .bind(&validated.agreed_action)
    .bind(&validated.next_follow_up_at)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    let log_id: String = log.try_get("id")?;
    let created_at: String = log.try_get("created_at")?;
    let next_follow_up_at: Option<String> = log.try_get("next_follow_up_at")?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "coordinator.care_log_created",
        "student_care_log",
        &log_id,
    )
    .await?;
    let created_by_name: String =
        sqlx::query_scalar("SELECT full_name FROM users WHERE id = $1::uuid")
            .bind(caller.user_id())
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(Envelope::ok(StudentCareLog {
        id: log_id,
        student_id: student_id.to_string(),
        student_name,
        contacted_party: validated.contacted_party.as_str().to_string(),
        reason_category: validated.reason_category.as_str().to_string(),
        note: validated.note,
        agreed_action: validated.agreed_action,
        next_follow_up_at,
        created_by: Some(caller.user_id().to_string()),
        created_by_name: Some(created_by_name),
        created_at,
    }))
}

/// `GET /api/v1/coordinator/students/{id}/care-history` — the
/// student's care history, newest first, paginated 20 by default.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/students/{id}/care-history",
    tag = "coordinator",
    description = "Care history of one student of the caller's center, newest first; paginated page/perPage (default 20, max 100). A student of another center, without the STUDENT role, or missing answers STUDENT_NOT_FOUND; history stays readable after the account is deactivated. Requires permission coordinator:care-read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(("id" = String, Path, description = "Student user id"), CarePageQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Care history page", body = Envelope<Vec<StudentCareLog>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_care_history(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(student_id): Path<String>,
    Query(query): Query<CarePageQuery>,
) -> Result<Json<Envelope<Vec<StudentCareLog>>>, ApiError> {
    let (_caller, center_id) = require_care(&state, &headers, "coordinator:care-read").await?;
    let student_id = student_id.trim();
    if uuid::Uuid::parse_str(student_id).is_err() {
        return Err(student_not_found());
    }
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id AND r.code = 'STUDENT' \
         WHERE u.id = $1::uuid AND u.center_id = $2::uuid)",
    )
    .bind(student_id)
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    if !exists {
        return Err(student_not_found());
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM student_care_logs \
         WHERE student_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(student_id)
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(
        "SELECT cl.id::text AS id, cl.student_id::text AS student_id, \
             s.full_name AS student_name, cl.contacted_party, \
             cl.reason_category, cl.note, cl.agreed_action, \
             cl.next_follow_up_at::text AS next_follow_up_at, \
             cl.created_by::text AS created_by, \
             cb.full_name AS created_by_name, \
             cl.created_at::text AS created_at \
         FROM student_care_logs cl \
         JOIN users s ON s.id = cl.student_id \
         LEFT JOIN users cb ON cb.id = cl.created_by \
         WHERE cl.student_id = $1::uuid AND cl.center_id = $2::uuid \
           AND cl.deleted_at IS NULL \
         ORDER BY cl.created_at DESC, cl.id DESC \
         LIMIT $3 OFFSET $4",
    )
    .bind(student_id)
    .bind(&center_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(StudentCareLog {
            id: row.try_get("id")?,
            student_id: row.try_get("student_id")?,
            student_name: row.try_get("student_name")?,
            contacted_party: row.try_get("contacted_party")?,
            reason_category: row.try_get("reason_category")?,
            note: row.try_get("note")?,
            agreed_action: row.try_get("agreed_action")?,
            next_follow_up_at: row.try_get("next_follow_up_at")?,
            created_by: row.try_get("created_by")?,
            created_by_name: row.try_get("created_by_name")?,
            created_at: row.try_get("created_at")?,
        });
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// Shared churn-queue read model: actively enrolled students of
/// planned/ongoing classes with their two radar metrics, latest
/// care log and class list, filtered to the CRITICAL thresholds.
/// Parameters: $1 center id, $2 absence threshold, $3 missing
/// assignment threshold. The absence streak counts the leading
/// unexcused absences among the most recent marked sessions that
/// already started (cancelled sessions excluded; present, late or
/// excused breaks the run; a session nobody marked does not count
/// either way). Missing assignments are published, past their
/// deadline, due after the student enrolled, and without a live
/// submission.
const CARE_QUEUE_CTE: &str = "WITH candidates AS ( \
         SELECT DISTINCT u.id AS student_id, \
             u.full_name AS student_name, u.email AS student_email \
         FROM users u \
         JOIN enrollments e ON e.student_id = u.id \
             AND e.center_id = $1::uuid AND e.status = 'active' \
             AND e.deleted_at IS NULL \
         JOIN classes c ON c.id = e.class_id \
             AND c.center_id = $1::uuid AND c.deleted_at IS NULL \
             AND c.status IN ('planned', 'ongoing') \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id AND r.code = 'STUDENT' \
         WHERE u.center_id = $1::uuid AND u.status = 'active' \
     ), metrics AS ( \
         SELECT cand.student_id, cand.student_name, cand.student_email, \
             att.consecutive_absence_count, att.last_absent_session_at, \
             miss.missing_assignment_count, \
             miss.oldest_missing_assignment_due_at, \
             care.last_care_log_at, care.last_contacted_party, \
             care.last_reason_category, care.next_follow_up_at, \
             care.follow_up_overdue, cls.classes \
         FROM candidates cand \
         LEFT JOIN LATERAL ( \
             WITH ranked AS ( \
                 SELECT sa.status, s.starts_at, \
                     row_number() OVER ( \
                         ORDER BY s.starts_at DESC, sa.marked_at DESC, \
                             sa.id DESC) AS rn \
                 FROM student_attendance sa \
                 JOIN class_sessions s ON s.id = sa.session_id \
                     AND s.center_id = $1::uuid \
                     AND s.deleted_at IS NULL \
                     AND s.status <> 'cancelled' \
                     AND s.starts_at <= now() \
                 JOIN enrollments e ON e.class_id = sa.class_id \
                     AND e.student_id = sa.student_id \
                     AND e.center_id = $1::uuid \
                     AND e.status = 'active' AND e.deleted_at IS NULL \
                 JOIN classes c ON c.id = sa.class_id \
                     AND c.center_id = $1::uuid \
                     AND c.deleted_at IS NULL \
                     AND c.status IN ('planned', 'ongoing') \
                 WHERE sa.student_id = cand.student_id \
                   AND sa.center_id = $1::uuid \
                   AND sa.deleted_at IS NULL \
             ) \
             SELECT COALESCE( \
                     (SELECT min(rn) - 1 FROM ranked \
                      WHERE status <> 'absent'), \
                     (SELECT count(*) FROM ranked)) \
                     AS consecutive_absence_count, \
                 (SELECT starts_at FROM ranked \
                  WHERE rn = 1 AND status = 'absent') \
                     AS last_absent_session_at \
         ) att ON true \
         LEFT JOIN LATERAL ( \
             SELECT count(*) AS missing_assignment_count, \
                 min(a.due_at) AS oldest_missing_assignment_due_at \
             FROM assignments a \
             JOIN enrollments e ON e.class_id = a.class_id \
                 AND e.student_id = cand.student_id \
                 AND e.center_id = $1::uuid \
                 AND e.status = 'active' AND e.deleted_at IS NULL \
             JOIN classes c ON c.id = a.class_id \
                 AND c.center_id = $1::uuid \
                 AND c.deleted_at IS NULL \
                 AND c.status IN ('planned', 'ongoing') \
             WHERE a.center_id = $1::uuid AND a.deleted_at IS NULL \
               AND a.status = 'published' \
               AND a.due_at IS NOT NULL AND a.due_at < now() \
               AND a.due_at >= e.enrolled_at \
               AND NOT EXISTS ( \
                   SELECT 1 FROM assignment_submissions sub \
                   WHERE sub.assignment_id = a.id \
                     AND sub.student_id = cand.student_id \
                     AND sub.center_id = $1::uuid \
                     AND sub.deleted_at IS NULL) \
         ) miss ON true \
         LEFT JOIN LATERAL ( \
             SELECT cl.created_at AS last_care_log_at, \
                 cl.contacted_party AS last_contacted_party, \
                 cl.reason_category AS last_reason_category, \
                 cl.next_follow_up_at, \
                 (cl.next_follow_up_at IS NOT NULL \
                     AND cl.next_follow_up_at < now()) \
                     AS follow_up_overdue \
             FROM student_care_logs cl \
             WHERE cl.student_id = cand.student_id \
               AND cl.center_id = $1::uuid \
               AND cl.deleted_at IS NULL \
             ORDER BY cl.created_at DESC, cl.id DESC \
             LIMIT 1 \
         ) care ON true \
         LEFT JOIN LATERAL ( \
             SELECT COALESCE(jsonb_agg( \
                     jsonb_build_object( \
                         'classId', c.id::text, \
                         'classCode', c.code, \
                         'className', c.name) \
                     ORDER BY c.code), '[]'::jsonb) AS classes \
             FROM enrollments e \
             JOIN classes c ON c.id = e.class_id \
                 AND c.center_id = $1::uuid \
                 AND c.deleted_at IS NULL \
                 AND c.status IN ('planned', 'ongoing') \
             WHERE e.student_id = cand.student_id \
               AND e.center_id = $1::uuid \
               AND e.status = 'active' AND e.deleted_at IS NULL \
         ) cls ON true \
     ), queue AS ( \
         SELECT * FROM metrics \
         WHERE consecutive_absence_count >= $2 \
            OR missing_assignment_count >= $3 \
     ) ";

/// `GET /api/v1/coordinator/care-queue` — the churn intervention
/// queue, computed on read, paginated 20 by default. Students with
/// both reasons come first, then overdue follow-ups, then the
/// largest missing-assignment and absence counts.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/care-queue",
    tag = "coordinator",
    description = "Churn intervention queue computed on read (FR-COORD-CARE-01): actively enrolled students of planned/ongoing classes flagged CRITICAL when the leading run of unexcused absences among their most recent marked sessions reaches 2 (cancelled sessions excluded; present, late or excused breaks the run; unmarked sessions do not count) and/or at least 3 published assignments are past deadline (due after enrollment) without a live submission. Each item carries the reasons, both metrics, the latest care log and its follow-up appointment with an overdue flag; no queue state is stored and no Zalo/SMS reminder is sent yet. Sorted both-reasons first, then overdue follow-ups, missing count and absence streak; paginated page/perPage (default 20, max 100). Requires permission coordinator:care-read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(CarePageQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Care queue page", body = Envelope<Vec<CareQueueItem>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_care_queue(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CarePageQuery>,
) -> Result<Json<Envelope<Vec<CareQueueItem>>>, ApiError> {
    let (_caller, center_id) = require_care(&state, &headers, "coordinator:care-read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "{CARE_QUEUE_CTE}SELECT count(*) FROM queue"
    )))
    .bind(&center_id)
    .bind(CHURN_CONSECUTIVE_ABSENCE_THRESHOLD)
    .bind(CHURN_MISSING_ASSIGNMENT_THRESHOLD)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{CARE_QUEUE_CTE}SELECT student_id::text AS student_id, \
             student_name, student_email, classes::text AS classes, \
             consecutive_absence_count, missing_assignment_count, \
             last_absent_session_at::text AS last_absent_session_at, \
             oldest_missing_assignment_due_at::text \
                 AS oldest_missing_assignment_due_at, \
             last_care_log_at::text AS last_care_log_at, \
             last_contacted_party, last_reason_category, \
             next_follow_up_at::text AS next_follow_up_at, \
             COALESCE(follow_up_overdue, false) AS follow_up_overdue \
         FROM queue \
         ORDER BY ((consecutive_absence_count >= $2)::int \
                 + (missing_assignment_count >= $3)::int) DESC, \
             follow_up_overdue DESC NULLS LAST, \
             missing_assignment_count DESC, \
             consecutive_absence_count DESC, \
             next_follow_up_at ASC NULLS LAST, student_name \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(CHURN_CONSECUTIVE_ABSENCE_THRESHOLD)
    .bind(CHURN_MISSING_ASSIGNMENT_THRESHOLD)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        let consecutive_absence_count: i64 = row.try_get("consecutive_absence_count")?;
        let missing_assignment_count: i64 = row.try_get("missing_assignment_count")?;
        let classes: String = row.try_get("classes")?;
        items.push(CareQueueItem {
            student_id: row.try_get("student_id")?,
            student_name: row.try_get("student_name")?,
            student_email: row.try_get("student_email")?,
            classes: serde_json::from_str(&classes).unwrap_or_default(),
            severity: "CRITICAL".to_string(),
            reasons: churn_reasons(consecutive_absence_count, missing_assignment_count)
                .iter()
                .map(|reason| reason.as_str().to_string())
                .collect(),
            consecutive_absence_count,
            missing_assignment_count,
            last_absent_session_at: row.try_get("last_absent_session_at")?,
            oldest_missing_assignment_due_at: row.try_get("oldest_missing_assignment_due_at")?,
            last_care_log_at: row.try_get("last_care_log_at")?,
            last_contacted_party: row.try_get("last_contacted_party")?,
            last_reason_category: row.try_get("last_reason_category")?,
            next_follow_up_at: row.try_get("next_follow_up_at")?,
            follow_up_overdue: row.try_get("follow_up_overdue")?,
        });
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEACHER: Option<&str> = Some("11111111-1111-4111-8111-111111111111");

    #[test]
    fn watchdog_flags_only_after_the_threshold_without_check_in() {
        let flag = |seconds_since_start, check_in| {
            watchdog_alert(
                "scheduled",
                TEACHER,
                check_in,
                seconds_since_start,
                WATCHDOG_THRESHOLD_MINUTES,
            )
        };
        // Before the start and inside the 10-minute threshold: the
        // teacher may still be on the way, no red flag yet.
        assert!(
            !flag(-15 * 60, TeacherCheckIn::NotCheckedIn),
            "before start"
        );
        assert!(!flag(0, TeacherCheckIn::NotCheckedIn), "at start");
        assert!(
            !flag(9 * 60 + 59, TeacherCheckIn::NotCheckedIn),
            "inside threshold"
        );
        // At and past the threshold without check-in: red flag,
        // including after the scheduled end (missing timesheet).
        assert!(flag(10 * 60, TeacherCheckIn::NotCheckedIn), "at threshold");
        assert!(
            flag(45 * 60, TeacherCheckIn::NotCheckedIn),
            "past threshold"
        );
        assert!(flag(3 * 60 * 60, TeacherCheckIn::NotCheckedIn), "after end");
        // A checked-in teacher never flags, however late.
        assert!(!flag(45 * 60, TeacherCheckIn::CheckedIn), "checked in late");
        // Nobody assigned: nothing to flag, the board shows the
        // missing assignment instead.
        assert!(
            !watchdog_alert(
                "scheduled",
                None,
                TeacherCheckIn::NotCheckedIn,
                45 * 60,
                WATCHDOG_THRESHOLD_MINUTES,
            ),
            "unassigned"
        );
        // Cancelled/completed sessions are history.
        for status in ["cancelled", "completed"] {
            assert!(
                !watchdog_alert(
                    status,
                    TEACHER,
                    TeacherCheckIn::NotCheckedIn,
                    45 * 60,
                    WATCHDOG_THRESHOLD_MINUTES,
                ),
                "{status} never flags"
            );
        }
    }

    #[test]
    fn board_status_follows_session_status_then_the_clock() {
        // Scheduled: upcoming before start, in progress from the
        // start until the end, ended from the end on.
        assert_eq!(board_status("scheduled", -1, 3600), BoardStatus::Upcoming);
        assert_eq!(board_status("scheduled", 0, 3600), BoardStatus::InProgress);
        assert_eq!(board_status("scheduled", 1800, 1), BoardStatus::InProgress);
        assert_eq!(board_status("scheduled", 3600, 0), BoardStatus::Ended);
        assert_eq!(board_status("scheduled", 7200, -3600), BoardStatus::Ended);
        // Stored status wins over the clock.
        assert_eq!(board_status("completed", -3600, 7200), BoardStatus::Ended);
        assert_eq!(
            board_status("cancelled", 1800, 1800),
            BoardStatus::Cancelled
        );
    }

    #[test]
    fn board_roles_are_the_center_managers_and_coordinator() {
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"] {
            assert!(can_read_board(&roles(&[role])), "{role} reads the board");
        }
        for role in [
            "TEACHER",
            "TA",
            "EXAMINER",
            "STUDENT",
            "PARENT",
            "PLATFORM_ADMIN",
        ] {
            assert!(
                !can_read_board(&roles(&[role])),
                "{role} stays off the board"
            );
        }
        assert!(!can_read_board(&roles(&[])), "no role, no board");
        assert!(
            can_read_board(&roles(&["TEACHER", "CLASS_COORDINATOR"])),
            "coordinator role wins alongside teacher"
        );
    }

    #[test]
    fn status_filter_accepts_board_statuses_and_watchdog() {
        assert_eq!(validate_status_filter(None).unwrap(), None);
        assert_eq!(
            validate_status_filter(Some(" Watchdog ")).unwrap(),
            Some(StatusFilter::Watchdog)
        );
        assert_eq!(
            validate_status_filter(Some("in_progress")).unwrap(),
            Some(StatusFilter::Board(BoardStatus::InProgress))
        );
        assert!(
            validate_status_filter(Some("scheduled")).is_err(),
            "stored status is not a board filter"
        );
        assert!(validate_status_filter(Some("")).is_err(), "empty filter");
    }

    #[test]
    fn board_date_must_be_a_real_calendar_day() {
        assert_eq!(validate_board_date(None).unwrap(), None);
        assert_eq!(
            validate_board_date(Some("2026-12-17")).unwrap(),
            Some("2026-12-17".to_string())
        );
        assert_eq!(
            validate_board_date(Some("2028-02-29")).unwrap(),
            Some("2028-02-29".to_string()),
            "leap day"
        );
        for invalid in [
            "2026-02-29",
            "2026-13-01",
            "2026-00-10",
            "2026-12-32",
            "17-12-2026",
            "2026/12/17",
            "2026-12-17T00:00:00",
            "",
        ] {
            assert!(
                validate_board_date(Some(invalid)).is_err(),
                "{invalid} rejected"
            );
        }
    }

    #[test]
    fn summary_counts_statuses_and_watchdog_flags() {
        let shift = |board_status: &str, watchdog_alert: bool| CoordinatorShift {
            session_id: String::new(),
            class_id: String::new(),
            class_code: String::new(),
            class_name: String::new(),
            course_name: String::new(),
            campus_id: String::new(),
            campus_name: String::new(),
            room_id: None,
            room_code: None,
            room_name: None,
            teacher_id: None,
            teacher_name: None,
            assistant_id: None,
            assistant_name: None,
            starts_at: String::new(),
            ends_at: String::new(),
            topic: None,
            session_status: "scheduled".to_string(),
            board_status: board_status.to_string(),
            teacher_checked_in: false,
            teacher_check_in_at: None,
            teacher_check_in_status: None,
            teacher_late_minutes: None,
            assistant_checked_in: false,
            assistant_check_in_at: None,
            watchdog_alert,
            minutes_since_start: 0,
            present_count: 0,
            absent_count: 0,
            late_count: 0,
            excused_count: 0,
        };
        let summary = summarize(&[
            shift("upcoming", false),
            shift("in_progress", true),
            shift("in_progress", false),
            shift("ended", true),
            shift("cancelled", false),
        ]);
        assert_eq!(summary.total, 5);
        assert_eq!(summary.upcoming, 1);
        assert_eq!(summary.in_progress, 2);
        assert_eq!(summary.ended, 1);
        assert_eq!(summary.cancelled, 1);
        assert_eq!(summary.watchdog_alerts, 2);
    }

    #[test]
    fn broadcast_kind_parses_known_kinds_only() {
        for (raw, expected) in [
            ("room_change", BroadcastKind::RoomChange),
            (" Online_Link ", BroadcastKind::OnlineLink),
            ("teacher_late", BroadcastKind::TeacherLate),
            ("schedule_change", BroadcastKind::ScheduleChange),
            ("general", BroadcastKind::General),
        ] {
            assert_eq!(BroadcastKind::parse(raw).unwrap(), expected, "{raw}");
            assert_eq!(expected.as_str(), raw.trim().to_lowercase());
        }
        for invalid in ["", "urgent", "sms", "room-change"] {
            assert!(BroadcastKind::parse(invalid).is_err(), "{invalid} rejected");
        }
    }

    #[test]
    fn broadcast_validation_trims_and_caps_title_and_message() {
        let validated =
            validate_broadcast("general", "  Đổi phòng  ", "  Sang phòng 302.  ").unwrap();
        assert_eq!(validated.title, "Đổi phòng");
        assert_eq!(validated.message, "Sang phòng 302.");
        // Boundary lengths pass, one past the cap fails, blank fails.
        assert!(validate_broadcast("general", &"a".repeat(160), &"b".repeat(2000)).is_ok());
        assert!(validate_broadcast("general", &"a".repeat(161), "ok").is_err());
        assert!(validate_broadcast("general", "ok", &"b".repeat(2001)).is_err());
        assert!(validate_broadcast("general", "   ", "ok").is_err());
        assert!(validate_broadcast("general", "ok", "").is_err());
        assert!(validate_broadcast("nope", "ok", "ok").is_err());
    }

    #[test]
    fn recipients_dedupe_by_precedence_and_drop_the_sender() {
        let candidate = |id: &str, kind: RecipientKind| (id.to_string(), kind);
        let recipients = dedupe_recipients(
            vec![
                candidate("parent-1", RecipientKind::Parent),
                candidate("student-1", RecipientKind::Student),
                // Same account as parent and assistant: parent wins.
                candidate("parent-1", RecipientKind::Assistant),
                // Same account as teacher and student: student wins.
                candidate("student-1", RecipientKind::Teacher),
                candidate("teacher-1", RecipientKind::Teacher),
                candidate("teacher-1", RecipientKind::Assistant),
                // The sender never receives their own broadcast.
                candidate("sender-1", RecipientKind::Teacher),
            ],
            "sender-1",
        );
        assert_eq!(
            recipients,
            vec![
                ("parent-1".to_string(), RecipientKind::Parent),
                ("student-1".to_string(), RecipientKind::Student),
                ("teacher-1".to_string(), RecipientKind::Teacher),
            ]
        );
        assert_eq!(dedupe_recipients(Vec::new(), "sender-1").len(), 0);
    }

    #[test]
    fn broadcast_sender_roles_are_the_center_managers_and_coordinator() {
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"] {
            assert!(can_send_broadcast(&roles(&[role])), "{role} sends");
        }
        for role in [
            "TEACHER",
            "TA",
            "EXAMINER",
            "STUDENT",
            "PARENT",
            "PLATFORM_ADMIN",
        ] {
            assert!(!can_send_broadcast(&roles(&[role])), "{role} cannot send");
        }
        assert!(!can_send_broadcast(&roles(&[])), "no role, no send");
    }

    #[test]
    fn care_enums_parse_known_values_only() {
        for (raw, expected) in [
            ("student", ContactedParty::Student),
            (" Parent ", ContactedParty::Parent),
        ] {
            assert_eq!(ContactedParty::parse(raw).unwrap(), expected, "{raw}");
            assert_eq!(expected.as_str(), raw.trim().to_lowercase());
        }
        for invalid in ["", "teacher", "guardian"] {
            assert!(
                ContactedParty::parse(invalid).is_err(),
                "{invalid} rejected"
            );
        }
        for (raw, expected) in [
            ("illness", CareReasonCategory::Illness),
            (" Exam_Busy ", CareReasonCategory::ExamBusy),
            ("pace_too_fast", CareReasonCategory::PaceTooFast),
            ("work_shift", CareReasonCategory::WorkShift),
            ("other", CareReasonCategory::Other),
        ] {
            assert_eq!(CareReasonCategory::parse(raw).unwrap(), expected, "{raw}");
            assert_eq!(expected.as_str(), raw.trim().to_lowercase());
        }
        for invalid in ["", "sick", "too-fast", "tuition"] {
            assert!(
                CareReasonCategory::parse(invalid).is_err(),
                "{invalid} rejected"
            );
        }
    }

    #[test]
    fn care_log_validation_trims_and_caps_note_and_action() {
        let validated = validate_care_log(
            "parent",
            "illness",
            "  Mẹ báo bé sốt, nghỉ thêm một buổi.  ",
            "  Xếp học bù tối thứ Năm.  ",
            Some("2026-12-20T09:00:00+07:00"),
        )
        .unwrap();
        assert_eq!(validated.contacted_party, ContactedParty::Parent);
        assert_eq!(validated.reason_category, CareReasonCategory::Illness);
        assert_eq!(validated.note, "Mẹ báo bé sốt, nghỉ thêm một buổi.");
        assert_eq!(validated.agreed_action, "Xếp học bù tối thứ Năm.");
        assert_eq!(
            validated.next_follow_up_at.as_deref(),
            Some("2026-12-20T09:00:00+07:00")
        );
        // No follow-up and an empty follow-up both mean no appointment.
        for follow_up in [None, Some(""), Some("   ")] {
            let validated =
                validate_care_log("student", "other", "Đã gọi.", "Theo dõi thêm.", follow_up)
                    .unwrap();
            assert_eq!(validated.next_follow_up_at, None, "{follow_up:?}");
        }
        // Boundary lengths pass, one past the cap fails, blank fails.
        assert!(validate_care_log(
            "student",
            "other",
            &"a".repeat(2000),
            &"b".repeat(1000),
            None
        )
        .is_ok());
        assert!(validate_care_log("student", "other", &"a".repeat(2001), "ok", None).is_err());
        assert!(validate_care_log("student", "other", "ok", &"b".repeat(1001), None).is_err());
        assert!(validate_care_log("student", "other", "   ", "ok", None).is_err());
        assert!(validate_care_log("student", "other", "ok", "", None).is_err());
        assert!(validate_care_log("teacher", "other", "ok", "ok", None).is_err());
        assert!(validate_care_log("student", "sick", "ok", "ok", None).is_err());
        // Follow-up needs an offset; a bare local time is ambiguous.
        for invalid in [
            "2026-12-20",
            "2026-12-20T09:00:00",
            "20/12/2026 09:00",
            "2026-12-20 09:00:00+07:00",
        ] {
            assert!(
                validate_care_log("student", "other", "ok", "ok", Some(invalid)).is_err(),
                "{invalid} rejected"
            );
        }
        assert!(
            validate_care_log("student", "other", "ok", "ok", Some("2026-12-20T02:00Z")).is_ok()
        );
    }

    #[test]
    fn churn_reasons_flag_at_the_radar_thresholds() {
        // Below both thresholds the student stays out of the queue.
        assert_eq!(churn_reasons(0, 0), Vec::<ChurnReason>::new());
        assert_eq!(
            churn_reasons(1, 2),
            Vec::<ChurnReason>::new(),
            "one under each threshold"
        );
        // Each reason flags on its own at the threshold.
        assert_eq!(
            churn_reasons(2, 0),
            vec![ChurnReason::ConsecutiveAbsences],
            "two consecutive absences"
        );
        assert_eq!(
            churn_reasons(0, 3),
            vec![ChurnReason::MissingAssignments],
            "three missing assignments"
        );
        // Past the thresholds both reasons ride together, absence
        // first, matching the queue order.
        assert_eq!(
            churn_reasons(5, 4),
            vec![
                ChurnReason::ConsecutiveAbsences,
                ChurnReason::MissingAssignments
            ]
        );
        assert_eq!(
            ChurnReason::ConsecutiveAbsences.as_str(),
            "consecutive_absences"
        );
        assert_eq!(
            ChurnReason::MissingAssignments.as_str(),
            "missing_assignments"
        );
    }

    #[test]
    fn care_roles_are_the_center_managers_and_coordinator() {
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"] {
            assert!(can_work_care(&roles(&[role])), "{role} works care");
        }
        for role in [
            "TEACHER",
            "TA",
            "EXAMINER",
            "STUDENT",
            "PARENT",
            "PLATFORM_ADMIN",
        ] {
            assert!(!can_work_care(&roles(&[role])), "{role} cannot work care");
        }
        assert!(!can_work_care(&roles(&[])), "no role, no care");
    }
}
