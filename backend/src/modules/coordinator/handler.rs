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
use crate::modules::notifications::triggers;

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
pub(crate) const WATCHDOG_THRESHOLD_MINUTES: i64 = 10;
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
                 count(*) FILTER (WHERE sa.status IN ('present', 'made_up')) AS present_count, \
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
    // Bridge the urgent broadcast into the unified inbox for
    // exactly its stored recipient snapshot, so badge, toast
    // and external channels cover it too.
    let recipient_ids: Vec<String> = recipients
        .iter()
        .map(|(user_id, _kind)| user_id.clone())
        .collect();
    let trigger_events = triggers::emit_trigger_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        triggers::TriggerBatch {
            kind: "class_broadcast",
            category: "SCHEDULE",
            link_path: Some("/dashboard/broadcasts"),
            deliveries: triggers::broadcast_deliveries(
                &broadcast_id,
                &validated.title,
                &validated.message,
                &recipient_ids,
            ),
        },
    )
    .await?;
    tx.commit().await?;
    triggers::publish_trigger_events(&state, &center_id, &trigger_events);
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
pub(crate) const CHURN_CONSECUTIVE_ABSENCE_THRESHOLD: i64 = 2;
pub(crate) const CHURN_MISSING_ASSIGNMENT_THRESHOLD: i64 = 3;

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
pub(crate) const CARE_QUEUE_CTE: &str = "WITH candidates AS ( \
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

// ---------------------------------------------------------------------
// Class transfers and deferrals (FR-COORD-TRANS-01)
// ---------------------------------------------------------------------

/// Roles that propose and read transfer/deferral requests for the
/// whole center (RBAC matrix section 3.4). The permission alone is
/// not enough: a custom role granted `coordinator:transfer-write`
/// without one of these matrix roles still reaches nothing.
const TRANSFER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that approve or reject a request (second approval level).
/// The reviewer must additionally differ from the proposer, so a
/// coordinator proposal is decided by an academic manager and an
/// academic manager's own proposal by a super admin (or another
/// academic manager).
const TRANSFER_APPROVER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Reason/review-note caps, mirrored by the CHECK constraints in
/// migration 0033.
const MAX_TRANSFER_REASON_CHARS: usize = 1000;
const MAX_TRANSFER_REVIEW_NOTE_CHARS: usize = 1000;
/// Longest deferral the requirement allows (FR-COORD-TRANS-01:
/// pause the course for at most six months).
const MAX_DEFERRAL_MONTHS: i64 = 6;

/// What the request asks for: move to another class, or pause.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TransferRequestKind {
    Transfer,
    Deferral,
}

impl TransferRequestKind {
    fn as_str(self) -> &'static str {
        match self {
            TransferRequestKind::Transfer => "transfer",
            TransferRequestKind::Deferral => "deferral",
        }
    }

    fn parse(raw: &str) -> Result<Self, ApiError> {
        match raw.trim().to_lowercase().as_str() {
            "transfer" => Ok(TransferRequestKind::Transfer),
            "deferral" => Ok(TransferRequestKind::Deferral),
            _ => Err(ApiError::validation(
                "requestType must be transfer or deferral.",
            )),
        }
    }
}

/// The reviewer's decision on a pending request.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TransferDecision {
    Approve,
    Reject,
}

impl TransferDecision {
    fn parse(raw: &str) -> Result<Self, ApiError> {
        match raw.trim().to_lowercase().as_str() {
            "approve" => Ok(TransferDecision::Approve),
            "reject" => Ok(TransferDecision::Reject),
            _ => Err(ApiError::validation("decision must be approve or reject.")),
        }
    }

    fn resulting_status(self) -> &'static str {
        match self {
            TransferDecision::Approve => "approved",
            TransferDecision::Reject => "rejected",
        }
    }
}

/// One validated transfer/deferral request ready to store.
struct ValidatedTransferRequest {
    kind: TransferRequestKind,
    reason: String,
    target_class_id: Option<String>,
    deferral_start_date: Option<String>,
    deferral_end_date: Option<String>,
}

/// Parses a strict `YYYY-MM-DD` date into (year, month, day),
/// reusing the board-date calendar validation.
fn parse_iso_date(raw: &str) -> Option<(i64, u32, u32)> {
    let normalized = validate_board_date(Some(raw)).ok()??;
    let mut parts = normalized.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    Some((year, month, day))
}

/// Days in one month of one year (leap years included).
fn days_in_month(year: i64, month: u32) -> u32 {
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        _ => 28,
    }
}

/// The date `months` calendar months after `date`, clamping the
/// day to the target month (31 Aug + 6 months = 28/29 Feb), the
/// same arithmetic PostgreSQL applies to the CHECK in 0033.
fn add_months(date: (i64, u32, u32), months: i64) -> (i64, u32, u32) {
    let (year, month, day) = date;
    let total = year * 12 + i64::from(month) - 1 + months;
    let target_year = total.div_euclid(12);
    let target_month = u32::try_from(total.rem_euclid(12) + 1).unwrap_or(1);
    let target_day = day.min(days_in_month(target_year, target_month));
    (target_year, target_month, target_day)
}

/// Whether a deferral window is well-formed: end not before
/// start and no longer than [`MAX_DEFERRAL_MONTHS`] calendar
/// months, the FR-COORD-TRANS-01 cap.
fn deferral_within_limit(start: (i64, u32, u32), end: (i64, u32, u32)) -> bool {
    end >= start && end <= add_months(start, MAX_DEFERRAL_MONTHS)
}

/// Trims an optional string field; empty counts as absent (form
/// convenience).
fn present_str(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|value| !value.is_empty())
}

/// Validates the shape of a create request before any database
/// read: a transfer names a target class and no deferral window,
/// a deferral names a window of at most six months and no target
/// class. Empty strings count as absent (form convenience).
fn validate_transfer_request(
    request_type: &str,
    reason: &str,
    target_class_id: Option<&str>,
    deferral_start_date: Option<&str>,
    deferral_end_date: Option<&str>,
) -> Result<ValidatedTransferRequest, ApiError> {
    let kind = TransferRequestKind::parse(request_type)?;
    let reason = reason.trim();
    if reason.is_empty() || reason.chars().count() > MAX_TRANSFER_REASON_CHARS {
        return Err(ApiError::validation(
            "reason must be between 1 and 1000 characters.",
        ));
    }
    let target_class_id = present_str(target_class_id);
    let deferral_start_date = present_str(deferral_start_date);
    let deferral_end_date = present_str(deferral_end_date);
    match kind {
        TransferRequestKind::Transfer => {
            let Some(target_class_id) = target_class_id else {
                return Err(ApiError::validation(
                    "targetClassId is required for a transfer request.",
                ));
            };
            if deferral_start_date.is_some() || deferral_end_date.is_some() {
                return Err(ApiError::validation(
                    "deferral dates apply to deferral requests only.",
                ));
            }
            Ok(ValidatedTransferRequest {
                kind,
                reason: reason.to_string(),
                target_class_id: Some(target_class_id.to_string()),
                deferral_start_date: None,
                deferral_end_date: None,
            })
        }
        TransferRequestKind::Deferral => {
            if target_class_id.is_some() {
                return Err(ApiError::validation(
                    "targetClassId applies to transfer requests only.",
                ));
            }
            let (Some(start_raw), Some(end_raw)) = (deferral_start_date, deferral_end_date) else {
                return Err(ApiError::validation(
                    "deferralStartDate and deferralEndDate are required \
                     for a deferral request.",
                ));
            };
            let (Some(start), Some(end)) = (parse_iso_date(start_raw), parse_iso_date(end_raw))
            else {
                return Err(ApiError::validation(
                    "deferral dates must be valid YYYY-MM-DD dates.",
                ));
            };
            if end < start {
                return Err(ApiError::validation(
                    "deferralEndDate must not be before deferralStartDate.",
                ));
            }
            if !deferral_within_limit(start, end) {
                return Err(ApiError::validation(
                    "a deferral may last at most 6 months.",
                ));
            }
            Ok(ValidatedTransferRequest {
                kind,
                reason: reason.to_string(),
                target_class_id: None,
                deferral_start_date: Some(start_raw.to_string()),
                deferral_end_date: Some(end_raw.to_string()),
            })
        }
    }
}

/// Remaining tuition estimate for a deferral (and the snapshot a
/// transfer carries for the fee-difference check): the course
/// reference tuition prorated by the sessions not yet attended,
/// integer VND, floored. `None` when the course carries no
/// reference tuition or no session total, so no amount is
/// invented before the finance module exists; attended sessions
/// past the course total clamp the remainder to zero.
fn reserved_credit_vnd(
    tuition_fee_vnd: i64,
    total_sessions: i64,
    sessions_attended: i64,
) -> Option<i64> {
    if tuition_fee_vnd <= 0 || total_sessions <= 0 {
        return None;
    }
    let remaining = (total_sessions - sessions_attended).clamp(0, total_sessions);
    let credit = i128::from(tuition_fee_vnd) * i128::from(remaining) / i128::from(total_sessions);
    i64::try_from(credit).ok()
}

/// Whether the caller holds a transfer propose/read role at all.
fn can_work_transfers(roles: &[String]) -> bool {
    roles
        .iter()
        .any(|role| TRANSFER_ROLES.contains(&role.as_str()))
}

/// Two-level approval gate: the reviewer holds an approver role
/// and is not the person who proposed the request.
fn can_review_transfer(roles: &[String], caller_id: &str, requested_by: Option<&str>) -> bool {
    roles
        .iter()
        .any(|role| TRANSFER_APPROVER_ROLES.contains(&role.as_str()))
        && requested_by != Some(caller_id)
}

/// Validates the optional list filters (status / request type).
fn validate_transfer_filters(
    status: Option<&str>,
    request_type: Option<&str>,
) -> Result<(Option<String>, Option<String>), ApiError> {
    let status = match status.map(str::trim).filter(|value| !value.is_empty()) {
        None => None,
        Some(value) => match value.to_lowercase().as_str() {
            "pending" | "approved" | "rejected" => Some(value.to_lowercase()),
            _ => {
                return Err(ApiError::validation(
                    "status must be pending, approved or rejected.",
                ))
            }
        },
    };
    let request_type = match request_type
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None => None,
        Some(value) => Some(TransferRequestKind::parse(value)?.as_str().to_string()),
    };
    Ok((status, request_type))
}

/// Create-transfer-request body. The student is derived from the
/// source enrollment, so the request can only ever concern an
/// actively enrolled student of the caller's center.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateTransferRequest {
    /// `transfer` or `deferral`.
    pub request_type: String,
    /// Active enrollment the request is about.
    pub source_enrollment_id: String,
    /// Target class of a transfer; must differ from the source
    /// class, belong to the same center and still have a seat.
    pub target_class_id: Option<String>,
    /// Why the student moves or pauses, 1-1000 characters.
    pub reason: String,
    /// Deferral window start `YYYY-MM-DD` (deferral only).
    pub deferral_start_date: Option<String>,
    /// Deferral window end `YYYY-MM-DD`, at most 6 months after
    /// the start (deferral only).
    pub deferral_end_date: Option<String>,
}

/// Approve/reject body of the second approval level.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApproveTransferRequest {
    /// `approve` or `reject`.
    pub decision: String,
    /// Optional reviewer note, at most 1000 characters.
    pub review_note: Option<String>,
}

/// One transfer/deferral request with its proposal snapshot and
/// review outcome.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TransferRequest {
    pub id: String,
    /// `transfer` or `deferral`.
    pub request_type: String,
    /// `pending`, `approved` or `rejected`.
    pub status: String,
    pub student_id: String,
    pub student_name: String,
    pub source_enrollment_id: String,
    pub source_class_id: String,
    pub source_class_code: String,
    pub source_class_name: String,
    /// Target class of a transfer; null for a deferral.
    pub target_class_id: Option<String>,
    pub target_class_code: Option<String>,
    pub target_class_name: Option<String>,
    pub reason: String,
    /// Sessions of the source class the student attended (present
    /// or late) when the request was created.
    pub sessions_attended: i64,
    /// Course session total the snapshot prorates over.
    pub total_sessions: Option<i64>,
    /// Remaining tuition estimate in integer VND from the course
    /// reference tuition; null when the course carries none.
    pub reserved_credit_vnd: Option<i64>,
    pub deferral_start_date: Option<String>,
    pub deferral_end_date: Option<String>,
    pub requested_by: Option<String>,
    pub requested_by_name: Option<String>,
    pub reviewed_by: Option<String>,
    pub reviewed_by_name: Option<String>,
    pub reviewed_at: Option<String>,
    pub review_note: Option<String>,
    /// Enrollment created in the target class when a transfer was
    /// approved; null otherwise.
    pub resulting_enrollment_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct TransferPageQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional `pending` / `approved` / `rejected` filter.
    pub status: Option<String>,
    /// Optional `transfer` / `deferral` filter.
    pub request_type: Option<String>,
}

fn transfer_request_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "TRANSFER_REQUEST_NOT_FOUND",
        "Transfer request not found.",
    )
}

fn enrollment_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "ENROLLMENT_NOT_FOUND",
        "Enrollment not found.",
    )
}

fn class_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "CLASS_NOT_FOUND", "Class not found.")
}

/// Requires the given transfer permission, a center scope and a
/// transfer matrix role; returns the caller, their center id and
/// their role codes (the approve endpoint checks them again).
async fn require_transfer(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<(Authorized, String, Vec<String>), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !can_work_transfers(&roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id, roles))
}

const TRANSFER_SELECT: &str = "SELECT tr.id::text AS id, tr.request_type, \
     tr.status, tr.student_id::text AS student_id, \
     s.full_name AS student_name, \
     tr.source_enrollment_id::text AS source_enrollment_id, \
     tr.source_class_id::text AS source_class_id, \
     sc.code AS source_class_code, sc.name AS source_class_name, \
     tr.target_class_id::text AS target_class_id, \
     tc.code AS target_class_code, tc.name AS target_class_name, \
     tr.reason, tr.sessions_attended::bigint AS sessions_attended, \
     tr.total_sessions::bigint AS total_sessions, \
     tr.reserved_credit_vnd, \
     tr.deferral_start_date::text AS deferral_start_date, \
     tr.deferral_end_date::text AS deferral_end_date, \
     tr.requested_by::text AS requested_by, \
     rb.full_name AS requested_by_name, \
     tr.reviewed_by::text AS reviewed_by, \
     vb.full_name AS reviewed_by_name, \
     tr.reviewed_at::text AS reviewed_at, tr.review_note, \
     tr.resulting_enrollment_id::text AS resulting_enrollment_id, \
     tr.created_at::text AS created_at, \
     tr.updated_at::text AS updated_at \
     FROM transfer_requests tr \
     JOIN users s ON s.id = tr.student_id \
     JOIN classes sc ON sc.id = tr.source_class_id \
     LEFT JOIN classes tc ON tc.id = tr.target_class_id \
     LEFT JOIN users rb ON rb.id = tr.requested_by \
     LEFT JOIN users vb ON vb.id = tr.reviewed_by";

fn transfer_from_row(row: &sqlx::postgres::PgRow) -> Result<TransferRequest, ApiError> {
    Ok(TransferRequest {
        id: row.try_get("id")?,
        request_type: row.try_get("request_type")?,
        status: row.try_get("status")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        source_enrollment_id: row.try_get("source_enrollment_id")?,
        source_class_id: row.try_get("source_class_id")?,
        source_class_code: row.try_get("source_class_code")?,
        source_class_name: row.try_get("source_class_name")?,
        target_class_id: row.try_get("target_class_id")?,
        target_class_code: row.try_get("target_class_code")?,
        target_class_name: row.try_get("target_class_name")?,
        reason: row.try_get("reason")?,
        sessions_attended: row.try_get("sessions_attended")?,
        total_sessions: row.try_get("total_sessions")?,
        reserved_credit_vnd: row.try_get("reserved_credit_vnd")?,
        deferral_start_date: row.try_get("deferral_start_date")?,
        deferral_end_date: row.try_get("deferral_end_date")?,
        requested_by: row.try_get("requested_by")?,
        requested_by_name: row.try_get("requested_by_name")?,
        reviewed_by: row.try_get("reviewed_by")?,
        reviewed_by_name: row.try_get("reviewed_by_name")?,
        reviewed_at: row.try_get("reviewed_at")?,
        review_note: row.try_get("review_note")?,
        resulting_enrollment_id: row.try_get("resulting_enrollment_id")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Loads one live transfer request of the center inside a
/// transaction, optionally locking the row for review.
async fn load_transfer_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    request_id: &str,
) -> Result<TransferRequest, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{TRANSFER_SELECT} \
         WHERE tr.id = $1::uuid AND tr.center_id = $2::uuid \
           AND tr.deleted_at IS NULL"
    )))
    .bind(request_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.as_ref()
        .map(transfer_from_row)
        .transpose()?
        .ok_or_else(transfer_request_not_found)
}

/// `POST /api/v1/coordinator/transfers` — propose a class transfer
/// or a deferral for one active enrollment, with the attended /
/// total sessions and reserved-credit snapshot, pending the
/// second approval level.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/transfers",
    tag = "coordinator",
    description = "Propose a class transfer or course deferral (FR-COORD-TRANS-01, first approval level): requestType transfer/deferral, sourceEnrollmentId of an active enrollment of the caller's center (the student is derived from it), reason 1-1000 characters; a transfer also names targetClassId (same center, different from the source class, planned/ongoing, seat still free, student not already actively enrolled there) and no deferral dates, a deferral names deferralStartDate/deferralEndDate YYYY-MM-DD with end at most 6 calendar months after start and no target class. Shape errors answer VALIDATION_FAILED; a missing or other-center enrollment ENROLLMENT_NOT_FOUND, a non-active enrollment or a class not open for enrollment INVALID_STATE_TRANSITION, a full target class CLASS_FULL, a duplicate active enrollment in the target ENROLLMENT_ALREADY_EXISTS and a second pending request for the same enrollment INVALID_STATE_TRANSITION. The stored snapshot counts source-class sessions the student attended (present/late), the course totalSessions and reservedCreditVnd prorated from the course reference tuition in integer VND (null when the course carries no reference tuition, because no finance module exists yet). The request starts pending; approval is a separate level. Requires permission coordinator:transfer-write (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    request_body = CreateTransferRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Pending transfer/deferral request", body = Envelope<TransferRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_transfer_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateTransferRequest>,
) -> Result<Json<Envelope<TransferRequest>>, ApiError> {
    let (caller, center_id, _roles) =
        require_transfer(&state, &headers, "coordinator:transfer-write").await?;
    let validated = validate_transfer_request(
        &body.request_type,
        &body.reason,
        body.target_class_id.as_deref(),
        body.deferral_start_date.as_deref(),
        body.deferral_end_date.as_deref(),
    )?;
    let source_enrollment_id = body.source_enrollment_id.trim();
    if uuid::Uuid::parse_str(source_enrollment_id).is_err() {
        return Err(enrollment_not_found());
    }
    if let Some(target_class_id) = &validated.target_class_id {
        if uuid::Uuid::parse_str(target_class_id).is_err() {
            return Err(class_not_found());
        }
    }
    let mut tx = state.pool.begin().await?;
    // Serialize proposals for one enrollment so the pending-duplicate
    // check and the insert are atomic (the partial unique index in
    // 0033 backstops it).
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("lms-transfer:{source_enrollment_id}"))
        .execute(&mut *tx)
        .await?;
    let source = sqlx::query(
        "SELECT e.student_id::text AS student_id, \
             e.class_id::text AS source_class_id, e.status, \
             u.status AS student_status, \
             co.total_sessions::bigint AS total_sessions, \
             co.tuition_fee_vnd, \
             (SELECT count(*) FROM student_attendance sa \
              JOIN class_sessions cs ON cs.id = sa.session_id \
                  AND cs.center_id = $2::uuid \
                  AND cs.deleted_at IS NULL \
                  AND cs.status <> 'cancelled' \
              WHERE sa.class_id = e.class_id \
                AND sa.student_id = e.student_id \
                AND sa.center_id = $2::uuid \
                AND sa.deleted_at IS NULL \
                AND sa.status IN ('present', 'late', 'made_up')) \
                 AS sessions_attended \
         FROM enrollments e \
         JOIN users u ON u.id = e.student_id \
         JOIN classes c ON c.id = e.class_id \
             AND c.center_id = $2::uuid AND c.deleted_at IS NULL \
         JOIN courses co ON co.id = c.course_id \
             AND co.center_id = $2::uuid \
         WHERE e.id = $1::uuid AND e.center_id = $2::uuid \
           AND e.deleted_at IS NULL \
         FOR SHARE OF e",
    )
    .bind(source_enrollment_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(source) = source else {
        return Err(enrollment_not_found());
    };
    let student_id: String = source.try_get("student_id")?;
    let source_class_id: String = source.try_get("source_class_id")?;
    let enrollment_status: String = source.try_get("status")?;
    let student_status: String = source.try_get("student_status")?;
    let total_sessions: i64 = source.try_get("total_sessions")?;
    let tuition_fee_vnd: i64 = source.try_get("tuition_fee_vnd")?;
    let sessions_attended: i64 = source.try_get("sessions_attended")?;
    if enrollment_status != "active" {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Only an active enrollment can be transferred or deferred.",
        );
        error.details = Some(serde_json::json!({ "enrollmentStatus": enrollment_status }));
        return Err(error);
    }
    if student_status != "active" {
        return Err(ApiError::validation(
            "the enrolled student account is not active.",
        ));
    }
    let pending_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
             SELECT 1 FROM transfer_requests \
             WHERE source_enrollment_id = $1::uuid \
               AND center_id = $2::uuid AND status = 'pending' \
               AND deleted_at IS NULL)",
    )
    .bind(source_enrollment_id)
    .bind(&center_id)
    .fetch_one(&mut *tx)
    .await?;
    if pending_exists {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "This enrollment already has a pending transfer or deferral request.",
        ));
    }
    if let Some(target_class_id) = &validated.target_class_id {
        if *target_class_id == source_class_id {
            return Err(ApiError::validation(
                "targetClassId must differ from the source class.",
            ));
        }
        // Same seat gate as enrollment, checked again at approval:
        // the target class is live, open, not already holding the
        // student and not full. The per-class advisory lock is the
        // enrollment lock, so a concurrent enrollment racing for
        // the last seat serializes with this proposal.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
            .bind(format!("lms-enrollment:{target_class_id}"))
            .execute(&mut *tx)
            .await?;
        let target = sqlx::query_as::<_, (i32, String)>(
            "SELECT capacity, status FROM classes \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL",
        )
        .bind(target_class_id)
        .bind(&center_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((capacity, class_status)) = target else {
            return Err(class_not_found());
        };
        if class_status != "planned" && class_status != "ongoing" {
            let mut error = ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "INVALID_STATE_TRANSITION",
                "Class is not open for enrollment.",
            );
            error.details = Some(serde_json::json!({ "classStatus": class_status }));
            return Err(error);
        }
        let already_enrolled: bool = sqlx::query_scalar(
            "SELECT EXISTS( \
                 SELECT 1 FROM enrollments \
                 WHERE class_id = $1::uuid AND student_id = $2::uuid \
                   AND center_id = $3::uuid AND status = 'active' \
                   AND deleted_at IS NULL)",
        )
        .bind(target_class_id)
        .bind(&student_id)
        .bind(&center_id)
        .fetch_one(&mut *tx)
        .await?;
        if already_enrolled {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "ENROLLMENT_ALREADY_EXISTS",
                "Student is already enrolled in this class.",
            ));
        }
        let enrolled_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM enrollments \
             WHERE class_id = $1::uuid AND center_id = $2::uuid \
               AND status = 'active' AND deleted_at IS NULL",
        )
        .bind(target_class_id)
        .bind(&center_id)
        .fetch_one(&mut *tx)
        .await?;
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
    }
    let reserved_credit = reserved_credit_vnd(tuition_fee_vnd, total_sessions, sessions_attended);
    let request_id: String = sqlx::query_scalar(
        "INSERT INTO transfer_requests \
             (center_id, request_type, student_id, \
              source_enrollment_id, source_class_id, target_class_id, \
              reason, deferral_start_date, deferral_end_date, \
              sessions_attended, total_sessions, reserved_credit_vnd, \
              requested_by, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3::uuid, $4::uuid, $5::uuid, \
                 $6::uuid, $7, $8::date, $9::date, $10, $11, $12, \
                 $13::uuid, $13::uuid, $13::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(validated.kind.as_str())
    .bind(&student_id)
    .bind(source_enrollment_id)
    .bind(&source_class_id)
    .bind(&validated.target_class_id)
    .bind(&validated.reason)
    .bind(&validated.deferral_start_date)
    .bind(&validated.deferral_end_date)
    .bind(sessions_attended)
    .bind(total_sessions)
    .bind(reserved_credit)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        // Lost a race against the one-pending-request unique index.
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "This enrollment already has a pending transfer or deferral request.",
        ),
        _ => ApiError::from(error),
    })?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "coordinator.transfer_requested",
        "transfer_request",
        &request_id,
    )
    .await?;
    let created = load_transfer_tx(&mut tx, &center_id, &request_id).await?;
    tx.commit().await?;
    Ok(Envelope::ok(created))
}

/// `GET /api/v1/coordinator/transfers` — transfer/deferral
/// requests of the center, newest first, filterable by status and
/// type, paginated 20 by default.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/transfers",
    tag = "coordinator",
    description = "List class transfer and deferral requests of the caller's center, newest first, with optional status (pending/approved/rejected) and requestType (transfer/deferral) filters; paginated page/perPage (default 20, max 100). Invalid filter values answer VALIDATION_FAILED. Requires permission coordinator:transfer-read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(TransferPageQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Transfer request page", body = Envelope<Vec<TransferRequest>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_transfer_requests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TransferPageQuery>,
) -> Result<Json<Envelope<Vec<TransferRequest>>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_transfer(&state, &headers, "coordinator:transfer-read").await?;
    let (status, request_type) =
        validate_transfer_filters(query.status.as_deref(), query.request_type.as_deref())?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let filter = "WHERE tr.center_id = $1::uuid AND tr.deleted_at IS NULL \
         AND ($2::text IS NULL OR tr.status = $2) \
         AND ($3::text IS NULL OR tr.request_type = $3)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM transfer_requests tr {filter}"
    )))
    .bind(&center_id)
    .bind(status.as_deref())
    .bind(request_type.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{TRANSFER_SELECT} {filter} \
         ORDER BY tr.created_at DESC, tr.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(status.as_deref())
    .bind(request_type.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(transfer_from_row(row)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `PUT /api/v1/coordinator/transfers/{id}/approve` — second
/// approval level: an academic manager or super admin other than
/// the proposer approves or rejects a pending request; approval
/// applies the transfer/deferral to the enrollment atomically.
#[utoipa::path(
    put,
    path = "/api/v1/coordinator/transfers/{id}/approve",
    tag = "coordinator",
    description = "Approve or reject a pending class transfer/deferral request (FR-COORD-TRANS-01, second approval level): body decision approve/reject with optional reviewNote up to 1000 characters. The reviewer must hold SUPER_ADMIN or ACADEMIC_MANAGER and differ from the proposer, so nobody approves their own request; the proposer and CLASS_COORDINATOR answer PERMISSION_DENIED. A missing or other-center request answers TRANSFER_REQUEST_NOT_FOUND, an already reviewed one INVALID_STATE_TRANSITION. Approving a transfer re-checks the target class under the per-class enrollment lock (still planned/ongoing, seat free, student not already actively enrolled there: INVALID_STATE_TRANSITION / CLASS_FULL / ENROLLMENT_ALREADY_EXISTS) and that the source enrollment is still active, then withdraws the source enrollment (soft delete, seat freed) and creates the active target enrollment in the same transaction; resultingEnrollmentId names the new enrollment. Approving a deferral moves the source enrollment to deferred: the row stays on the roster but occupies no seat and leaves broadcast recipients, attendance rosters and the care queue, which all read active enrollments only; there is no resume endpoint yet, re-enrolling later creates a fresh active row. Rejecting changes only the request. Audit rows are written in the same transaction. Requires permission coordinator:transfer-approve (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Transfer request id")),
    request_body = ApproveTransferRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Reviewed transfer/deferral request", body = Envelope<TransferRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn approve_transfer_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
    Json(body): Json<ApproveTransferRequest>,
) -> Result<Json<Envelope<TransferRequest>>, ApiError> {
    let (caller, center_id, roles) =
        require_transfer(&state, &headers, "coordinator:transfer-approve").await?;
    let decision = TransferDecision::parse(&body.decision)?;
    let review_note = match body.review_note.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) if value.chars().count() <= MAX_TRANSFER_REVIEW_NOTE_CHARS => {
            Some(value.to_string())
        }
        Some(_) => {
            return Err(ApiError::validation(
                "reviewNote must be at most 1000 characters.",
            ))
        }
    };
    let request_id = request_id.trim();
    if uuid::Uuid::parse_str(request_id).is_err() {
        return Err(transfer_request_not_found());
    }
    let mut tx = state.pool.begin().await?;
    // Lock the request row so two reviewers cannot both decide it.
    let request = sqlx::query(
        "SELECT request_type, status, student_id::text AS student_id, \
             source_enrollment_id::text AS source_enrollment_id, \
             target_class_id::text AS target_class_id, \
             requested_by::text AS requested_by \
         FROM transfer_requests \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(request_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(request) = request else {
        return Err(transfer_request_not_found());
    };
    let request_type: String = request.try_get("request_type")?;
    let request_status: String = request.try_get("status")?;
    let student_id: String = request.try_get("student_id")?;
    let source_enrollment_id: String = request.try_get("source_enrollment_id")?;
    let target_class_id: Option<String> = request.try_get("target_class_id")?;
    let requested_by: Option<String> = request.try_get("requested_by")?;
    if !can_review_transfer(&roles, caller.user_id(), requested_by.as_deref()) {
        return Err(permission_denied());
    }
    if request_status != "pending" {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "This request was already reviewed.",
        );
        error.details = Some(serde_json::json!({ "requestStatus": request_status }));
        return Err(error);
    }
    let mut resulting_enrollment_id: Option<String> = None;
    if decision == TransferDecision::Approve {
        // The source enrollment must still be active: it may have
        // been withdrawn or completed while the request waited.
        let source_status: Option<String> = sqlx::query_scalar(
            "SELECT status FROM enrollments \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL \
             FOR UPDATE",
        )
        .bind(&source_enrollment_id)
        .bind(&center_id)
        .fetch_optional(&mut *tx)
        .await?;
        match source_status.as_deref() {
            Some("active") => {}
            Some(other) => {
                let mut error = ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "INVALID_STATE_TRANSITION",
                    "Only an active enrollment can be transferred or deferred.",
                );
                error.details = Some(serde_json::json!({ "enrollmentStatus": other }));
                return Err(error);
            }
            None => return Err(enrollment_not_found()),
        }
        if request_type == TransferRequestKind::Transfer.as_str() {
            let target_class_id = target_class_id
                .clone()
                .ok_or_else(transfer_request_not_found)?;
            // Re-check the seat gate under the same per-class
            // advisory lock enrollment uses, so approval cannot
            // overfill the class or duplicate the enrollment.
            sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
                .bind(format!("lms-enrollment:{target_class_id}"))
                .execute(&mut *tx)
                .await?;
            let target = sqlx::query_as::<_, (i32, String)>(
                "SELECT capacity, status FROM classes \
                 WHERE id = $1::uuid AND center_id = $2::uuid \
                   AND deleted_at IS NULL",
            )
            .bind(&target_class_id)
            .bind(&center_id)
            .fetch_optional(&mut *tx)
            .await?;
            let Some((capacity, class_status)) = target else {
                return Err(class_not_found());
            };
            if class_status != "planned" && class_status != "ongoing" {
                let mut error = ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "INVALID_STATE_TRANSITION",
                    "Class is not open for enrollment.",
                );
                error.details = Some(serde_json::json!({ "classStatus": class_status }));
                return Err(error);
            }
            let already_enrolled: bool = sqlx::query_scalar(
                "SELECT EXISTS( \
                     SELECT 1 FROM enrollments \
                     WHERE class_id = $1::uuid AND student_id = $2::uuid \
                       AND center_id = $3::uuid AND status = 'active' \
                       AND deleted_at IS NULL)",
            )
            .bind(&target_class_id)
            .bind(&student_id)
            .bind(&center_id)
            .fetch_one(&mut *tx)
            .await?;
            if already_enrolled {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "ENROLLMENT_ALREADY_EXISTS",
                    "Student is already enrolled in this class.",
                ));
            }
            let enrolled_count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM enrollments \
                 WHERE class_id = $1::uuid AND center_id = $2::uuid \
                   AND status = 'active' AND deleted_at IS NULL",
            )
            .bind(&target_class_id)
            .bind(&center_id)
            .fetch_one(&mut *tx)
            .await?;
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
            // Withdraw the source enrollment exactly like the
            // enrollment endpoint (soft delete, seat freed), then
            // create the target enrollment, all in this transaction.
            sqlx::query(
                "UPDATE enrollments \
                 SET status = 'withdrawn', withdrawn_at = now(), \
                     deleted_at = now(), updated_at = now() \
                 WHERE id = $1::uuid AND center_id = $2::uuid \
                   AND status = 'active' AND deleted_at IS NULL",
            )
            .bind(&source_enrollment_id)
            .bind(&center_id)
            .execute(&mut *tx)
            .await?;
            audit_tx(
                &mut tx,
                &center_id,
                caller.user_id(),
                "enrollment.withdrawn",
                "enrollment",
                &source_enrollment_id,
            )
            .await?;
            let new_enrollment_id: String = sqlx::query_scalar(
                "INSERT INTO enrollments (center_id, class_id, student_id) \
                 VALUES ($1::uuid, $2::uuid, $3::uuid) RETURNING id::text",
            )
            .bind(&center_id)
            .bind(&target_class_id)
            .bind(&student_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| match &error {
                sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
                    ApiError::new(
                        StatusCode::CONFLICT,
                        "ENROLLMENT_ALREADY_EXISTS",
                        "Student is already enrolled in this class.",
                    )
                }
                _ => ApiError::from(error),
            })?;
            audit_tx(
                &mut tx,
                &center_id,
                caller.user_id(),
                "enrollment.created",
                "enrollment",
                &new_enrollment_id,
            )
            .await?;
            resulting_enrollment_id = Some(new_enrollment_id);
        } else {
            // Deferral: the enrollment row stays live as deferred,
            // so the roster still shows it while every active-only
            // read (seats, broadcasts, attendance, care queue)
            // leaves the student out until they re-enroll.
            sqlx::query(
                "UPDATE enrollments \
                 SET status = 'deferred', updated_at = now() \
                 WHERE id = $1::uuid AND center_id = $2::uuid \
                   AND status = 'active' AND deleted_at IS NULL",
            )
            .bind(&source_enrollment_id)
            .bind(&center_id)
            .execute(&mut *tx)
            .await?;
            audit_tx(
                &mut tx,
                &center_id,
                caller.user_id(),
                "enrollment.deferred",
                "enrollment",
                &source_enrollment_id,
            )
            .await?;
        }
    }
    sqlx::query(
        "UPDATE transfer_requests \
         SET status = $3, reviewed_by = $4::uuid, reviewed_at = now(), \
             review_note = $5, resulting_enrollment_id = $6::uuid, \
             updated_by = $4::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'pending' AND deleted_at IS NULL",
    )
    .bind(request_id)
    .bind(&center_id)
    .bind(decision.resulting_status())
    .bind(caller.user_id())
    .bind(review_note.as_deref())
    .bind(resulting_enrollment_id.as_deref())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        match decision {
            TransferDecision::Approve => "coordinator.transfer_approved",
            TransferDecision::Reject => "coordinator.transfer_rejected",
        },
        "transfer_request",
        request_id,
    )
    .await?;
    let reviewed = load_transfer_tx(&mut tx, &center_id, request_id).await?;
    tx.commit().await?;
    Ok(Envelope::ok(reviewed))
}

// ---------------------------------------------------------------------
// Makeup sessions for absent students (FR-MAKEUP-01/02/03)
// ---------------------------------------------------------------------

/// Roles that schedule and cancel makeups and read the needs queue
/// for the whole center (RBAC matrix section 3.3).
const MAKEUP_COORDINATOR_ROLES: [&str; 3] =
    ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may read makeup sessions at all; the handler narrows
/// TEACHER/TA/STUDENT/PARENT to their own scope (matrix 3.3).
const MAKEUP_READ_ROLES: [&str; 7] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "STUDENT",
    "PARENT",
];
/// Roles that confirm a makeup outcome; TEACHER/TA only for
/// makeups they are responsible for (matrix 3.3 note).
const MAKEUP_ATTEND_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
];
/// Note caps, mirrored by the CHECK constraints in migration 0034.
const MAX_MAKEUP_NOTE_CHARS: usize = 1000;
const MAX_MAKEUP_MEET_URL_CHARS: usize = 500;
/// Parallel-class suggestions look this many days ahead
/// (FR-MAKEUP-01: a session teaching the same topic within the
/// next 7 days).
const MAKEUP_SUGGESTION_WINDOW_DAYS: i64 = 7;
/// Suggestions carried per needs-queue row; the coordinator can
/// still pick any future parallel session by id when creating.
const MAX_MAKEUP_SUGGESTIONS: i64 = 5;
/// One-on-one window bounds, the same 15 minutes to 12 hours a
/// class session may span.
const MIN_MAKEUP_MINUTES: i64 = 15;
const MAX_MAKEUP_MINUTES: i64 = 12 * 60;

/// How the absent student makes the session up.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MakeupKind {
    ParallelClass,
    TutorOneOnOne,
}

impl MakeupKind {
    fn as_str(self) -> &'static str {
        match self {
            MakeupKind::ParallelClass => "parallel_class",
            MakeupKind::TutorOneOnOne => "tutor_1on1",
        }
    }

    fn parse(raw: &str) -> Result<Self, ApiError> {
        match raw.trim().to_lowercase().as_str() {
            "parallel_class" => Ok(MakeupKind::ParallelClass),
            "tutor_1on1" => Ok(MakeupKind::TutorOneOnOne),
            _ => Err(ApiError::validation(
                "makeupType must be parallel_class or tutor_1on1.",
            )),
        }
    }
}

/// The confirmed outcome of a scheduled makeup.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MakeupOutcome {
    Attended,
    Absent,
}

impl MakeupOutcome {
    fn parse(raw: Option<&str>) -> Result<Self, ApiError> {
        match raw.map(str::trim).filter(|value| !value.is_empty()) {
            None => Ok(MakeupOutcome::Attended),
            Some(value) => match value.to_lowercase().as_str() {
                "attended" => Ok(MakeupOutcome::Attended),
                "absent" => Ok(MakeupOutcome::Absent),
                _ => Err(ApiError::validation("outcome must be attended or absent.")),
            },
        }
    }

    fn resulting_status(self) -> &'static str {
        match self {
            MakeupOutcome::Attended => "attended",
            MakeupOutcome::Absent => "absent",
        }
    }
}

/// One validated create request ready to store.
struct ValidatedMakeup {
    kind: MakeupKind,
    target_session_id: Option<String>,
    instructor_id: Option<String>,
    starts_at: Option<String>,
    ends_at: Option<String>,
    room_id: Option<String>,
    meet_url: Option<String>,
    coordinator_notes: Option<String>,
}

/// Days since the Unix epoch for a civil date (Howard Hinnant's
/// algorithm), so ISO timestamps compare without a date crate.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_prime = i64::from((month + 9) % 12);
    let day_of_year = (153 * month_prime + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Parses an ISO-8601 timestamp with offset (`...Z` or `...+07:00`,
/// optional seconds and fractional seconds) into Unix epoch
/// seconds; `None` for anything malformed or impossible.
fn parse_iso_timestamp_epoch(value: &str) -> Option<i64> {
    let (date, time) = value.trim().split_once('T')?;
    let (year, month, day) = parse_iso_date(date)?;
    let (time, offset_seconds) = if let Some(stripped) = time.strip_suffix('Z') {
        (stripped, 0_i64)
    } else {
        // The offset sign is the last '+'/'-' of the time part.
        let sign_index = time.rfind(['+', '-'])?;
        let (time, offset) = time.split_at(sign_index);
        let sign: i64 = if offset.starts_with('-') { -1 } else { 1 };
        let (hours, minutes) = offset[1..].split_once(':')?;
        if hours.len() != 2 || minutes.len() != 2 {
            return None;
        }
        let hours: i64 = hours.parse().ok()?;
        let minutes: i64 = minutes.parse().ok()?;
        if hours > 14 || minutes > 59 {
            return None;
        }
        (time, sign * (hours * 3600 + minutes * 60))
    };
    let mut parts = time.split(':');
    let hour: i64 = parts.next()?.parse().ok()?;
    let minute: i64 = parts.next()?.parse().ok()?;
    let second: i64 = match parts.next() {
        None => 0,
        Some(raw) => raw.split('.').next()?.parse().ok()?,
    };
    if parts.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some(
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second
            - offset_seconds,
    )
}

/// Validates an optional note field against the shared cap.
fn validate_makeup_note(
    raw: Option<&str>,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match present_str(raw) {
        None => Ok(None),
        Some(value) if value.chars().count() <= MAX_MAKEUP_NOTE_CHARS => {
            Ok(Some(value.to_string()))
        }
        Some(_) => Err(ApiError::validation(message)),
    }
}

/// Validates the shape of a create request before any database
/// read: a parallel-class makeup names only the target session
/// (its window and room are inherited), a one-on-one makeup names
/// the instructor, an explicit window of 15 minutes to 12 hours
/// and a room and/or an http(s) meet URL. Empty strings count as
/// absent (form convenience).
#[expect(
    clippy::too_many_arguments,
    reason = "one argument per request field, mirroring validate_transfer_request"
)]
fn validate_makeup_request(
    makeup_type: &str,
    target_session_id: Option<&str>,
    instructor_id: Option<&str>,
    starts_at: Option<&str>,
    ends_at: Option<&str>,
    room_id: Option<&str>,
    meet_url: Option<&str>,
    coordinator_notes: Option<&str>,
) -> Result<ValidatedMakeup, ApiError> {
    let kind = MakeupKind::parse(makeup_type)?;
    let coordinator_notes = validate_makeup_note(
        coordinator_notes,
        "coordinatorNotes must be at most 1000 characters.",
    )?;
    let target_session_id = present_str(target_session_id);
    let instructor_id = present_str(instructor_id);
    let starts_at = present_str(starts_at);
    let ends_at = present_str(ends_at);
    let room_id = present_str(room_id);
    let meet_url = present_str(meet_url);
    match kind {
        MakeupKind::ParallelClass => {
            let Some(target_session_id) = target_session_id else {
                return Err(ApiError::validation(
                    "targetSessionId is required for a parallel_class makeup.",
                ));
            };
            if instructor_id.is_some()
                || starts_at.is_some()
                || ends_at.is_some()
                || room_id.is_some()
                || meet_url.is_some()
            {
                return Err(ApiError::validation(
                    "instructorId, startsAt, endsAt, roomId and meetUrl \
                     apply to tutor_1on1 makeups only; a parallel_class \
                     makeup inherits the target session window and room.",
                ));
            }
            Ok(ValidatedMakeup {
                kind,
                target_session_id: Some(target_session_id.to_string()),
                instructor_id: None,
                starts_at: None,
                ends_at: None,
                room_id: None,
                meet_url: None,
                coordinator_notes,
            })
        }
        MakeupKind::TutorOneOnOne => {
            if target_session_id.is_some() {
                return Err(ApiError::validation(
                    "targetSessionId applies to parallel_class makeups only.",
                ));
            }
            let Some(instructor_id) = instructor_id else {
                return Err(ApiError::validation(
                    "instructorId is required for a tutor_1on1 makeup.",
                ));
            };
            let (Some(starts_at), Some(ends_at)) = (starts_at, ends_at) else {
                return Err(ApiError::validation(
                    "startsAt and endsAt are required for a tutor_1on1 makeup.",
                ));
            };
            let (Some(start_epoch), Some(end_epoch)) = (
                parse_iso_timestamp_epoch(starts_at),
                parse_iso_timestamp_epoch(ends_at),
            ) else {
                return Err(ApiError::validation(
                    "startsAt and endsAt must be ISO-8601 timestamps with offset.",
                ));
            };
            let minutes = (end_epoch - start_epoch) / 60;
            if !(MIN_MAKEUP_MINUTES..=MAX_MAKEUP_MINUTES).contains(&minutes) {
                return Err(ApiError::validation(
                    "a tutor_1on1 makeup must last between 15 minutes and 12 hours.",
                ));
            }
            if room_id.is_none() && meet_url.is_none() {
                return Err(ApiError::validation(
                    "a tutor_1on1 makeup needs a roomId, a meetUrl, or both.",
                ));
            }
            if let Some(url) = meet_url {
                let valid = (url.starts_with("https://") || url.starts_with("http://"))
                    && url.chars().count() <= MAX_MAKEUP_MEET_URL_CHARS
                    && !url.chars().any(char::is_whitespace);
                if !valid {
                    return Err(ApiError::validation(
                        "meetUrl must be an http(s) URL of at most 500 characters.",
                    ));
                }
            }
            Ok(ValidatedMakeup {
                kind,
                target_session_id: None,
                instructor_id: Some(instructor_id.to_string()),
                starts_at: Some(starts_at.to_string()),
                ends_at: Some(ends_at.to_string()),
                room_id: room_id.map(str::to_string),
                meet_url: meet_url.map(str::to_string),
                coordinator_notes,
            })
        }
    }
}

/// Whether the caller holds one of the given makeup roles at all.
fn has_makeup_role(roles: &[String], allowed: &[&str]) -> bool {
    roles.iter().any(|role| allowed.contains(&role.as_str()))
}

/// Whether the caller reads makeups for the whole center instead
/// of only their own scope.
fn makeup_whole_center(roles: &[String]) -> bool {
    has_makeup_role(roles, &MAKEUP_COORDINATOR_ROLES)
}

/// Validates the optional list filters (status / makeup type).
fn validate_makeup_filters(
    status: Option<&str>,
    makeup_type: Option<&str>,
) -> Result<(Option<String>, Option<String>), ApiError> {
    let status = match present_str(status) {
        None => None,
        Some(value) => match value.to_lowercase().as_str() {
            "scheduled" | "attended" | "absent" | "cancelled" => Some(value.to_lowercase()),
            _ => {
                return Err(ApiError::validation(
                    "status must be scheduled, attended, absent or cancelled.",
                ))
            }
        },
    };
    let makeup_type = match present_str(makeup_type) {
        None => None,
        Some(value) => Some(MakeupKind::parse(value)?.as_str().to_string()),
    };
    Ok((status, makeup_type))
}

/// Create-makeup body. The original session and student identify
/// the absence being made up; the backend re-checks that the
/// student really was marked absent/excused there.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateMakeupSessionRequest {
    /// Session the student was absent from.
    pub original_session_id: String,
    /// Student who was marked absent or excused there.
    pub student_id: String,
    /// `parallel_class` or `tutor_1on1`.
    pub makeup_type: String,
    /// Future session of a parallel class (`parallel_class` only).
    pub target_session_id: Option<String>,
    /// Teacher/TA tutoring one-on-one (`tutor_1on1` only).
    pub instructor_id: Option<String>,
    /// Window start ISO-8601 with offset (`tutor_1on1` only).
    pub starts_at: Option<String>,
    /// Window end ISO-8601 with offset (`tutor_1on1` only).
    pub ends_at: Option<String>,
    /// Room for an offline one-on-one makeup.
    pub room_id: Option<String>,
    /// Meet/Zoom URL for an online one-on-one makeup.
    pub meet_url: Option<String>,
    /// Coordinator note, at most 1000 characters.
    pub coordinator_notes: Option<String>,
}

/// Confirm-outcome body; omitting `outcome` confirms attendance.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AttendMakeupSessionRequest {
    /// `attended` (default) or `absent` for a no-show.
    pub outcome: Option<String>,
    /// Optional outcome note, at most 1000 characters.
    pub note: Option<String>,
}

/// Cancel body.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CancelMakeupSessionRequest {
    /// Optional cancellation note, at most 1000 characters.
    pub note: Option<String>,
}

/// One makeup session with its original absence and its parallel
/// target or one-on-one instructor resolved for display.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MakeupSession {
    pub id: String,
    /// `parallel_class` or `tutor_1on1`.
    pub makeup_type: String,
    /// `scheduled`, `attended`, `absent` or `cancelled`.
    pub status: String,
    pub student_id: String,
    pub student_name: String,
    pub original_session_id: String,
    pub original_class_id: String,
    pub original_class_code: String,
    pub original_class_name: String,
    pub original_session_starts_at: String,
    pub original_session_topic: Option<String>,
    /// Attendance of the original session now: `absent`/`excused`
    /// while pending, `made_up` once the makeup was attended.
    pub original_attendance_status: Option<String>,
    /// Parallel target class/session; null for `tutor_1on1`.
    pub target_class_id: Option<String>,
    pub target_class_code: Option<String>,
    pub target_class_name: Option<String>,
    pub target_session_id: Option<String>,
    pub target_session_topic: Option<String>,
    /// One-on-one instructor; null for `parallel_class`.
    pub instructor_id: Option<String>,
    pub instructor_name: Option<String>,
    /// Makeup window; for `parallel_class` it copies the target
    /// session window at scheduling time.
    pub starts_at: String,
    pub ends_at: String,
    /// Room of the makeup (target session room for `parallel_class`).
    pub room_id: Option<String>,
    pub room_code: Option<String>,
    pub room_name: Option<String>,
    pub meet_url: Option<String>,
    pub coordinator_notes: Option<String>,
    pub outcome_note: Option<String>,
    pub resolved_at: Option<String>,
    pub resolved_by: Option<String>,
    pub resolved_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One suggested parallel-class session for a needs-queue row.
#[derive(Serialize, Deserialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MakeupParallelSuggestion {
    pub target_class_id: String,
    pub target_class_code: String,
    pub target_class_name: String,
    pub target_session_id: String,
    pub starts_at: String,
    pub ends_at: String,
    pub topic: Option<String>,
    /// The session teaches the same topic text as the missed one.
    pub same_topic: bool,
    pub room_code: Option<String>,
    pub room_name: Option<String>,
    pub teacher_name: Option<String>,
    pub enrolled_count: i64,
    pub capacity: i64,
    pub available_seats: i64,
}

/// One absent/excused attendance still waiting for a makeup, with
/// parallel-class suggestions for the next 7 days.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MakeupNeed {
    pub attendance_id: String,
    pub student_id: String,
    pub student_name: String,
    pub student_email: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub course_id: String,
    pub course_code: String,
    pub course_name: String,
    pub original_session_id: String,
    pub original_session_starts_at: String,
    pub original_session_ends_at: String,
    pub original_session_topic: Option<String>,
    /// `absent` or `excused`.
    pub attendance_status: String,
    pub suggestions: Vec<MakeupParallelSuggestion>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct MakeupPageQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional `scheduled`/`attended`/`absent`/`cancelled` filter.
    pub status: Option<String>,
    /// Optional `parallel_class`/`tutor_1on1` filter.
    pub makeup_type: Option<String>,
    /// Optional student filter.
    pub student_id: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct MakeupNeedPageQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional `absent`/`excused` filter.
    pub attendance_status: Option<String>,
}

fn makeup_session_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "MAKEUP_SESSION_NOT_FOUND",
        "Makeup session not found.",
    )
}

fn makeup_conflict(conflicts: &[&str]) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::CONFLICT,
        "MAKEUP_SESSION_CONFLICT",
        "The makeup window conflicts with an existing schedule.",
    );
    error.details = Some(serde_json::json!({ "conflicts": conflicts }));
    error
}

/// Requires the given makeup permission, a center scope and one of
/// the allowed matrix roles; returns caller, center and roles.
async fn require_makeup(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<(Authorized, String, Vec<String>), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_makeup_role(&roles, allowed_roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id, roles))
}

const MAKEUP_SELECT: &str = "SELECT m.id::text AS id, m.makeup_type, \
     m.status, m.student_id::text AS student_id, \
     s.full_name AS student_name, \
     m.original_session_id::text AS original_session_id, \
     m.original_class_id::text AS original_class_id, \
     oc.code AS original_class_code, oc.name AS original_class_name, \
     os.starts_at::text AS original_session_starts_at, \
     os.topic AS original_session_topic, \
     sa.status AS original_attendance_status, \
     m.target_class_id::text AS target_class_id, \
     tc.code AS target_class_code, tc.name AS target_class_name, \
     m.target_session_id::text AS target_session_id, \
     ts.topic AS target_session_topic, \
     m.instructor_id::text AS instructor_id, \
     ins.full_name AS instructor_name, \
     m.starts_at::text AS starts_at, m.ends_at::text AS ends_at, \
     COALESCE(m.room_id, ts.room_id)::text AS room_id, \
     r.code AS room_code, r.name AS room_name, \
     m.meet_url, m.coordinator_notes, m.outcome_note, \
     m.resolved_at::text AS resolved_at, \
     m.resolved_by::text AS resolved_by, \
     rb.full_name AS resolved_by_name, \
     m.created_at::text AS created_at, \
     m.updated_at::text AS updated_at \
     FROM makeup_sessions m \
     JOIN users s ON s.id = m.student_id \
     JOIN class_sessions os ON os.id = m.original_session_id \
     JOIN classes oc ON oc.id = m.original_class_id \
     LEFT JOIN student_attendance sa \
         ON sa.session_id = m.original_session_id \
         AND sa.student_id = m.student_id AND sa.deleted_at IS NULL \
     LEFT JOIN classes tc ON tc.id = m.target_class_id \
     LEFT JOIN class_sessions ts ON ts.id = m.target_session_id \
     LEFT JOIN users ins ON ins.id = m.instructor_id \
     LEFT JOIN rooms r ON r.id = COALESCE(m.room_id, ts.room_id) \
     LEFT JOIN users rb ON rb.id = m.resolved_by";

fn makeup_from_row(row: &sqlx::postgres::PgRow) -> Result<MakeupSession, ApiError> {
    Ok(MakeupSession {
        id: row.try_get("id")?,
        makeup_type: row.try_get("makeup_type")?,
        status: row.try_get("status")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        original_session_id: row.try_get("original_session_id")?,
        original_class_id: row.try_get("original_class_id")?,
        original_class_code: row.try_get("original_class_code")?,
        original_class_name: row.try_get("original_class_name")?,
        original_session_starts_at: row.try_get("original_session_starts_at")?,
        original_session_topic: row.try_get("original_session_topic")?,
        original_attendance_status: row.try_get("original_attendance_status")?,
        target_class_id: row.try_get("target_class_id")?,
        target_class_code: row.try_get("target_class_code")?,
        target_class_name: row.try_get("target_class_name")?,
        target_session_id: row.try_get("target_session_id")?,
        target_session_topic: row.try_get("target_session_topic")?,
        instructor_id: row.try_get("instructor_id")?,
        instructor_name: row.try_get("instructor_name")?,
        starts_at: row.try_get("starts_at")?,
        ends_at: row.try_get("ends_at")?,
        room_id: row.try_get("room_id")?,
        room_code: row.try_get("room_code")?,
        room_name: row.try_get("room_name")?,
        meet_url: row.try_get("meet_url")?,
        coordinator_notes: row.try_get("coordinator_notes")?,
        outcome_note: row.try_get("outcome_note")?,
        resolved_at: row.try_get("resolved_at")?,
        resolved_by: row.try_get("resolved_by")?,
        resolved_by_name: row.try_get("resolved_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Loads one live makeup of the center inside a transaction.
async fn load_makeup_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    makeup_id: &str,
) -> Result<MakeupSession, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{MAKEUP_SELECT} \
         WHERE m.id = $1::uuid AND m.center_id = $2::uuid \
           AND m.deleted_at IS NULL"
    )))
    .bind(makeup_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.as_ref()
        .map(makeup_from_row)
        .transpose()?
        .ok_or_else(makeup_session_not_found)
}

/// `GET /api/v1/makeup-sessions/needs` — absent/excused students
/// still waiting for a makeup (FR-MAKEUP-01), oldest absence
/// first, each with parallel-class suggestions for the next
/// 7 days. Computed on read; no flag state is stored.
#[utoipa::path(
    get,
    path = "/api/v1/makeup-sessions/needs",
    tag = "makeup",
    description = "Needs queue computed on read (FR-MAKEUP-01): absent/excused attendances of started, non-cancelled sessions whose student is still actively enrolled and has no scheduled or attended makeup for that session yet, oldest absence first, with optional attendanceStatus absent/excused filter; paginated page/perPage (default 20, max 100). Each row carries up to 5 parallel-class suggestions: future scheduled sessions within 7 days of another planned/ongoing class of the same course with a free seat (active enrollments plus scheduled parallel makeups into the session), excluding classes the student already attends and windows clashing with the student's enrolled sessions or scheduled makeups; same-topic sessions come first. No queue state is stored and no Zalo/SMS/push message is sent yet (phase-9 channel). Requires permission makeup-sessions:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(MakeupNeedPageQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Makeup needs page", body = Envelope<Vec<MakeupNeed>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_makeup_needs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<MakeupNeedPageQuery>,
) -> Result<Json<Envelope<Vec<MakeupNeed>>>, ApiError> {
    let (_caller, center_id, _roles) = require_makeup(
        &state,
        &headers,
        "makeup-sessions:read",
        &MAKEUP_COORDINATOR_ROLES,
    )
    .await?;
    let attendance_status = match present_str(query.attendance_status.as_deref()) {
        None => None,
        Some(value) => match value.to_lowercase().as_str() {
            "absent" | "excused" => Some(value.to_lowercase()),
            _ => {
                return Err(ApiError::validation(
                    "attendanceStatus must be absent or excused.",
                ))
            }
        },
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let filter = "WHERE sa.center_id = $1::uuid AND sa.deleted_at IS NULL \
         AND sa.status IN ('absent', 'excused') \
         AND ($2::text IS NULL OR sa.status = $2) \
         AND os.center_id = $1::uuid AND os.deleted_at IS NULL \
         AND os.status <> 'cancelled' AND os.starts_at <= now() \
         AND oc.center_id = $1::uuid AND oc.deleted_at IS NULL \
         AND oc.status <> 'cancelled' \
         AND u.center_id = $1::uuid AND u.status = 'active' \
         AND EXISTS (SELECT 1 FROM enrollments e \
             WHERE e.class_id = sa.class_id \
               AND e.student_id = sa.student_id \
               AND e.center_id = $1::uuid AND e.status = 'active' \
               AND e.deleted_at IS NULL) \
         AND NOT EXISTS (SELECT 1 FROM makeup_sessions m \
             WHERE m.original_session_id = sa.session_id \
               AND m.student_id = sa.student_id \
               AND m.center_id = $1::uuid \
               AND m.status IN ('scheduled', 'attended') \
               AND m.deleted_at IS NULL)";
    let from = "FROM student_attendance sa \
         JOIN class_sessions os ON os.id = sa.session_id \
         JOIN classes oc ON oc.id = sa.class_id \
         JOIN courses co ON co.id = oc.course_id \
             AND co.center_id = $1::uuid AND co.deleted_at IS NULL \
         JOIN users u ON u.id = sa.student_id";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) {from} {filter}"
    )))
    .bind(&center_id)
    .bind(attendance_status.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT sa.id::text AS attendance_id, \
             sa.student_id::text AS student_id, \
             u.full_name AS student_name, u.email AS student_email, \
             oc.id::text AS class_id, oc.code AS class_code, \
             oc.name AS class_name, \
             co.id::text AS course_id, co.code AS course_code, \
             co.name AS course_name, \
             os.id::text AS original_session_id, \
             os.starts_at::text AS original_session_starts_at, \
             os.ends_at::text AS original_session_ends_at, \
             os.topic AS original_session_topic, \
             sa.status AS attendance_status, \
             sug.suggestions::text AS suggestions \
         {from} \
         LEFT JOIN LATERAL ( \
             SELECT COALESCE(jsonb_agg(to_jsonb(s) \
                        ORDER BY s.\"sameTopic\" DESC, s.\"startsAt\"), \
                    '[]'::jsonb) AS suggestions \
             FROM ( \
                 SELECT tc.id::text AS \"targetClassId\", \
                     tc.code AS \"targetClassCode\", \
                     tc.name AS \"targetClassName\", \
                     ts.id::text AS \"targetSessionId\", \
                     ts.starts_at::text AS \"startsAt\", \
                     ts.ends_at::text AS \"endsAt\", \
                     ts.topic AS topic, \
                     (ts.topic IS NOT NULL AND os.topic IS NOT NULL \
                      AND lower(trim(ts.topic)) = lower(trim(os.topic))) \
                         AS \"sameTopic\", \
                     r.code AS \"roomCode\", r.name AS \"roomName\", \
                     tu.full_name AS \"teacherName\", \
                     (SELECT count(*) FROM enrollments e2 \
                      WHERE e2.class_id = tc.id \
                        AND e2.center_id = $1::uuid \
                        AND e2.status = 'active' \
                        AND e2.deleted_at IS NULL) AS \"enrolledCount\", \
                     tc.capacity::bigint AS capacity, \
                     tc.capacity::bigint \
                         - (SELECT count(*) FROM enrollments e2 \
                            WHERE e2.class_id = tc.id \
                              AND e2.center_id = $1::uuid \
                              AND e2.status = 'active' \
                              AND e2.deleted_at IS NULL) \
                         - (SELECT count(*) FROM makeup_sessions m2 \
                            WHERE m2.target_session_id = ts.id \
                              AND m2.center_id = $1::uuid \
                              AND m2.status = 'scheduled' \
                              AND m2.deleted_at IS NULL) \
                         AS \"availableSeats\" \
                 FROM class_sessions ts \
                 JOIN classes tc ON tc.id = ts.class_id \
                     AND tc.center_id = $1::uuid \
                     AND tc.deleted_at IS NULL \
                     AND tc.course_id = oc.course_id \
                     AND tc.id <> oc.id \
                     AND tc.status IN ('planned', 'ongoing') \
                 LEFT JOIN rooms r ON r.id = ts.room_id \
                 LEFT JOIN users tu \
                     ON tu.id = COALESCE(ts.teacher_id, tc.teacher_id) \
                 WHERE ts.center_id = $1::uuid \
                   AND ts.deleted_at IS NULL \
                   AND ts.status = 'scheduled' \
                   AND ts.starts_at > now() \
                   AND ts.starts_at <= now() \
                       + ($4::bigint * INTERVAL '1 day') \
                   AND (SELECT count(*) FROM enrollments e2 \
                        WHERE e2.class_id = tc.id \
                          AND e2.center_id = $1::uuid \
                          AND e2.status = 'active' \
                          AND e2.deleted_at IS NULL) \
                       + (SELECT count(*) FROM makeup_sessions m2 \
                          WHERE m2.target_session_id = ts.id \
                            AND m2.center_id = $1::uuid \
                            AND m2.status = 'scheduled' \
                            AND m2.deleted_at IS NULL) \
                       < tc.capacity \
                   AND NOT EXISTS (SELECT 1 FROM enrollments e3 \
                       WHERE e3.class_id = tc.id \
                         AND e3.student_id = sa.student_id \
                         AND e3.center_id = $1::uuid \
                         AND e3.status = 'active' \
                         AND e3.deleted_at IS NULL) \
                   AND NOT EXISTS (SELECT 1 FROM enrollments e4 \
                       JOIN class_sessions cs4 ON cs4.class_id = e4.class_id \
                           AND cs4.center_id = $1::uuid \
                           AND cs4.deleted_at IS NULL \
                           AND cs4.status <> 'cancelled' \
                           AND cs4.starts_at < ts.ends_at \
                           AND ts.starts_at < cs4.ends_at \
                       WHERE e4.student_id = sa.student_id \
                         AND e4.center_id = $1::uuid \
                         AND e4.status = 'active' \
                         AND e4.deleted_at IS NULL) \
                   AND NOT EXISTS (SELECT 1 FROM makeup_sessions m3 \
                       WHERE m3.student_id = sa.student_id \
                         AND m3.center_id = $1::uuid \
                         AND m3.status = 'scheduled' \
                         AND m3.deleted_at IS NULL \
                         AND m3.starts_at < ts.ends_at \
                         AND ts.starts_at < m3.ends_at) \
                 ORDER BY \"sameTopic\" DESC, ts.starts_at \
                 LIMIT $5 \
             ) s \
         ) sug ON true \
         {filter} \
         ORDER BY os.starts_at, sa.marked_at, sa.id \
         LIMIT $3 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(attendance_status.as_deref())
    .bind(per_page)
    .bind(MAKEUP_SUGGESTION_WINDOW_DAYS)
    .bind(MAX_MAKEUP_SUGGESTIONS)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        let suggestions_text: String = row.try_get("suggestions")?;
        let suggestions: Vec<MakeupParallelSuggestion> = serde_json::from_str(&suggestions_text)
            .map_err(|_error| {
                ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "INTERNAL_ERROR",
                    "Suggestion decode failed.",
                )
            })?;
        items.push(MakeupNeed {
            attendance_id: row.try_get("attendance_id")?,
            student_id: row.try_get("student_id")?,
            student_name: row.try_get("student_name")?,
            student_email: row.try_get("student_email")?,
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            course_id: row.try_get("course_id")?,
            course_code: row.try_get("course_code")?,
            course_name: row.try_get("course_name")?,
            original_session_id: row.try_get("original_session_id")?,
            original_session_starts_at: row.try_get("original_session_starts_at")?,
            original_session_ends_at: row.try_get("original_session_ends_at")?,
            original_session_topic: row.try_get("original_session_topic")?,
            attendance_status: row.try_get("attendance_status")?,
            suggestions,
        });
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// Schedule conflicts of one makeup window, as stable codes for
/// `details.conflicts`: the student's enrolled class sessions and
/// scheduled makeups, plus (one-on-one only) the instructor's
/// teaching sessions and scheduled makeups and the room's
/// sessions and scheduled makeups. The parallel target session
/// itself is excluded: joining it is the point of the makeup.
#[expect(
    clippy::too_many_arguments,
    reason = "one argument per conflict dimension checked in one query"
)]
async fn makeup_schedule_conflicts(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    student_id: &str,
    starts_at: &str,
    ends_at: &str,
    instructor_id: Option<&str>,
    room_id: Option<&str>,
    exclude_session_id: Option<&str>,
) -> Result<Vec<&'static str>, ApiError> {
    let row = sqlx::query(
        "SELECT \
         EXISTS (SELECT 1 FROM enrollments e \
             JOIN class_sessions cs ON cs.class_id = e.class_id \
                 AND cs.center_id = $1::uuid \
                 AND cs.deleted_at IS NULL \
                 AND cs.status <> 'cancelled' \
                 AND cs.starts_at < $4::timestamptz \
                 AND $3::timestamptz < cs.ends_at \
                 AND ($7::uuid IS NULL OR cs.id <> $7::uuid) \
             WHERE e.student_id = $2::uuid \
               AND e.center_id = $1::uuid AND e.status = 'active' \
               AND e.deleted_at IS NULL) AS student_session, \
         EXISTS (SELECT 1 FROM makeup_sessions m \
             WHERE m.student_id = $2::uuid \
               AND m.center_id = $1::uuid \
               AND m.status = 'scheduled' AND m.deleted_at IS NULL \
               AND m.starts_at < $4::timestamptz \
               AND $3::timestamptz < m.ends_at) AS student_makeup, \
         ($5::uuid IS NOT NULL AND EXISTS ( \
             SELECT 1 FROM class_sessions cs \
             JOIN classes c ON c.id = cs.class_id \
                 AND c.center_id = $1::uuid AND c.deleted_at IS NULL \
             WHERE cs.center_id = $1::uuid \
               AND cs.deleted_at IS NULL \
               AND cs.status <> 'cancelled' \
               AND cs.starts_at < $4::timestamptz \
               AND $3::timestamptz < cs.ends_at \
               AND (COALESCE(cs.teacher_id, c.teacher_id) = $5::uuid \
                    OR COALESCE(cs.assistant_id, c.assistant_id) = $5::uuid))) \
             AS instructor_session, \
         ($5::uuid IS NOT NULL AND EXISTS ( \
             SELECT 1 FROM makeup_sessions m \
             WHERE m.instructor_id = $5::uuid \
               AND m.center_id = $1::uuid \
               AND m.status = 'scheduled' AND m.deleted_at IS NULL \
               AND m.starts_at < $4::timestamptz \
               AND $3::timestamptz < m.ends_at)) AS instructor_makeup, \
         ($6::uuid IS NOT NULL AND EXISTS ( \
             SELECT 1 FROM class_sessions cs \
             WHERE cs.room_id = $6::uuid \
               AND cs.center_id = $1::uuid \
               AND cs.deleted_at IS NULL \
               AND cs.status <> 'cancelled' \
               AND cs.starts_at < $4::timestamptz \
               AND $3::timestamptz < cs.ends_at)) AS room_session, \
         ($6::uuid IS NOT NULL AND EXISTS ( \
             SELECT 1 FROM makeup_sessions m \
             WHERE m.room_id = $6::uuid \
               AND m.center_id = $1::uuid \
               AND m.status = 'scheduled' AND m.deleted_at IS NULL \
               AND m.starts_at < $4::timestamptz \
               AND $3::timestamptz < m.ends_at)) AS room_makeup",
    )
    .bind(center_id)
    .bind(student_id)
    .bind(starts_at)
    .bind(ends_at)
    .bind(instructor_id)
    .bind(room_id)
    .bind(exclude_session_id)
    .fetch_one(&mut **tx)
    .await?;
    let mut conflicts = Vec::new();
    for (column, code) in [
        ("student_session", "student_session"),
        ("student_makeup", "student_makeup"),
        ("instructor_session", "instructor_session"),
        ("instructor_makeup", "instructor_makeup"),
        ("room_session", "room_session"),
        ("room_makeup", "room_makeup"),
    ] {
        if row.try_get::<bool, _>(column)? {
            conflicts.push(code);
        }
    }
    Ok(conflicts)
}

/// `POST /api/v1/makeup-sessions` — schedule a parallel-class or
/// one-on-one makeup for one absent/excused student
/// (FR-MAKEUP-02), with student/instructor/room conflict checks.
#[utoipa::path(
    post,
    path = "/api/v1/makeup-sessions",
    tag = "makeup",
    description = "Schedule a makeup for a student marked absent/excused in originalSessionId (FR-MAKEUP-02): makeupType parallel_class names targetSessionId of a future scheduled session of another planned/ongoing class of the same course with a free seat (active enrollments plus scheduled parallel makeups into the session; window and room are inherited, instructor/window/room/meet fields must be absent), tutor_1on1 names instructorId (active TEACHER/TA of the center), startsAt/endsAt ISO-8601 with offset lasting 15 minutes to 12 hours in the future, and a roomId (active room) and/or http(s) meetUrl. coordinatorNotes up to 1000 characters. Shape errors answer VALIDATION_FAILED; a student not marked absent/excused there, no longer actively enrolled, a past/cancelled/completed target session or a non-open target class answer INVALID_STATE_TRANSITION, a missing target session SESSION_NOT_FOUND, a missing room ROOM_NOT_FOUND, a full target class CLASS_FULL, a student already enrolled in the target class ENROLLMENT_ALREADY_EXISTS, and a second scheduled/attended makeup for the same absence or a window clashing with the student's enrolled sessions/scheduled makeups (plus the instructor's teaching sessions/scheduled makeups and the room's sessions/scheduled makeups for tutor_1on1) MAKEUP_SESSION_CONFLICT with details.conflicts. No Zalo/SMS/push confirmation is sent yet (phase-9 channel); the student and parent read the makeup in-app. Requires permission makeup-sessions:create (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    request_body = CreateMakeupSessionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Scheduled makeup session", body = Envelope<MakeupSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_makeup_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateMakeupSessionRequest>,
) -> Result<Json<Envelope<MakeupSession>>, ApiError> {
    let (caller, center_id, _roles) = require_makeup(
        &state,
        &headers,
        "makeup-sessions:create",
        &MAKEUP_COORDINATOR_ROLES,
    )
    .await?;
    let validated = validate_makeup_request(
        &body.makeup_type,
        body.target_session_id.as_deref(),
        body.instructor_id.as_deref(),
        body.starts_at.as_deref(),
        body.ends_at.as_deref(),
        body.room_id.as_deref(),
        body.meet_url.as_deref(),
        body.coordinator_notes.as_deref(),
    )?;
    let original_session_id = body.original_session_id.trim();
    let student_id = body.student_id.trim();
    if uuid::Uuid::parse_str(original_session_id).is_err()
        || uuid::Uuid::parse_str(student_id).is_err()
    {
        return Err(ApiError::validation(
            "originalSessionId and studentId must be ids from the needs queue.",
        ));
    }
    for optional_id in [
        validated.target_session_id.as_deref(),
        validated.instructor_id.as_deref(),
        validated.room_id.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if uuid::Uuid::parse_str(optional_id).is_err() {
            return Err(ApiError::validation(
                "targetSessionId, instructorId and roomId must be valid ids.",
            ));
        }
    }
    if let (Some(starts_at), Some(_)) = (&validated.starts_at, &validated.ends_at) {
        let now_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| {
                i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
            });
        if parse_iso_timestamp_epoch(starts_at).is_some_and(|start| start <= now_epoch) {
            return Err(ApiError::validation("startsAt must be in the future."));
        }
    }
    let mut tx = state.pool.begin().await?;
    // Serialize scheduling for one absence so the duplicate check
    // and the insert are atomic (the partial unique indexes in
    // 0034 backstop it), and per student/instructor/room so two
    // coordinators cannot double-book the same window.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("lms-makeup:{original_session_id}:{student_id}"))
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("lms-makeup-student:{student_id}"))
        .execute(&mut *tx)
        .await?;
    if let Some(instructor_id) = &validated.instructor_id {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
            .bind(format!("lms-makeup-instructor:{instructor_id}"))
            .execute(&mut *tx)
            .await?;
    }
    if let Some(room_id) = &validated.room_id {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
            .bind(format!("lms-makeup-room:{room_id}"))
            .execute(&mut *tx)
            .await?;
    }
    // The absence being made up: attendance, original class/course
    // and the student's account and enrollment state.
    let original = sqlx::query(
        "SELECT sa.status AS attendance_status, \
             oc.id::text AS original_class_id, \
             oc.course_id::text AS course_id, \
             u.status AS student_status, \
             EXISTS (SELECT 1 FROM enrollments e \
                 WHERE e.class_id = sa.class_id \
                   AND e.student_id = sa.student_id \
                   AND e.center_id = $3::uuid AND e.status = 'active' \
                   AND e.deleted_at IS NULL) AS actively_enrolled, \
             (SELECT m.status FROM makeup_sessions m \
              WHERE m.original_session_id = sa.session_id \
                AND m.student_id = sa.student_id \
                AND m.center_id = $3::uuid \
                AND m.status IN ('scheduled', 'attended') \
                AND m.deleted_at IS NULL \
              ORDER BY m.created_at DESC LIMIT 1) AS existing_makeup_status \
         FROM student_attendance sa \
         JOIN class_sessions os ON os.id = sa.session_id \
             AND os.center_id = $3::uuid AND os.deleted_at IS NULL \
             AND os.status <> 'cancelled' \
         JOIN classes oc ON oc.id = sa.class_id \
             AND oc.center_id = $3::uuid AND oc.deleted_at IS NULL \
         JOIN users u ON u.id = sa.student_id \
         WHERE sa.session_id = $1::uuid AND sa.student_id = $2::uuid \
           AND sa.center_id = $3::uuid AND sa.deleted_at IS NULL \
         FOR SHARE OF sa",
    )
    .bind(original_session_id)
    .bind(student_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(original) = original else {
        // No absence on record (or another center's): nothing to
        // make up, without revealing which case it is.
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "The student has no absent or excused attendance for this session.",
        );
        error.details = Some(serde_json::json!({ "attendanceStatus": null }));
        return Err(error);
    };
    let attendance_status: String = original.try_get("attendance_status")?;
    let original_class_id: String = original.try_get("original_class_id")?;
    let course_id: String = original.try_get("course_id")?;
    let student_status: String = original.try_get("student_status")?;
    let actively_enrolled: bool = original.try_get("actively_enrolled")?;
    let existing_makeup_status: Option<String> = original.try_get("existing_makeup_status")?;
    if attendance_status != "absent" && attendance_status != "excused" {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Only an absent or excused attendance can be made up.",
        );
        error.details = Some(serde_json::json!({ "attendanceStatus": attendance_status }));
        return Err(error);
    }
    if student_status != "active" {
        return Err(ApiError::validation("the student account is not active."));
    }
    if !actively_enrolled {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "The student is no longer actively enrolled in the original class.",
        ));
    }
    if let Some(existing) = existing_makeup_status {
        return Err(makeup_conflict(&[if existing == "attended" {
            "already_attended"
        } else {
            "already_scheduled"
        }]));
    }
    // Resolve the makeup window and shape-specific references.
    let mut target_class_id: Option<String> = None;
    let starts_at: String;
    let ends_at: String;
    match validated.kind {
        MakeupKind::ParallelClass => {
            let target_session_id = validated
                .target_session_id
                .clone()
                .ok_or_else(makeup_session_not_found)?;
            // Same per-class lock enrollment uses, so the seat
            // check serializes with concurrent enrollments.
            let target = sqlx::query(
                "SELECT ts.class_id::text AS target_class_id, \
                     ts.status AS session_status, \
                     ts.starts_at::text AS starts_at, \
                     ts.ends_at::text AS ends_at, \
                     ts.starts_at > now() AS in_future, \
                     tc.course_id::text AS target_course_id, \
                     tc.status AS class_status, tc.capacity, \
                     (SELECT count(*) FROM enrollments e \
                      WHERE e.class_id = tc.id \
                        AND e.center_id = $2::uuid \
                        AND e.status = 'active' \
                        AND e.deleted_at IS NULL) AS enrolled_count, \
                     (SELECT count(*) FROM makeup_sessions m \
                      WHERE m.target_session_id = ts.id \
                        AND m.center_id = $2::uuid \
                        AND m.status = 'scheduled' \
                        AND m.deleted_at IS NULL) AS makeup_count, \
                     EXISTS (SELECT 1 FROM enrollments e \
                         WHERE e.class_id = tc.id \
                           AND e.student_id = $3::uuid \
                           AND e.center_id = $2::uuid \
                           AND e.status = 'active' \
                           AND e.deleted_at IS NULL) AS already_enrolled \
                 FROM class_sessions ts \
                 JOIN classes tc ON tc.id = ts.class_id \
                     AND tc.center_id = $2::uuid \
                     AND tc.deleted_at IS NULL \
                 WHERE ts.id = $1::uuid AND ts.center_id = $2::uuid \
                   AND ts.deleted_at IS NULL",
            )
            .bind(&target_session_id)
            .bind(&center_id)
            .bind(student_id)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(target) = target else {
                return Err(session_not_found());
            };
            let resolved_target_class_id: String = target.try_get("target_class_id")?;
            sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
                .bind(format!("lms-enrollment:{resolved_target_class_id}"))
                .execute(&mut *tx)
                .await?;
            if resolved_target_class_id == original_class_id {
                return Err(ApiError::validation(
                    "the target session must belong to a parallel class, \
                     not the original class.",
                ));
            }
            let target_course_id: String = target.try_get("target_course_id")?;
            if target_course_id != course_id {
                return Err(ApiError::validation(
                    "the target class must teach the same course as the original class.",
                ));
            }
            let session_status: String = target.try_get("session_status")?;
            let in_future: bool = target.try_get("in_future")?;
            if session_status != "scheduled" || !in_future {
                let mut error = ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "INVALID_STATE_TRANSITION",
                    "The target session must be a future scheduled session.",
                );
                error.details = Some(serde_json::json!({ "sessionStatus": session_status }));
                return Err(error);
            }
            let class_status: String = target.try_get("class_status")?;
            if class_status != "planned" && class_status != "ongoing" {
                let mut error = ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "INVALID_STATE_TRANSITION",
                    "The target class is not open.",
                );
                error.details = Some(serde_json::json!({ "classStatus": class_status }));
                return Err(error);
            }
            let already_enrolled: bool = target.try_get("already_enrolled")?;
            if already_enrolled {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "ENROLLMENT_ALREADY_EXISTS",
                    "Student is already enrolled in the target class.",
                ));
            }
            let capacity: i32 = target.try_get("capacity")?;
            let enrolled_count: i64 = target.try_get("enrolled_count")?;
            let makeup_count: i64 = target.try_get("makeup_count")?;
            if enrolled_count + makeup_count >= i64::from(capacity) {
                let mut error = ApiError::new(
                    StatusCode::CONFLICT,
                    "CLASS_FULL",
                    "The target session has no free seat.",
                );
                error.details = Some(serde_json::json!({
                    "capacity": capacity,
                    "enrolledCount": enrolled_count + makeup_count,
                }));
                return Err(error);
            }
            starts_at = target.try_get("starts_at")?;
            ends_at = target.try_get("ends_at")?;
            target_class_id = Some(resolved_target_class_id);
        }
        MakeupKind::TutorOneOnOne => {
            let instructor_id = validated
                .instructor_id
                .clone()
                .ok_or_else(makeup_session_not_found)?;
            let instructor_ok: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM users u \
                     JOIN user_roles ur ON ur.user_id = u.id \
                     JOIN roles r ON r.id = ur.role_id \
                         AND r.code IN ('TEACHER', 'TA') \
                     WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
                       AND u.status = 'active')",
            )
            .bind(&instructor_id)
            .bind(&center_id)
            .fetch_one(&mut *tx)
            .await?;
            if !instructor_ok {
                return Err(ApiError::validation(
                    "instructorId must be an active teacher or assistant of the center.",
                ));
            }
            if let Some(room_id) = &validated.room_id {
                let room_status: Option<String> = sqlx::query_scalar(
                    "SELECT status FROM rooms \
                     WHERE id = $1::uuid AND center_id = $2::uuid \
                       AND deleted_at IS NULL",
                )
                .bind(room_id)
                .bind(&center_id)
                .fetch_optional(&mut *tx)
                .await?;
                match room_status.as_deref() {
                    None => {
                        return Err(ApiError::new(
                            StatusCode::NOT_FOUND,
                            "ROOM_NOT_FOUND",
                            "Room not found.",
                        ))
                    }
                    Some("active") => {}
                    Some(other) => {
                        let mut error = ApiError::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "INVALID_STATE_TRANSITION",
                            "The room is not active.",
                        );
                        error.details = Some(serde_json::json!({ "roomStatus": other }));
                        return Err(error);
                    }
                }
            }
            starts_at = validated
                .starts_at
                .clone()
                .ok_or_else(makeup_session_not_found)?;
            ends_at = validated
                .ends_at
                .clone()
                .ok_or_else(makeup_session_not_found)?;
        }
    }
    let conflicts = makeup_schedule_conflicts(
        &mut tx,
        &center_id,
        student_id,
        &starts_at,
        &ends_at,
        validated.instructor_id.as_deref(),
        validated.room_id.as_deref(),
        validated.target_session_id.as_deref(),
    )
    .await?;
    if !conflicts.is_empty() {
        return Err(makeup_conflict(&conflicts));
    }
    let makeup_id: String = sqlx::query_scalar(
        "INSERT INTO makeup_sessions \
             (center_id, student_id, original_session_id, \
              original_class_id, makeup_type, target_class_id, \
              target_session_id, instructor_id, starts_at, ends_at, \
              room_id, meet_url, coordinator_notes, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, \
                 $6::uuid, $7::uuid, $8::uuid, $9::timestamptz, \
                 $10::timestamptz, $11::uuid, $12, $13, \
                 $14::uuid, $14::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(student_id)
    .bind(original_session_id)
    .bind(&original_class_id)
    .bind(validated.kind.as_str())
    .bind(target_class_id.as_deref())
    .bind(validated.target_session_id.as_deref())
    .bind(validated.instructor_id.as_deref())
    .bind(&starts_at)
    .bind(&ends_at)
    .bind(validated.room_id.as_deref())
    .bind(validated.meet_url.as_deref())
    .bind(validated.coordinator_notes.as_deref())
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        // Lost a race against the one-scheduled-makeup unique index.
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            makeup_conflict(&["already_scheduled"])
        }
        _ => ApiError::from(error),
    })?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "coordinator.makeup_scheduled",
        "makeup_session",
        &makeup_id,
    )
    .await?;
    let created = load_makeup_tx(&mut tx, &center_id, &makeup_id).await?;
    tx.commit().await?;
    Ok(Envelope::ok(created))
}

/// `GET /api/v1/makeup-sessions` — makeup sessions in the
/// caller's scope, soonest first, paginated 20 by default.
#[utoipa::path(
    get,
    path = "/api/v1/makeup-sessions",
    tag = "makeup",
    description = "List makeup sessions, soonest first, with optional status (scheduled/attended/absent/cancelled), makeupType (parallel_class/tutor_1on1) and studentId filters; paginated page/perPage (default 20, max 100). Invalid filter values answer VALIDATION_FAILED. Scope follows the RBAC matrix: SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR read the whole center, TEACHER/TA only makeups they instruct or whose original/target class they teach or assist, STUDENT only their own and PARENT only linked children's. Requires permission makeup-sessions:read.",
    params(MakeupPageQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Makeup session page", body = Envelope<Vec<MakeupSession>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_makeup_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<MakeupPageQuery>,
) -> Result<Json<Envelope<Vec<MakeupSession>>>, ApiError> {
    let (caller, center_id, roles) =
        require_makeup(&state, &headers, "makeup-sessions:read", &MAKEUP_READ_ROLES).await?;
    let (status, makeup_type) =
        validate_makeup_filters(query.status.as_deref(), query.makeup_type.as_deref())?;
    let student_filter = present_str(query.student_id.as_deref()).map(str::to_string);
    let whole_center = makeup_whole_center(&roles);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    // Scope: whole center for coordinator roles; otherwise the
    // student themself, a linked parent, the one-on-one instructor
    // or the effective teacher/assistant of the original/target
    // class or session.
    let filter = "WHERE m.center_id = $1::uuid AND m.deleted_at IS NULL \
         AND ($2::text IS NULL OR m.status = $2) \
         AND ($3::text IS NULL OR m.makeup_type = $3) \
         AND ($4::text IS NULL OR m.student_id::text = $4) \
         AND ($5::boolean \
              OR m.student_id = $6::uuid \
              OR m.instructor_id = $6::uuid \
              OR oc.teacher_id = $6::uuid OR oc.assistant_id = $6::uuid \
              OR os.teacher_id = $6::uuid OR os.assistant_id = $6::uuid \
              OR tc.teacher_id = $6::uuid OR tc.assistant_id = $6::uuid \
              OR ts.teacher_id = $6::uuid OR ts.assistant_id = $6::uuid \
              OR EXISTS (SELECT 1 FROM parent_student_links l \
                  WHERE l.parent_user_id = $6::uuid \
                    AND l.student_user_id = m.student_id \
                    AND l.center_id = $1::uuid \
                    AND l.deleted_at IS NULL))";
    let from = "FROM makeup_sessions m \
         JOIN class_sessions os ON os.id = m.original_session_id \
         JOIN classes oc ON oc.id = m.original_class_id \
         LEFT JOIN classes tc ON tc.id = m.target_class_id \
         LEFT JOIN class_sessions ts ON ts.id = m.target_session_id";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) {from} {filter}"
    )))
    .bind(&center_id)
    .bind(status.as_deref())
    .bind(makeup_type.as_deref())
    .bind(student_filter.as_deref())
    .bind(whole_center)
    .bind(caller.user_id())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{MAKEUP_SELECT} {filter} \
         ORDER BY m.starts_at, m.created_at, m.id \
         LIMIT $7 OFFSET $8"
    )))
    .bind(&center_id)
    .bind(status.as_deref())
    .bind(makeup_type.as_deref())
    .bind(student_filter.as_deref())
    .bind(whole_center)
    .bind(caller.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(makeup_from_row(row)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// Loads one scheduled makeup for outcome confirmation or
/// cancellation, locking the row; returns its status, student,
/// original session and the staff responsible for it.
async fn lock_makeup_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    makeup_id: &str,
) -> Result<sqlx::postgres::PgRow, ApiError> {
    let row = sqlx::query(
        "SELECT m.status, m.student_id::text AS student_id, \
             m.original_session_id::text AS original_session_id, \
             m.instructor_id::text AS instructor_id, \
             COALESCE(ts.teacher_id, tc.teacher_id)::text \
                 AS target_teacher_id, \
             COALESCE(ts.assistant_id, tc.assistant_id)::text \
                 AS target_assistant_id \
         FROM makeup_sessions m \
         LEFT JOIN class_sessions ts ON ts.id = m.target_session_id \
         LEFT JOIN classes tc ON tc.id = m.target_class_id \
         WHERE m.id = $1::uuid AND m.center_id = $2::uuid \
           AND m.deleted_at IS NULL \
         FOR UPDATE OF m",
    )
    .bind(makeup_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.ok_or_else(makeup_session_not_found)
}

/// `PUT /api/v1/makeup-sessions/{id}/attend` — confirm the
/// student attended (default) or was a no-show (FR-MAKEUP-03);
/// attendance flips the original attendance to `made_up`.
#[utoipa::path(
    put,
    path = "/api/v1/makeup-sessions/{id}/attend",
    tag = "makeup",
    description = "Confirm the outcome of a scheduled makeup (FR-MAKEUP-03): body outcome attended (default when omitted) or absent for a no-show, with optional note up to 1000 characters. Attended flips the original session attendance from absent/excused to made_up in the same transaction, so summaries count it as present, the absence streak and alerts clear and the student keeps graduation attendance eligibility; a no-show leaves the original absence untouched and the student returns to the needs queue. A missing, other-center or out-of-scope makeup answers MAKEUP_SESSION_NOT_FOUND, an already resolved one INVALID_STATE_TRANSITION. Requires permission makeup-sessions:attend (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR whole center; TEACHER/TA only makeups they instruct or whose target session they teach/assist).",
    params(("id" = String, Path, description = "Makeup session id")),
    request_body = AttendMakeupSessionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Resolved makeup session", body = Envelope<MakeupSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn attend_makeup_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(makeup_id): Path<String>,
    Json(body): Json<AttendMakeupSessionRequest>,
) -> Result<Json<Envelope<MakeupSession>>, ApiError> {
    let (caller, center_id, roles) = require_makeup(
        &state,
        &headers,
        "makeup-sessions:attend",
        &MAKEUP_ATTEND_ROLES,
    )
    .await?;
    let outcome = MakeupOutcome::parse(body.outcome.as_deref())?;
    let note = validate_makeup_note(
        body.note.as_deref(),
        "note must be at most 1000 characters.",
    )?;
    let makeup_id = makeup_id.trim();
    if uuid::Uuid::parse_str(makeup_id).is_err() {
        return Err(makeup_session_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let row = lock_makeup_tx(&mut tx, &center_id, makeup_id).await?;
    // TEACHER/TA confirm only makeups they are responsible for;
    // out of scope reads as not found, like other staff scopes.
    if !makeup_whole_center(&roles) {
        let responsible = [
            row.try_get::<Option<String>, _>("instructor_id")?,
            row.try_get::<Option<String>, _>("target_teacher_id")?,
            row.try_get::<Option<String>, _>("target_assistant_id")?,
        ];
        if !responsible
            .iter()
            .any(|staff| staff.as_deref() == Some(caller.user_id()))
        {
            return Err(makeup_session_not_found());
        }
    }
    let status: String = row.try_get("status")?;
    if status != "scheduled" {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "This makeup was already resolved.",
        );
        error.details = Some(serde_json::json!({ "makeupStatus": status }));
        return Err(error);
    }
    let student_id: String = row.try_get("student_id")?;
    let original_session_id: String = row.try_get("original_session_id")?;
    sqlx::query(
        "UPDATE makeup_sessions \
         SET status = $3, outcome_note = $4, resolved_at = now(), \
             resolved_by = $5::uuid, updated_by = $5::uuid, \
             updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'scheduled' AND deleted_at IS NULL",
    )
    .bind(makeup_id)
    .bind(&center_id)
    .bind(outcome.resulting_status())
    .bind(note.as_deref())
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if outcome == MakeupOutcome::Attended {
        // Sync the original attendance: absent/excused becomes
        // made_up. If staff already corrected the row to present
        // by hand it stays as corrected; the attended makeup row
        // remains the makeup record either way.
        sqlx::query(
            "UPDATE student_attendance \
             SET status = 'made_up', marked_by = $4::uuid, \
                 marked_at = now(), updated_at = now() \
             WHERE session_id = $1::uuid AND student_id = $2::uuid \
               AND center_id = $3::uuid \
               AND status IN ('absent', 'excused') \
               AND deleted_at IS NULL",
        )
        .bind(&original_session_id)
        .bind(&student_id)
        .bind(&center_id)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        match outcome {
            MakeupOutcome::Attended => "coordinator.makeup_attended",
            MakeupOutcome::Absent => "coordinator.makeup_absent",
        },
        "makeup_session",
        makeup_id,
    )
    .await?;
    let resolved = load_makeup_tx(&mut tx, &center_id, makeup_id).await?;
    tx.commit().await?;
    Ok(Envelope::ok(resolved))
}

/// `PUT /api/v1/makeup-sessions/{id}/cancel` — cancel a scheduled
/// makeup; the student returns to the needs queue.
#[utoipa::path(
    put,
    path = "/api/v1/makeup-sessions/{id}/cancel",
    tag = "makeup",
    description = "Cancel a scheduled makeup with an optional note up to 1000 characters; the original absence is untouched, so the student returns to the needs queue and can be scheduled again. A missing or other-center makeup answers MAKEUP_SESSION_NOT_FOUND, an already resolved one INVALID_STATE_TRANSITION. Requires permission makeup-sessions:update (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(("id" = String, Path, description = "Makeup session id")),
    request_body = CancelMakeupSessionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Cancelled makeup session", body = Envelope<MakeupSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_makeup_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(makeup_id): Path<String>,
    Json(body): Json<CancelMakeupSessionRequest>,
) -> Result<Json<Envelope<MakeupSession>>, ApiError> {
    let (caller, center_id, _roles) = require_makeup(
        &state,
        &headers,
        "makeup-sessions:update",
        &MAKEUP_COORDINATOR_ROLES,
    )
    .await?;
    let note = validate_makeup_note(
        body.note.as_deref(),
        "note must be at most 1000 characters.",
    )?;
    let makeup_id = makeup_id.trim();
    if uuid::Uuid::parse_str(makeup_id).is_err() {
        return Err(makeup_session_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let row = lock_makeup_tx(&mut tx, &center_id, makeup_id).await?;
    let status: String = row.try_get("status")?;
    if status != "scheduled" {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Only a scheduled makeup can be cancelled.",
        );
        error.details = Some(serde_json::json!({ "makeupStatus": status }));
        return Err(error);
    }
    sqlx::query(
        "UPDATE makeup_sessions \
         SET status = 'cancelled', outcome_note = $3, \
             resolved_at = now(), resolved_by = $4::uuid, \
             updated_by = $4::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'scheduled' AND deleted_at IS NULL",
    )
    .bind(makeup_id)
    .bind(&center_id)
    .bind(note.as_deref())
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "coordinator.makeup_cancelled",
        "makeup_session",
        makeup_id,
    )
    .await?;
    let cancelled = load_makeup_tx(&mut tx, &center_id, makeup_id).await?;
    tx.commit().await?;
    Ok(Envelope::ok(cancelled))
}

// ---------------------------------------------------------------------
// Session incident reports (FR-COORD-INCIDENT-01)
// ---------------------------------------------------------------------

/// Roles that handle incidents (status/resolution) and read/report
/// for the whole center (RBAC matrix section 3.3).
const INCIDENT_COORDINATOR_ROLES: [&str; 3] =
    ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may read and report incidents at all; TEACHER/TA are
/// narrowed in the handler to sessions they effectively teach or
/// assist (report) and to those sessions' incidents plus their own
/// reports (read).
const INCIDENT_READ_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
];
/// Description/immediate-action/resolution-note caps, mirrored by
/// the CHECK constraints in migration 0035.
const MAX_INCIDENT_DESCRIPTION_CHARS: usize = 2000;
const MAX_INCIDENT_ACTION_CHARS: usize = 1000;

/// Classified operational incident kind (FR-COORD-INCIDENT-01):
/// facility failures, a teacher falling ill mid-session, or an
/// emergency room/online-link change; `other` is the free-form
/// fallback explained in the description.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum IncidentCategory {
    PowerOutage,
    NetworkOutage,
    EquipmentFailure,
    FacilityIssue,
    TeacherUnavailable,
    RoomOrLinkChange,
    Other,
}

impl IncidentCategory {
    fn as_str(self) -> &'static str {
        match self {
            IncidentCategory::PowerOutage => "power_outage",
            IncidentCategory::NetworkOutage => "network_outage",
            IncidentCategory::EquipmentFailure => "equipment_failure",
            IncidentCategory::FacilityIssue => "facility_issue",
            IncidentCategory::TeacherUnavailable => "teacher_unavailable",
            IncidentCategory::RoomOrLinkChange => "room_or_link_change",
            IncidentCategory::Other => "other",
        }
    }

    fn parse(raw: &str) -> Result<Self, ApiError> {
        match raw.trim().to_lowercase().as_str() {
            "power_outage" => Ok(IncidentCategory::PowerOutage),
            "network_outage" => Ok(IncidentCategory::NetworkOutage),
            "equipment_failure" => Ok(IncidentCategory::EquipmentFailure),
            "facility_issue" => Ok(IncidentCategory::FacilityIssue),
            "teacher_unavailable" => Ok(IncidentCategory::TeacherUnavailable),
            "room_or_link_change" => Ok(IncidentCategory::RoomOrLinkChange),
            "other" => Ok(IncidentCategory::Other),
            _ => Err(ApiError::validation(
                "category must be power_outage, network_outage, \
                 equipment_failure, facility_issue, \
                 teacher_unavailable, room_or_link_change or other.",
            )),
        }
    }

    const ALL: [IncidentCategory; 7] = [
        IncidentCategory::PowerOutage,
        IncidentCategory::NetworkOutage,
        IncidentCategory::EquipmentFailure,
        IncidentCategory::FacilityIssue,
        IncidentCategory::TeacherUnavailable,
        IncidentCategory::RoomOrLinkChange,
        IncidentCategory::Other,
    ];
}

/// Reporter-assessed severity, kept for the board/technical report.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum IncidentSeverity {
    Low,
    Medium,
    High,
    Critical,
}

impl IncidentSeverity {
    fn as_str(self) -> &'static str {
        match self {
            IncidentSeverity::Low => "low",
            IncidentSeverity::Medium => "medium",
            IncidentSeverity::High => "high",
            IncidentSeverity::Critical => "critical",
        }
    }

    fn parse(raw: &str) -> Result<Self, ApiError> {
        match raw.trim().to_lowercase().as_str() {
            "low" => Ok(IncidentSeverity::Low),
            "medium" => Ok(IncidentSeverity::Medium),
            "high" => Ok(IncidentSeverity::High),
            "critical" => Ok(IncidentSeverity::Critical),
            _ => Err(ApiError::validation(
                "severity must be low, medium, high or critical.",
            )),
        }
    }

    const ALL: [IncidentSeverity; 4] = [
        IncidentSeverity::Low,
        IncidentSeverity::Medium,
        IncidentSeverity::High,
        IncidentSeverity::Critical,
    ];
}

/// Handling lifecycle: `open` -> `in_progress` -> `resolved` ->
/// `closed`, with `resolved` reopening to `in_progress` and
/// `closed` terminal. An
/// incident fixed on the spot may jump open -> resolved directly.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum IncidentStatus {
    Open,
    InProgress,
    Resolved,
    Closed,
}

impl IncidentStatus {
    fn as_str(self) -> &'static str {
        match self {
            IncidentStatus::Open => "open",
            IncidentStatus::InProgress => "in_progress",
            IncidentStatus::Resolved => "resolved",
            IncidentStatus::Closed => "closed",
        }
    }

    fn parse(raw: &str) -> Result<Self, ApiError> {
        match raw.trim().to_lowercase().as_str() {
            "open" => Ok(IncidentStatus::Open),
            "in_progress" => Ok(IncidentStatus::InProgress),
            "resolved" => Ok(IncidentStatus::Resolved),
            "closed" => Ok(IncidentStatus::Closed),
            _ => Err(ApiError::validation(
                "status must be open, in_progress, resolved or closed.",
            )),
        }
    }

    fn from_stored(raw: &str) -> Option<Self> {
        match raw {
            "open" => Some(IncidentStatus::Open),
            "in_progress" => Some(IncidentStatus::InProgress),
            "resolved" => Some(IncidentStatus::Resolved),
            "closed" => Some(IncidentStatus::Closed),
            _ => None,
        }
    }

    const ALL: [IncidentStatus; 4] = [
        IncidentStatus::Open,
        IncidentStatus::InProgress,
        IncidentStatus::Resolved,
        IncidentStatus::Closed,
    ];
}

/// Whether the lifecycle may move `from` -> `to`. Staying in the
/// same status is allowed so the resolution note/severity can be
/// corrected without a state change; closed never moves again.
fn incident_transition_allowed(from: IncidentStatus, to: IncidentStatus) -> bool {
    use IncidentStatus::{Closed, InProgress, Open, Resolved};
    matches!(
        (from, to),
        (Open, Open | InProgress | Resolved)
            | (InProgress, InProgress | Resolved)
            | (Resolved, Resolved | InProgress | Closed)
            | (Closed, Closed)
    )
}

/// One validated incident report ready to store.
struct ValidatedIncident {
    category: IncidentCategory,
    severity: IncidentSeverity,
    description: String,
    immediate_action: Option<String>,
    occurred_at: Option<String>,
}

fn validate_incident(
    category: &str,
    severity: Option<&str>,
    description: &str,
    immediate_action: Option<&str>,
    occurred_at: Option<&str>,
) -> Result<ValidatedIncident, ApiError> {
    let category = IncidentCategory::parse(category)?;
    let severity = match severity.map(str::trim).filter(|value| !value.is_empty()) {
        None => IncidentSeverity::Medium,
        Some(value) => IncidentSeverity::parse(value)?,
    };
    let description = description.trim();
    if description.is_empty() || description.chars().count() > MAX_INCIDENT_DESCRIPTION_CHARS {
        return Err(ApiError::validation(
            "description must be between 1 and 2000 characters.",
        ));
    }
    let immediate_action = match immediate_action.map(str::trim) {
        None | Some("") => None,
        Some(value) if value.chars().count() <= MAX_INCIDENT_ACTION_CHARS => {
            Some(value.to_string())
        }
        Some(_) => {
            return Err(ApiError::validation(
                "immediateAction must be at most 1000 characters.",
            ))
        }
    };
    let occurred_at = match occurred_at.map(str::trim) {
        None | Some("") => None,
        Some(value) if is_iso_timestamp(value) => Some(value.to_string()),
        Some(_) => {
            return Err(ApiError::validation(
                "occurredAt must be an ISO-8601 timestamp with offset.",
            ))
        }
    };
    Ok(ValidatedIncident {
        category,
        severity,
        description: description.to_string(),
        immediate_action,
        occurred_at,
    })
}

/// One validated incident update: target status plus optional
/// resolution note and severity correction.
struct ValidatedIncidentUpdate {
    status: IncidentStatus,
    resolution_note: Option<String>,
    severity: Option<IncidentSeverity>,
}

fn validate_incident_update(
    status: &str,
    resolution_note: Option<&str>,
    severity: Option<&str>,
) -> Result<ValidatedIncidentUpdate, ApiError> {
    let status = IncidentStatus::parse(status)?;
    let resolution_note = match resolution_note.map(str::trim) {
        None | Some("") => None,
        Some(value) if value.chars().count() <= MAX_INCIDENT_ACTION_CHARS => {
            Some(value.to_string())
        }
        Some(_) => {
            return Err(ApiError::validation(
                "resolutionNote must be at most 1000 characters.",
            ))
        }
    };
    let severity = match severity.map(str::trim).filter(|value| !value.is_empty()) {
        None => None,
        Some(value) => Some(IncidentSeverity::parse(value)?),
    };
    Ok(ValidatedIncidentUpdate {
        status,
        resolution_note,
        severity,
    })
}

fn has_incident_role(roles: &[String], allowed: &[&str]) -> bool {
    roles.iter().any(|role| allowed.contains(&role.as_str()))
}

/// Whether the caller reads/reports incidents for the whole center
/// instead of only their own sessions.
fn incident_whole_center(roles: &[String]) -> bool {
    has_incident_role(roles, &INCIDENT_COORDINATOR_ROLES)
}

/// Validated incident list filters: (status, severity, category).
type IncidentFilters = (Option<String>, Option<String>, Option<String>);

/// Validates the optional list filters (status / severity /
/// category); empty means unfiltered, unknown values are a
/// validation error like the other coordinator lists.
fn validate_incident_filters(
    status: Option<&str>,
    severity: Option<&str>,
    category: Option<&str>,
) -> Result<IncidentFilters, ApiError> {
    let status = match status.map(str::trim).filter(|value| !value.is_empty()) {
        None => None,
        Some(value) => Some(IncidentStatus::parse(value)?.as_str().to_string()),
    };
    let severity = match severity.map(str::trim).filter(|value| !value.is_empty()) {
        None => None,
        Some(value) => Some(IncidentSeverity::parse(value)?.as_str().to_string()),
    };
    let category = match category.map(str::trim).filter(|value| !value.is_empty()) {
        None => None,
        Some(value) => Some(IncidentCategory::parse(value)?.as_str().to_string()),
    };
    Ok((status, severity, category))
}

/// Validates the optional summary window (occurred-at bounds,
/// ISO-8601 with offset; empty means unbounded).
fn validate_incident_window(
    from: Option<&str>,
    to: Option<&str>,
) -> Result<(Option<String>, Option<String>), ApiError> {
    let bound = |raw: Option<&str>| -> Result<Option<String>, ApiError> {
        match raw.map(str::trim) {
            None | Some("") => Ok(None),
            Some(value) if is_iso_timestamp(value) => Ok(Some(value.to_string())),
            Some(_) => Err(ApiError::validation(
                "from/to must be ISO-8601 timestamps with offset.",
            )),
        }
    };
    Ok((bound(from)?, bound(to)?))
}

/// Report-incident request body; the session comes from the path.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateIncidentRequest {
    /// `power_outage`, `network_outage`, `equipment_failure`,
    /// `facility_issue`, `teacher_unavailable`,
    /// `room_or_link_change` or `other`.
    pub category: String,
    /// `low`, `medium` (default), `high` or `critical`.
    pub severity: Option<String>,
    /// What happened, 1-2000 characters after trimming.
    pub description: String,
    /// Immediate action taken on the spot, at most 1000 characters.
    pub immediate_action: Option<String>,
    /// When it happened, ISO-8601 with offset; defaults to now.
    pub occurred_at: Option<String>,
}

/// Update-incident request body (coordinator handling).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateIncidentRequest {
    /// `open`, `in_progress`, `resolved` or `closed`.
    pub status: String,
    /// How it was resolved, at most 1000 characters; required
    /// (here or already stored) when resolving or closing.
    pub resolution_note: Option<String>,
    /// Optional severity correction.
    pub severity: Option<String>,
}

/// One session incident report with its session/class resolved for
/// display.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionIncident {
    pub id: String,
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub session_starts_at: String,
    pub session_ends_at: String,
    pub session_topic: Option<String>,
    pub room_code: Option<String>,
    pub room_name: Option<String>,
    /// `power_outage`, `network_outage`, `equipment_failure`,
    /// `facility_issue`, `teacher_unavailable`,
    /// `room_or_link_change` or `other`.
    pub category: String,
    /// `low`, `medium`, `high` or `critical`.
    pub severity: String,
    /// `open`, `in_progress`, `resolved` or `closed`.
    pub status: String,
    pub description: String,
    /// Immediate action taken on the spot; null when none recorded.
    pub immediate_action: Option<String>,
    /// Resolution handling note; null until recorded.
    pub resolution_note: Option<String>,
    pub occurred_at: String,
    pub reported_by: Option<String>,
    pub reported_by_name: Option<String>,
    pub resolved_at: Option<String>,
    pub resolved_by: Option<String>,
    pub resolved_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One labelled count of the incident summary.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct IncidentCount {
    pub key: String,
    pub count: i64,
}

/// Incident totals for the board/technical report, computed on
/// read over the caller's scope and the optional occurred-at
/// window; every category/severity/status key is present, zero
/// counts included, so the report shape is stable.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct IncidentSummary {
    pub total: i64,
    /// Still needing handling (`open` + `in_progress`).
    pub unresolved: i64,
    /// Unresolved `critical` incidents.
    pub critical_unresolved: i64,
    pub by_category: Vec<IncidentCount>,
    pub by_severity: Vec<IncidentCount>,
    pub by_status: Vec<IncidentCount>,
}

/// Pure summary aggregation over grouped
/// (category, severity, status, count) rows.
fn summarize_incidents(rows: &[(String, String, String, i64)]) -> IncidentSummary {
    let mut by_category: Vec<IncidentCount> = IncidentCategory::ALL
        .iter()
        .map(|category| IncidentCount {
            key: category.as_str().to_string(),
            count: 0,
        })
        .collect();
    let mut by_severity: Vec<IncidentCount> = IncidentSeverity::ALL
        .iter()
        .map(|severity| IncidentCount {
            key: severity.as_str().to_string(),
            count: 0,
        })
        .collect();
    let mut by_status: Vec<IncidentCount> = IncidentStatus::ALL
        .iter()
        .map(|status| IncidentCount {
            key: status.as_str().to_string(),
            count: 0,
        })
        .collect();
    let mut total = 0_i64;
    let mut unresolved = 0_i64;
    let mut critical_unresolved = 0_i64;
    for (category, severity, status, count) in rows {
        total += count;
        if let Some(slot) = by_category.iter_mut().find(|slot| &slot.key == category) {
            slot.count += count;
        }
        if let Some(slot) = by_severity.iter_mut().find(|slot| &slot.key == severity) {
            slot.count += count;
        }
        if let Some(slot) = by_status.iter_mut().find(|slot| &slot.key == status) {
            slot.count += count;
        }
        if status == "open" || status == "in_progress" {
            unresolved += count;
            if severity == "critical" {
                critical_unresolved += count;
            }
        }
    }
    IncidentSummary {
        total,
        unresolved,
        critical_unresolved,
        by_category,
        by_severity,
        by_status,
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct IncidentPageQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional `open` / `in_progress` / `resolved` / `closed`
    /// filter.
    pub status: Option<String>,
    /// Optional `low` / `medium` / `high` / `critical` filter.
    pub severity: Option<String>,
    /// Optional category filter.
    pub category: Option<String>,
    /// Optional session filter.
    pub session_id: Option<String>,
    /// Optional class filter.
    pub class_id: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct IncidentSummaryQuery {
    /// Optional occurred-at lower bound, ISO-8601 with offset.
    pub from: Option<String>,
    /// Optional occurred-at upper bound, ISO-8601 with offset.
    pub to: Option<String>,
}

fn incident_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "INCIDENT_NOT_FOUND",
        "Session incident not found.",
    )
}

/// Requires the given incident permission, a center scope and an
/// incident matrix role; returns the caller, their center id and
/// their role codes (the scope checks use them again).
async fn require_incident(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<(Authorized, String, Vec<String>), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_incident_role(&roles, allowed_roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id, roles))
}

const INCIDENT_SELECT: &str = "SELECT i.id::text AS id, \
     i.session_id::text AS session_id, \
     i.class_id::text AS class_id, \
     c.code AS class_code, c.name AS class_name, \
     s.starts_at::text AS session_starts_at, \
     s.ends_at::text AS session_ends_at, \
     s.topic AS session_topic, \
     r.code AS room_code, r.name AS room_name, \
     i.category, i.severity, i.status, i.description, \
     i.immediate_action, i.resolution_note, \
     i.occurred_at::text AS occurred_at, \
     i.reported_by::text AS reported_by, \
     rep.full_name AS reported_by_name, \
     i.resolved_at::text AS resolved_at, \
     i.resolved_by::text AS resolved_by, \
     res.full_name AS resolved_by_name, \
     i.created_at::text AS created_at, \
     i.updated_at::text AS updated_at \
     FROM session_incidents i \
     JOIN class_sessions s ON s.id = i.session_id \
     JOIN classes c ON c.id = i.class_id \
     LEFT JOIN rooms r ON r.id = s.room_id \
     LEFT JOIN users rep ON rep.id = i.reported_by \
     LEFT JOIN users res ON res.id = i.resolved_by";

fn incident_from_row(row: &sqlx::postgres::PgRow) -> Result<SessionIncident, ApiError> {
    Ok(SessionIncident {
        id: row.try_get("id")?,
        session_id: row.try_get("session_id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        session_starts_at: row.try_get("session_starts_at")?,
        session_ends_at: row.try_get("session_ends_at")?,
        session_topic: row.try_get("session_topic")?,
        room_code: row.try_get("room_code")?,
        room_name: row.try_get("room_name")?,
        category: row.try_get("category")?,
        severity: row.try_get("severity")?,
        status: row.try_get("status")?,
        description: row.try_get("description")?,
        immediate_action: row.try_get("immediate_action")?,
        resolution_note: row.try_get("resolution_note")?,
        occurred_at: row.try_get("occurred_at")?,
        reported_by: row.try_get("reported_by")?,
        reported_by_name: row.try_get("reported_by_name")?,
        resolved_at: row.try_get("resolved_at")?,
        resolved_by: row.try_get("resolved_by")?,
        resolved_by_name: row.try_get("resolved_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Loads one live incident of the center inside a transaction.
async fn load_incident_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    incident_id: &str,
) -> Result<SessionIncident, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{INCIDENT_SELECT} \
         WHERE i.id = $1::uuid AND i.center_id = $2::uuid \
           AND i.deleted_at IS NULL"
    )))
    .bind(incident_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.as_ref()
        .map(incident_from_row)
        .transpose()?
        .ok_or_else(incident_not_found)
}

/// Caller-scope fragment shared by the list and summary reads:
/// coordinator roles see the whole center; TEACHER/TA only
/// incidents they reported or of sessions they effectively teach
/// or assist (session assignment, else class assignment).
/// Parameters, in order: whole-center flag, caller id.
const INCIDENT_SCOPE: &str = "($WHOLE OR i.reported_by = $CALLER::uuid \
     OR COALESCE(s.teacher_id, c.teacher_id) = $CALLER::uuid \
     OR COALESCE(s.assistant_id, c.assistant_id) = $CALLER::uuid)";

fn incident_scope(whole_param: usize, caller_param: usize) -> String {
    INCIDENT_SCOPE
        .replace("$WHOLE", &format!("${whole_param}"))
        .replace("$CALLER", &format!("${caller_param}"))
}

/// `POST /api/v1/coordinator/sessions/{id}/incidents` — report one
/// operational incident for a session, with the audit row in the
/// same transaction.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/sessions/{id}/incidents",
    tag = "coordinator",
    description = "Report an operational incident for one class session (FR-COORD-INCIDENT-01): category power_outage/network_outage/equipment_failure/facility_issue/teacher_unavailable/room_or_link_change/other, severity low/medium (default)/high/critical, description 1-2000 characters, optional immediateAction up to 1000 characters (the on-the-spot handling, e.g. moved room or switched to the online link) and optional occurredAt ISO-8601 with offset (default now). The incident starts open; no Zalo/SMS/push alert is sent yet (phase-9 channel) — use the class broadcast to notify the class, this log is the operations record for the board/technical report. A missing, other-center or out-of-scope session answers SESSION_NOT_FOUND, a cancelled session SESSION_CANCELLED. Requires permission coordinator:incidents-report (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR whole center; TEACHER/TA only sessions they effectively teach or assist).",
    params(("id" = String, Path, description = "Class session id")),
    request_body = CreateIncidentRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Reported session incident", body = Envelope<SessionIncident>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_session_incident(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(body): Json<CreateIncidentRequest>,
) -> Result<Json<Envelope<SessionIncident>>, ApiError> {
    let (caller, center_id, roles) = require_incident(
        &state,
        &headers,
        "coordinator:incidents-report",
        &INCIDENT_READ_ROLES,
    )
    .await?;
    let validated = validate_incident(
        &body.category,
        body.severity.as_deref(),
        &body.description,
        body.immediate_action.as_deref(),
        body.occurred_at.as_deref(),
    )?;
    let session_id = session_id.trim();
    if uuid::Uuid::parse_str(session_id).is_err() {
        return Err(session_not_found());
    }
    let mut tx = state.pool.begin().await?;
    // Lock the session row so its class/staff assignment cannot
    // change under the report; a missing or other-center session
    // answers SESSION_NOT_FOUND like a missing record.
    let session = sqlx::query(
        "SELECT s.class_id::text AS class_id, s.status, \
             COALESCE(s.teacher_id, c.teacher_id)::text \
                 AS effective_teacher_id, \
             COALESCE(s.assistant_id, c.assistant_id)::text \
                 AS effective_assistant_id \
         FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL AND c.deleted_at IS NULL \
         FOR SHARE OF s",
    )
    .bind(session_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(session) = session else {
        return Err(session_not_found());
    };
    let class_id: String = session.try_get("class_id")?;
    let session_status: String = session.try_get("status")?;
    let effective_teacher_id: Option<String> = session.try_get("effective_teacher_id")?;
    let effective_assistant_id: Option<String> = session.try_get("effective_assistant_id")?;
    // TEACHER/TA report only their own sessions; another teacher's
    // session answers like a missing one so its existence (and
    // staffing) is not leaked.
    if !incident_whole_center(&roles)
        && effective_teacher_id.as_deref() != Some(caller.user_id())
        && effective_assistant_id.as_deref() != Some(caller.user_id())
    {
        return Err(session_not_found());
    }
    if session_status == "cancelled" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "SESSION_CANCELLED",
            "Class session has been cancelled.",
        ));
    }
    let incident_id: String = sqlx::query_scalar(
        "INSERT INTO session_incidents \
             (center_id, session_id, class_id, category, severity, \
              description, immediate_action, occurred_at, \
              reported_by, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, $7, \
                 COALESCE($8::timestamptz, now()), \
                 $9::uuid, $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(session_id)
    .bind(&class_id)
    .bind(validated.category.as_str())
    .bind(validated.severity.as_str())
    .bind(&validated.description)
    .bind(&validated.immediate_action)
    .bind(&validated.occurred_at)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "coordinator.incident_reported",
        "session_incident",
        &incident_id,
    )
    .await?;
    let deliveries = triggers::incident_created_deliveries_tx(
        &mut tx,
        &center_id,
        &incident_id,
        caller.user_id(),
    )
    .await?;
    let trigger_events = triggers::emit_trigger_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        triggers::TriggerBatch {
            kind: "incident_created",
            category: "SCHEDULE",
            link_path: Some("/dashboard/incidents"),
            deliveries,
        },
    )
    .await?;
    let incident = load_incident_tx(&mut tx, &center_id, &incident_id).await?;
    tx.commit().await?;
    triggers::publish_trigger_events(&state, &center_id, &trigger_events);
    Ok(Envelope::ok(incident))
}

/// `GET /api/v1/coordinator/incidents` — incident list, newest
/// first, paginated 20 by default.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/incidents",
    tag = "coordinator",
    description = "Session incident reports of the caller's center, newest first; optional status/severity/category/sessionId/classId filters, paginated page/perPage (default 20, max 100). Requires permission coordinator:incidents-read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR whole center; TEACHER/TA only incidents they reported or of sessions they effectively teach or assist).",
    params(IncidentPageQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Incident page", body = Envelope<Vec<SessionIncident>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_session_incidents(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<IncidentPageQuery>,
) -> Result<Json<Envelope<Vec<SessionIncident>>>, ApiError> {
    let (caller, center_id, roles) = require_incident(
        &state,
        &headers,
        "coordinator:incidents-read",
        &INCIDENT_READ_ROLES,
    )
    .await?;
    let (status, severity, category) = validate_incident_filters(
        query.status.as_deref(),
        query.severity.as_deref(),
        query.category.as_deref(),
    )?;
    // A malformed session/class filter matches nothing instead of
    // erroring, like the other list filters; it never widens scope.
    let session_filter = query
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let class_filter = query
        .class_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if session_filter
        .as_deref()
        .is_some_and(|value| uuid::Uuid::parse_str(value).is_err())
        || class_filter
            .as_deref()
            .is_some_and(|value| uuid::Uuid::parse_str(value).is_err())
    {
        let (page, per_page) = normalize_pagination(query.page, query.per_page);
        return Ok(Envelope::paged(Vec::new(), page_meta(page, per_page, 0)));
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let filter = format!(
        "WHERE i.center_id = $1::uuid AND i.deleted_at IS NULL \
         AND ($2::text IS NULL OR i.status = $2) \
         AND ($3::text IS NULL OR i.severity = $3) \
         AND ($4::text IS NULL OR i.category = $4) \
         AND ($5::uuid IS NULL OR i.session_id = $5::uuid) \
         AND ($6::uuid IS NULL OR i.class_id = $6::uuid) \
         AND {}",
        incident_scope(7, 8)
    );
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM session_incidents i \
         JOIN class_sessions s ON s.id = i.session_id \
         JOIN classes c ON c.id = i.class_id {filter}"
    )))
    .bind(&center_id)
    .bind(status.as_deref())
    .bind(severity.as_deref())
    .bind(category.as_deref())
    .bind(session_filter.as_deref())
    .bind(class_filter.as_deref())
    .bind(incident_whole_center(&roles))
    .bind(caller.user_id())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{INCIDENT_SELECT} {filter} \
         ORDER BY i.created_at DESC, i.id DESC \
         LIMIT $9 OFFSET $10"
    )))
    .bind(&center_id)
    .bind(status.as_deref())
    .bind(severity.as_deref())
    .bind(category.as_deref())
    .bind(session_filter.as_deref())
    .bind(class_filter.as_deref())
    .bind(incident_whole_center(&roles))
    .bind(caller.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(incident_from_row(row)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `PUT /api/v1/coordinator/incidents/{id}` — coordinator handling:
/// move the lifecycle, record the resolution, correct severity.
#[utoipa::path(
    put,
    path = "/api/v1/coordinator/incidents/{id}",
    tag = "coordinator",
    description = "Update incident handling (FR-COORD-INCIDENT-01): body status open/in_progress/resolved/closed with optional resolutionNote up to 1000 characters and optional severity correction. Allowed moves: open -> in_progress/resolved, in_progress -> resolved, resolved -> in_progress (reopen, clears resolvedBy/resolvedAt) or closed; staying in the same status only corrects the note/severity, closed is terminal, anything else answers INVALID_STATE_TRANSITION with details.incidentStatus. Resolving or closing requires a resolutionNote in the body or already stored. Resolving/closing stamps resolvedBy/resolvedAt. A missing or other-center incident answers INCIDENT_NOT_FOUND. Requires permission coordinator:incidents-update (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(("id" = String, Path, description = "Session incident id")),
    request_body = UpdateIncidentRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated session incident", body = Envelope<SessionIncident>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_session_incident(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(incident_id): Path<String>,
    Json(body): Json<UpdateIncidentRequest>,
) -> Result<Json<Envelope<SessionIncident>>, ApiError> {
    let (caller, center_id, _roles) = require_incident(
        &state,
        &headers,
        "coordinator:incidents-update",
        &INCIDENT_COORDINATOR_ROLES,
    )
    .await?;
    let validated = validate_incident_update(
        &body.status,
        body.resolution_note.as_deref(),
        body.severity.as_deref(),
    )?;
    let incident_id = incident_id.trim();
    if uuid::Uuid::parse_str(incident_id).is_err() {
        return Err(incident_not_found());
    }
    let mut tx = state.pool.begin().await?;
    // Lock the incident row so two handlers cannot race the
    // lifecycle.
    let current = sqlx::query(
        "SELECT status, resolution_note FROM session_incidents \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(incident_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(current) = current else {
        return Err(incident_not_found());
    };
    let current_status: String = current.try_get("status")?;
    let stored_note: Option<String> = current.try_get("resolution_note")?;
    let from = IncidentStatus::from_stored(&current_status).ok_or_else(incident_not_found)?;
    if !incident_transition_allowed(from, validated.status) {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "This incident cannot move to that status.",
        );
        error.details = Some(serde_json::json!({ "incidentStatus": current_status }));
        return Err(error);
    }
    let resolution_note = validated.resolution_note.clone().or(stored_note);
    if matches!(
        validated.status,
        IncidentStatus::Resolved | IncidentStatus::Closed
    ) && resolution_note.is_none()
    {
        return Err(ApiError::validation(
            "resolutionNote is required when resolving or closing an incident.",
        ));
    }
    // Resolved/closed stamp the handler (keeping the first stamp
    // when only correcting the note); reopening clears it, which
    // the migration CHECK pairs with the status.
    sqlx::query(
        "UPDATE session_incidents \
         SET status = $3, \
             severity = COALESCE($4, severity), \
             resolution_note = $5, \
             resolved_at = CASE \
                 WHEN $3 IN ('resolved', 'closed') \
                     THEN COALESCE(resolved_at, now()) \
                 ELSE NULL END, \
             resolved_by = CASE \
                 WHEN $3 IN ('resolved', 'closed') \
                     THEN COALESCE(resolved_by, $6::uuid) \
                 ELSE NULL END, \
             updated_by = $6::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(incident_id)
    .bind(&center_id)
    .bind(validated.status.as_str())
    .bind(validated.severity.map(IncidentSeverity::as_str))
    .bind(resolution_note.as_deref())
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        match validated.status {
            IncidentStatus::Resolved => "coordinator.incident_resolved",
            IncidentStatus::Closed => "coordinator.incident_closed",
            _ => "coordinator.incident_updated",
        },
        "session_incident",
        incident_id,
    )
    .await?;
    let incident = load_incident_tx(&mut tx, &center_id, incident_id).await?;
    // Announce only entering resolved/closed from an open
    // state; note corrections in the same status stay silent.
    let deliveries = if matches!(
        validated.status,
        IncidentStatus::Resolved | IncidentStatus::Closed
    ) && !matches!(from, IncidentStatus::Resolved | IncidentStatus::Closed)
    {
        triggers::incident_resolved_deliveries_tx(
            &mut tx,
            &center_id,
            incident_id,
            caller.user_id(),
            incident.resolved_at.as_deref().unwrap_or_default(),
        )
        .await?
    } else {
        Vec::new()
    };
    let trigger_events = triggers::emit_trigger_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        triggers::TriggerBatch {
            kind: "incident_resolved",
            category: "SCHEDULE",
            link_path: Some("/dashboard/incidents"),
            deliveries,
        },
    )
    .await?;
    tx.commit().await?;
    triggers::publish_trigger_events(&state, &center_id, &trigger_events);
    Ok(Envelope::ok(incident))
}

/// `GET /api/v1/coordinator/incidents/summary` — counts by
/// category/severity/status for the board/technical report.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/incidents/summary",
    tag = "coordinator",
    description = "Incident summary for the board of directors / technical team report (FR-COORD-INCIDENT-01): total, unresolved (open + in_progress), unresolved critical, and counts by category, severity and status with every key present (zero counts included), computed on read over the caller's scope and the optional from/to occurred-at window (ISO-8601 with offset). Requires permission coordinator:incidents-read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR whole center; TEACHER/TA only incidents they reported or of sessions they effectively teach or assist).",
    params(IncidentSummaryQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Incident summary", body = Envelope<IncidentSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn incident_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<IncidentSummaryQuery>,
) -> Result<Json<Envelope<IncidentSummary>>, ApiError> {
    let (caller, center_id, roles) = require_incident(
        &state,
        &headers,
        "coordinator:incidents-read",
        &INCIDENT_READ_ROLES,
    )
    .await?;
    let (from, to) = validate_incident_window(query.from.as_deref(), query.to.as_deref())?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT i.category, i.severity, i.status, count(*) AS total \
         FROM session_incidents i \
         JOIN class_sessions s ON s.id = i.session_id \
         JOIN classes c ON c.id = i.class_id \
         WHERE i.center_id = $1::uuid AND i.deleted_at IS NULL \
           AND ($2::timestamptz IS NULL OR i.occurred_at >= $2::timestamptz) \
           AND ($3::timestamptz IS NULL OR i.occurred_at <= $3::timestamptz) \
           AND {} \
         GROUP BY i.category, i.severity, i.status",
        incident_scope(4, 5)
    )))
    .bind(&center_id)
    .bind(from.as_deref())
    .bind(to.as_deref())
    .bind(incident_whole_center(&roles))
    .bind(caller.user_id())
    .fetch_all(&state.pool)
    .await?;
    let mut grouped = Vec::with_capacity(rows.len());
    for row in &rows {
        grouped.push((
            row.try_get::<String, _>("category")?,
            row.try_get::<String, _>("severity")?,
            row.try_get::<String, _>("status")?,
            row.try_get::<i64, _>("total")?,
        ));
    }
    Ok(Envelope::ok(summarize_incidents(&grouped)))
}

// ---------------------------------------------------------------------
// Parent digest and student materials tracker
// (FR-COORD-DIGEST-01/02, FR-COORD-MAT-01)
// ---------------------------------------------------------------------

/// Roles that draft/publish digests and run the materials tracker
/// for the whole center (RBAC matrix section 3.3); same matrix-role
/// precedence as the other coordinator slices.
const DIGEST_COORDINATOR_ROLES: [&str; 3] =
    ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may read digests/progress at all; PARENT is narrowed
/// in the handler to digests snapshotted to the caller for a
/// still-linked child and to a linked child's progress report.
const DIGEST_READ_ROLES: [&str; 4] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "PARENT",
];
/// Title/summary/note caps, mirrored by the CHECK constraints in
/// migration 0036 so a stored digest stays readable in the inbox.
const MAX_DIGEST_TITLE_CHARS: usize = 160;
const MAX_DIGEST_SUMMARY_CHARS: usize = 2000;
const MAX_DIGEST_NOTE_CHARS: usize = 1000;
const MAX_MATERIAL_NOTE_CHARS: usize = 500;

/// Built-in digest template kinds (FR-COORD-DIGEST-01): the
/// coordinator picks one, edits the prefilled text, then publishes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DigestTemplateKind {
    LessonSummary,
    Praise,
    HomeworkReminder,
    Custom,
}

impl DigestTemplateKind {
    fn as_str(self) -> &'static str {
        match self {
            DigestTemplateKind::LessonSummary => "lesson_summary",
            DigestTemplateKind::Praise => "praise",
            DigestTemplateKind::HomeworkReminder => "homework_reminder",
            DigestTemplateKind::Custom => "custom",
        }
    }

    fn parse(raw: &str) -> Result<DigestTemplateKind, ApiError> {
        match raw.trim() {
            "lesson_summary" => Ok(DigestTemplateKind::LessonSummary),
            "praise" => Ok(DigestTemplateKind::Praise),
            "homework_reminder" => Ok(DigestTemplateKind::HomeworkReminder),
            "custom" => Ok(DigestTemplateKind::Custom),
            _ => Err(ApiError::validation(
                "templateKind must be lesson_summary, praise, homework_reminder or custom.",
            )),
        }
    }
}

/// One validated digest body: template kind plus trimmed text
/// fields and the optional target student.
struct ValidatedDigest {
    template_kind: DigestTemplateKind,
    title: String,
    lesson_summary: String,
    praise_note: Option<String>,
    homework_reminder: Option<String>,
    student_id: Option<String>,
}

fn validate_digest(
    template_kind: Option<&str>,
    title: &str,
    lesson_summary: &str,
    praise_note: Option<&str>,
    homework_reminder: Option<&str>,
    student_id: Option<&str>,
) -> Result<ValidatedDigest, ApiError> {
    let template_kind = match template_kind
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None => DigestTemplateKind::LessonSummary,
        Some(value) => DigestTemplateKind::parse(value)?,
    };
    let title = title.trim();
    if title.is_empty() || title.chars().count() > MAX_DIGEST_TITLE_CHARS {
        return Err(ApiError::validation(
            "title must be between 1 and 160 characters.",
        ));
    }
    let lesson_summary = lesson_summary.trim();
    if lesson_summary.is_empty() || lesson_summary.chars().count() > MAX_DIGEST_SUMMARY_CHARS {
        return Err(ApiError::validation(
            "lessonSummary must be between 1 and 2000 characters.",
        ));
    }
    let optional_note = |raw: Option<&str>, field: &'static str| match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) if value.chars().count() <= MAX_DIGEST_NOTE_CHARS => {
            Ok(Some(value.to_string()))
        }
        Some(_) => Err(ApiError::validation(field)),
    };
    let praise_note = optional_note(praise_note, "praiseNote must be at most 1000 characters.")?;
    let homework_reminder = optional_note(
        homework_reminder,
        "homeworkReminder must be at most 1000 characters.",
    )?;
    let student_id = match student_id.map(str::trim).filter(|value| !value.is_empty()) {
        None => None,
        Some(value) if uuid::Uuid::parse_str(value).is_ok() => Some(value.to_string()),
        Some(_) => return Err(student_not_found()),
    };
    Ok(ValidatedDigest {
        template_kind,
        title: title.to_string(),
        lesson_summary: lesson_summary.to_string(),
        praise_note,
        homework_reminder,
        student_id,
    })
}

/// Material item kinds of the welcome kit (FR-COORD-MAT-01); only
/// the uniform carries a size.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MaterialItemType {
    Uniform,
    Notebook,
    Backpack,
    TextbookKit,
}

impl MaterialItemType {
    const ALL: [MaterialItemType; 4] = [
        MaterialItemType::Uniform,
        MaterialItemType::Notebook,
        MaterialItemType::Backpack,
        MaterialItemType::TextbookKit,
    ];

    fn as_str(self) -> &'static str {
        match self {
            MaterialItemType::Uniform => "uniform",
            MaterialItemType::Notebook => "notebook",
            MaterialItemType::Backpack => "backpack",
            MaterialItemType::TextbookKit => "textbook_kit",
        }
    }

    fn parse(raw: &str) -> Result<MaterialItemType, ApiError> {
        match raw.trim() {
            "uniform" => Ok(MaterialItemType::Uniform),
            "notebook" => Ok(MaterialItemType::Notebook),
            "backpack" => Ok(MaterialItemType::Backpack),
            "textbook_kit" => Ok(MaterialItemType::TextbookKit),
            _ => Err(ApiError::validation(
                "itemType must be uniform, notebook, backpack or textbook_kit.",
            )),
        }
    }
}

/// One validated material preparation: item, uniform size and note.
struct ValidatedMaterial {
    item_type: MaterialItemType,
    size: Option<String>,
    note: Option<String>,
}

fn validate_material(
    item_type: &str,
    size: Option<&str>,
    note: Option<&str>,
) -> Result<ValidatedMaterial, ApiError> {
    let item_type = MaterialItemType::parse(item_type)?;
    let size = match size.map(str::trim).filter(|value| !value.is_empty()) {
        None => None,
        Some(value @ ("S" | "M" | "L" | "XL")) => Some(value.to_string()),
        Some(_) => return Err(ApiError::validation("size must be S, M, L or XL.")),
    };
    // The uniform needs a size; every other item must not carry one
    // (mirrored by the CHECK in migration 0036).
    if item_type == MaterialItemType::Uniform && size.is_none() {
        return Err(ApiError::validation("size is required for the uniform."));
    }
    if item_type != MaterialItemType::Uniform && size.is_some() {
        return Err(ApiError::validation("size only applies to the uniform."));
    }
    let note = match note.map(str::trim) {
        None | Some("") => None,
        Some(value) if value.chars().count() <= MAX_MATERIAL_NOTE_CHARS => Some(value.to_string()),
        Some(_) => return Err(ApiError::validation("note must be at most 500 characters.")),
    };
    Ok(ValidatedMaterial {
        item_type,
        size,
        note,
    })
}

fn has_digest_role(roles: &[String], allowed: &[&str]) -> bool {
    roles.iter().any(|role| allowed.contains(&role.as_str()))
}

/// Whether the caller works digests/materials for the whole center
/// instead of the parent child scope.
fn digest_whole_center(roles: &[String]) -> bool {
    has_digest_role(roles, &DIGEST_COORDINATOR_ROLES)
}

/// Percentage rounded to one decimal; `None` when there is nothing
/// to divide by, so an empty period never reports a fake 0%.
fn percent(part: i64, whole: i64) -> Option<f64> {
    if whole <= 0 {
        return None;
    }
    let part = f64::from(u32::try_from(part).unwrap_or(u32::MAX));
    let whole = f64::from(u32::try_from(whole).unwrap_or(u32::MAX));
    let value = part * 100.0 / whole;
    Some((value * 10.0).round() / 10.0)
}

/// One built-in digest template with prefilled Vietnamese text the
/// coordinator edits before publishing.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DigestTemplate {
    /// `lesson_summary`, `praise`, `homework_reminder` or `custom`.
    pub kind: String,
    pub title: String,
    pub lesson_summary: String,
    pub praise_note: Option<String>,
    pub homework_reminder: Option<String>,
}

/// The built-in template catalog; static content, no stored state.
fn digest_templates() -> Vec<DigestTemplate> {
    vec![
        DigestTemplate {
            kind: DigestTemplateKind::LessonSummary.as_str().to_string(),
            title: "Tóm tắt buổi học".to_string(),
            lesson_summary:
                "Buổi học hôm nay các con đã học: …\nNội dung chính: …\nKỹ năng luyện tập: …"
                    .to_string(),
            praise_note: None,
            homework_reminder: None,
        },
        DigestTemplate {
            kind: DigestTemplateKind::Praise.as_str().to_string(),
            title: "Tuyên dương học viên".to_string(),
            lesson_summary: "Buổi học hôm nay các con đã học: …".to_string(),
            praise_note: Some(
                "Trung tâm tuyên dương các con có thành tích nổi bật trong buổi học: …".to_string(),
            ),
            homework_reminder: None,
        },
        DigestTemplate {
            kind: DigestTemplateKind::HomeworkReminder.as_str().to_string(),
            title: "Nhắc bài tập về nhà".to_string(),
            lesson_summary: "Buổi học hôm nay các con đã học: …".to_string(),
            praise_note: None,
            homework_reminder: Some(
                "Phụ huynh nhắc con hoàn thành bài tập về nhà trước buổi học tiếp theo: …"
                    .to_string(),
            ),
        },
        DigestTemplate {
            kind: DigestTemplateKind::Custom.as_str().to_string(),
            title: String::new(),
            lesson_summary: String::new(),
            praise_note: None,
            homework_reminder: None,
        },
    ]
}

/// Create-digest request body; the session comes from the path.
/// Without `studentId` the digest addresses the whole class, with
/// it only that student's linked parents.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateDigestRequest {
    /// `lesson_summary` (default), `praise`, `homework_reminder`
    /// or `custom`.
    pub template_kind: Option<String>,
    /// 1-160 characters after trimming.
    pub title: String,
    /// 1-2000 characters after trimming.
    pub lesson_summary: String,
    /// At most 1000 characters.
    pub praise_note: Option<String>,
    /// At most 1000 characters.
    pub homework_reminder: Option<String>,
    /// Optional target student actively enrolled in the class.
    pub student_id: Option<String>,
}

/// Update-digest request body (drafts only, full replacement).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDigestRequest {
    pub template_kind: Option<String>,
    pub title: String,
    pub lesson_summary: String,
    pub praise_note: Option<String>,
    pub homework_reminder: Option<String>,
    pub student_id: Option<String>,
}

/// One session digest with its session/class resolved for display
/// and, once published, the in-app recipient/read counts.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionDigest {
    pub id: String,
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub session_starts_at: String,
    pub session_topic: Option<String>,
    /// Target student; null addresses the whole class.
    pub student_id: Option<String>,
    pub student_name: Option<String>,
    /// `lesson_summary`, `praise`, `homework_reminder` or `custom`.
    pub template_kind: String,
    pub title: String,
    pub lesson_summary: String,
    pub praise_note: Option<String>,
    pub homework_reminder: Option<String>,
    /// `draft` or `published`.
    pub status: String,
    pub published_at: Option<String>,
    pub published_by_name: Option<String>,
    /// Parents snapshotted at publish; 0 while drafting.
    pub recipient_count: i64,
    pub read_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// One published digest in the calling parent's inbox, for one
/// linked child.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct InboxDigest {
    pub id: String,
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub session_starts_at: String,
    pub student_id: String,
    pub student_name: String,
    pub template_kind: String,
    pub title: String,
    pub lesson_summary: String,
    pub praise_note: Option<String>,
    pub homework_reminder: Option<String>,
    pub published_at: Option<String>,
    /// Null until the parent marks this digest read.
    pub read_at: Option<String>,
}

/// Read receipt of one inbox digest.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DigestReadReceipt {
    pub id: String,
    pub read_at: String,
}

/// Attendance part of the periodic progress report, computed on
/// read from marked rows of non-cancelled sessions.
#[derive(Serialize, ToSchema, Clone, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AttendanceProgress {
    pub marked_sessions: i64,
    pub present: i64,
    pub late: i64,
    pub made_up: i64,
    pub absent: i64,
    pub excused: i64,
    /// (`present` + `late` + `made_up`) / marked, one decimal; null
    /// when nothing was marked in the window.
    pub attendance_percent: Option<f64>,
}

/// Homework part of the periodic progress report, computed on
/// read from published assignments and their submissions. Only
/// published grades count towards the average, so an unpublished
/// score never reaches a parent through this report.
#[derive(Serialize, ToSchema, Clone, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AssignmentProgress {
    pub total_assignments: i64,
    pub submitted: i64,
    /// Past-due published assignments without a submission.
    pub missing: i64,
    pub graded_published: i64,
    /// Mean of score/maxScore over published grades, one decimal;
    /// null when no grade is published yet.
    pub average_percent: Option<f64>,
}

/// Periodic student progress report (FR-COORD-DIGEST-02),
/// computed on read from real attendance/assignment data. Quiz
/// averages and the tuition reminder stay explicitly unavailable
/// until the quiz and tuition modules exist; no figure is
/// invented for them.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct StudentProgressReport {
    pub student_id: String,
    pub student_name: String,
    /// Window bounds as requested (ISO-8601 with offset); null
    /// means unbounded on that side.
    pub from: Option<String>,
    pub to: Option<String>,
    pub attendance: AttendanceProgress,
    pub assignments: AssignmentProgress,
    /// False until a quiz module exists.
    pub quiz_available: bool,
    pub quiz_average_percent: Option<f64>,
    /// False until a tuition module exists (no `VietQR` reminder).
    pub tuition_reminder_available: bool,
    /// Vietnamese notes explaining the unavailable parts.
    pub notes: Vec<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct DigestPageQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional `draft` / `published` filter.
    pub status: Option<String>,
    /// Optional session filter.
    pub session_id: Option<String>,
    /// Optional class filter.
    pub class_id: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct DigestInboxQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Keep only unread digests when true.
    pub unread_only: Option<bool>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ProgressReportQuery {
    /// Optional window lower bound, ISO-8601 with offset.
    pub from: Option<String>,
    /// Optional window upper bound, ISO-8601 with offset.
    pub to: Option<String>,
}

fn digest_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "DIGEST_NOT_FOUND",
        "Session digest not found.",
    )
}

fn material_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "MATERIAL_NOT_FOUND",
        "Material issuance not found.",
    )
}

/// Requires the given digest/materials permission, a center scope
/// and one of the allowed matrix roles; returns the caller, their
/// center id and their role codes.
async fn require_digest(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<(Authorized, String, Vec<String>), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_digest_role(&roles, allowed_roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id, roles))
}

const DIGEST_SELECT: &str = "SELECT d.id::text AS id, d.session_id::text AS session_id, \
     d.class_id::text AS class_id, c.code AS class_code, \
     c.name AS class_name, s.starts_at::text AS session_starts_at, \
     s.topic AS session_topic, d.student_id::text AS student_id, \
     stu.full_name AS student_name, d.template_kind, d.title, \
     d.lesson_summary, d.praise_note, d.homework_reminder, d.status, \
     d.published_at::text AS published_at, \
     pub.full_name AS published_by_name, \
     d.created_at::text AS created_at, d.updated_at::text AS updated_at, \
     counts.recipient_count, counts.read_count \
 FROM session_digests d \
 JOIN classes c ON c.id = d.class_id \
 JOIN class_sessions s ON s.id = d.session_id \
 LEFT JOIN users stu ON stu.id = d.student_id \
 LEFT JOIN users pub ON pub.id = d.published_by \
 LEFT JOIN LATERAL ( \
     SELECT count(*) AS recipient_count, \
         count(*) FILTER (WHERE r.read_at IS NOT NULL) AS read_count \
     FROM digest_recipients r \
     WHERE r.digest_id = d.id AND r.deleted_at IS NULL \
 ) counts ON true";

fn digest_from_row(row: &sqlx::postgres::PgRow) -> Result<SessionDigest, ApiError> {
    Ok(SessionDigest {
        id: row.try_get("id")?,
        session_id: row.try_get("session_id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        session_starts_at: row.try_get("session_starts_at")?,
        session_topic: row.try_get("session_topic")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        template_kind: row.try_get("template_kind")?,
        title: row.try_get("title")?,
        lesson_summary: row.try_get("lesson_summary")?,
        praise_note: row.try_get("praise_note")?,
        homework_reminder: row.try_get("homework_reminder")?,
        status: row.try_get("status")?,
        published_at: row.try_get("published_at")?,
        published_by_name: row.try_get("published_by_name")?,
        recipient_count: row.try_get("recipient_count")?,
        read_count: row.try_get("read_count")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_digest(
    pool: &sqlx::PgPool,
    center_id: &str,
    digest_id: &str,
) -> Result<Option<SessionDigest>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{DIGEST_SELECT} WHERE d.id = $1::uuid \
           AND d.center_id = $2::uuid AND d.deleted_at IS NULL"
    )))
    .bind(digest_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(digest_from_row).transpose()
}

/// Checks the optional target student is actively enrolled in the
/// class; anything else answers `STUDENT_NOT_FOUND` so probing other
/// centers reveals nothing.
async fn require_enrolled_student(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    class_id: &str,
    student_id: &str,
) -> Result<(), ApiError> {
    let enrolled: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM enrollments e \
         JOIN users u ON u.id = e.student_id \
         WHERE e.class_id = $1::uuid AND e.center_id = $2::uuid \
           AND e.student_id = $3::uuid AND e.status = 'active' \
           AND e.deleted_at IS NULL \
           AND u.center_id = $2::uuid AND u.status = 'active')",
    )
    .bind(class_id)
    .bind(center_id)
    .bind(student_id)
    .fetch_one(&mut **tx)
    .await?;
    if enrolled {
        Ok(())
    } else {
        Err(student_not_found())
    }
}

/// `GET /api/v1/coordinator/digest-templates` — the built-in
/// session digest templates (lesson summary, praise, homework
/// reminder, custom) with prefilled text to edit.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/digest-templates",
    tag = "coordinator",
    description = "Built-in session digest templates (FR-COORD-DIGEST-01): lesson_summary, praise, homework_reminder and custom, each with prefilled Vietnamese title/summary/note text the coordinator edits before drafting. Static catalog, no stored state. Requires permission coordinator:digest-write (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Digest template catalog", body = Envelope<Vec<DigestTemplate>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_digest_templates(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<Vec<DigestTemplate>>>, ApiError> {
    let (_caller, _center_id, _roles) = require_digest(
        &state,
        &headers,
        "coordinator:digest-write",
        &DIGEST_COORDINATOR_ROLES,
    )
    .await?;
    Ok(Envelope::ok(digest_templates()))
}

/// `POST /api/v1/coordinator/sessions/{id}/digest` — draft one
/// session digest from a template, for the whole class or one
/// target student. Drafts reach nobody until published.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/sessions/{id}/digest",
    tag = "coordinator",
    description = "Draft a session digest for parents (FR-COORD-DIGEST-01): templateKind lesson_summary/praise/homework_reminder/custom (default lesson_summary), title 1-160, lessonSummary 1-2000, praiseNote/homeworkReminder at most 1000 characters after trimming. Without studentId the digest addresses the whole class; with studentId only that actively enrolled student's linked parents (otherwise STUDENT_NOT_FOUND). The draft reaches nobody until POST /api/v1/coordinator/digests/{id}/publish. A session of another center answers SESSION_NOT_FOUND, a cancelled session SESSION_CANCELLED. Requires permission coordinator:digest-write (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(("id" = String, Path, description = "Class session id")),
    request_body = CreateDigestRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Drafted session digest", body = Envelope<SessionDigest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_session_digest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(body): Json<CreateDigestRequest>,
) -> Result<Json<Envelope<SessionDigest>>, ApiError> {
    let (caller, center_id, _roles) = require_digest(
        &state,
        &headers,
        "coordinator:digest-write",
        &DIGEST_COORDINATOR_ROLES,
    )
    .await?;
    let validated = validate_digest(
        body.template_kind.as_deref(),
        &body.title,
        &body.lesson_summary,
        body.praise_note.as_deref(),
        body.homework_reminder.as_deref(),
        body.student_id.as_deref(),
    )?;
    if uuid::Uuid::parse_str(session_id.trim()).is_err() {
        return Err(session_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let session = sqlx::query(
        "SELECT s.class_id::text AS class_id, s.status \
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
    if let Some(student_id) = &validated.student_id {
        require_enrolled_student(&mut tx, &center_id, &class_id, student_id).await?;
    }
    let digest_id: String = sqlx::query_scalar(
        "INSERT INTO session_digests \
             (center_id, session_id, class_id, student_id, \
              template_kind, title, lesson_summary, praise_note, \
              homework_reminder, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, \
                 $7, $8, $9, $10::uuid, $10::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(session_id.trim())
    .bind(&class_id)
    .bind(validated.student_id.as_deref())
    .bind(validated.template_kind.as_str())
    .bind(&validated.title)
    .bind(&validated.lesson_summary)
    .bind(validated.praise_note.as_deref())
    .bind(validated.homework_reminder.as_deref())
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "coordinator.digest_created",
        "session_digest",
        &digest_id,
    )
    .await?;
    tx.commit().await?;
    let digest = load_digest(&state.pool, &center_id, &digest_id)
        .await?
        .ok_or_else(digest_not_found)?;
    Ok(Envelope::ok(digest))
}

/// `GET /api/v1/coordinator/digests` — coordinator digest list
/// (drafts and published), newest first, paginated 20 by default.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/digests",
    tag = "coordinator",
    description = "Session digest list for coordinators (FR-COORD-DIGEST-01), newest first, with recipient/read counts once published; optional status draft/published, sessionId and classId filters; paginated page/perPage (default 20, max 100). Parents use GET /api/v1/coordinator/digests/inbox instead. Requires permission coordinator:digest-read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(DigestPageQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Session digest page", body = Envelope<Vec<SessionDigest>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_session_digests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<DigestPageQuery>,
) -> Result<Json<Envelope<Vec<SessionDigest>>>, ApiError> {
    let (_caller, center_id, _roles) = require_digest(
        &state,
        &headers,
        "coordinator:digest-read",
        &DIGEST_COORDINATOR_ROLES,
    )
    .await?;
    let status = match query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        None => None,
        Some(value @ ("draft" | "published")) => Some(value.to_string()),
        Some(_) => return Err(ApiError::validation("status must be draft or published.")),
    };
    let uuid_filter = |raw: Option<&str>| -> Option<String> {
        raw.map(str::trim)
            .filter(|value| uuid::Uuid::parse_str(value).is_ok())
            .map(str::to_string)
    };
    let session_filter = uuid_filter(query.session_id.as_deref());
    let class_filter = uuid_filter(query.class_id.as_deref());
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM session_digests d \
         WHERE d.center_id = $1::uuid AND d.deleted_at IS NULL \
           AND ($2::text IS NULL OR d.status = $2) \
           AND ($3::uuid IS NULL OR d.session_id = $3::uuid) \
           AND ($4::uuid IS NULL OR d.class_id = $4::uuid)",
    )
    .bind(&center_id)
    .bind(status.as_deref())
    .bind(session_filter.as_deref())
    .bind(class_filter.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{DIGEST_SELECT} WHERE d.center_id = $1::uuid \
           AND d.deleted_at IS NULL \
           AND ($2::text IS NULL OR d.status = $2) \
           AND ($3::uuid IS NULL OR d.session_id = $3::uuid) \
           AND ($4::uuid IS NULL OR d.class_id = $4::uuid) \
         ORDER BY d.created_at DESC, d.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(status.as_deref())
    .bind(session_filter.as_deref())
    .bind(class_filter.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(digest_from_row(row)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `PUT /api/v1/coordinator/digests/{id}` — edit one draft digest;
/// published digests are immutable so parents never see text change
/// under a read receipt.
#[utoipa::path(
    put,
    path = "/api/v1/coordinator/digests/{id}",
    tag = "coordinator",
    description = "Edit a draft session digest (full replacement, same validation as create). A published digest answers INVALID_STATE_TRANSITION; a digest of another center DIGEST_NOT_FOUND. Requires permission coordinator:digest-write (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(("id" = String, Path, description = "Session digest id")),
    request_body = UpdateDigestRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated draft digest", body = Envelope<SessionDigest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_session_digest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(digest_id): Path<String>,
    Json(body): Json<UpdateDigestRequest>,
) -> Result<Json<Envelope<SessionDigest>>, ApiError> {
    let (caller, center_id, _roles) = require_digest(
        &state,
        &headers,
        "coordinator:digest-write",
        &DIGEST_COORDINATOR_ROLES,
    )
    .await?;
    let validated = validate_digest(
        body.template_kind.as_deref(),
        &body.title,
        &body.lesson_summary,
        body.praise_note.as_deref(),
        body.homework_reminder.as_deref(),
        body.student_id.as_deref(),
    )?;
    if uuid::Uuid::parse_str(digest_id.trim()).is_err() {
        return Err(digest_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let existing = sqlx::query(
        "SELECT class_id::text AS class_id, status \
         FROM session_digests \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(digest_id.trim())
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(existing) = existing else {
        return Err(digest_not_found());
    };
    if existing.try_get::<String, _>("status")? != "draft" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Only a draft digest can be edited.",
        ));
    }
    let class_id: String = existing.try_get("class_id")?;
    if let Some(student_id) = &validated.student_id {
        require_enrolled_student(&mut tx, &center_id, &class_id, student_id).await?;
    }
    sqlx::query(
        "UPDATE session_digests \
         SET template_kind = $3, title = $4, lesson_summary = $5, \
             praise_note = $6, homework_reminder = $7, \
             student_id = $8::uuid, updated_at = now(), \
             updated_by = $9::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL AND status = 'draft'",
    )
    .bind(digest_id.trim())
    .bind(&center_id)
    .bind(validated.template_kind.as_str())
    .bind(&validated.title)
    .bind(&validated.lesson_summary)
    .bind(validated.praise_note.as_deref())
    .bind(validated.homework_reminder.as_deref())
    .bind(validated.student_id.as_deref())
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "coordinator.digest_updated",
        "session_digest",
        digest_id.trim(),
    )
    .await?;
    tx.commit().await?;
    let digest = load_digest(&state.pool, &center_id, digest_id.trim())
        .await?
        .ok_or_else(digest_not_found)?;
    Ok(Envelope::ok(digest))
}

/// `POST /api/v1/coordinator/digests/{id}/publish` — publish one
/// draft to the in-app inbox of the linked parents. Delivery is
/// in-app only in this slice; no Zalo/email/SMS message is sent.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/digests/{id}/publish",
    tag = "coordinator",
    description = "Publish a draft session digest (FR-COORD-DIGEST-01): recipients are snapshotted at publish time as the actively linked parents (active accounts, same center) of the actively enrolled students of the class, or of the target student when set. Delivery is the in-app parent inbox only in this slice; no Zalo ZNS/email/SMS message is sent or claimed until the phase-9 notification channel exists. Publishing with no linked parent answers DIGEST_NO_RECIPIENTS, publishing twice INVALID_STATE_TRANSITION, another center's digest DIGEST_NOT_FOUND. Requires permission coordinator:digest-write (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(("id" = String, Path, description = "Session digest id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Published digest with recipient count", body = Envelope<SessionDigest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn publish_session_digest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(digest_id): Path<String>,
) -> Result<Json<Envelope<SessionDigest>>, ApiError> {
    let (caller, center_id, _roles) = require_digest(
        &state,
        &headers,
        "coordinator:digest-write",
        &DIGEST_COORDINATOR_ROLES,
    )
    .await?;
    if uuid::Uuid::parse_str(digest_id.trim()).is_err() {
        return Err(digest_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let existing = sqlx::query(
        "SELECT class_id::text AS class_id, \
             student_id::text AS student_id, status \
         FROM session_digests \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(digest_id.trim())
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(existing) = existing else {
        return Err(digest_not_found());
    };
    if existing.try_get::<String, _>("status")? != "draft" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Only a draft digest can be published.",
        ));
    }
    let class_id: String = existing.try_get("class_id")?;
    let target_student: Option<String> = existing.try_get("student_id")?;
    // Recipient snapshot: actively linked parents of actively
    // enrolled students (narrowed to the target student when set).
    let recipient_rows = sqlx::query(
        "SELECT l.parent_user_id::text AS parent_user_id, \
             l.student_user_id::text AS student_id \
         FROM parent_student_links l \
         JOIN enrollments e ON e.student_id = l.student_user_id \
           AND e.class_id = $1::uuid AND e.center_id = $2::uuid \
           AND e.status = 'active' AND e.deleted_at IS NULL \
         JOIN users u ON u.id = l.parent_user_id \
         WHERE l.center_id = $2::uuid AND l.deleted_at IS NULL \
           AND u.center_id = $2::uuid AND u.status = 'active' \
           AND ($3::uuid IS NULL OR l.student_user_id = $3::uuid)",
    )
    .bind(&class_id)
    .bind(&center_id)
    .bind(target_student.as_deref())
    .fetch_all(&mut *tx)
    .await?;
    if recipient_rows.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "DIGEST_NO_RECIPIENTS",
            "No linked parent would receive this digest.",
        ));
    }
    for row in &recipient_rows {
        let parent_user_id: String = row.try_get("parent_user_id")?;
        let student_id: String = row.try_get("student_id")?;
        sqlx::query(
            "INSERT INTO digest_recipients \
                 (center_id, digest_id, parent_user_id, student_id, \
                  created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, \
                     $5::uuid, $5::uuid)",
        )
        .bind(&center_id)
        .bind(digest_id.trim())
        .bind(&parent_user_id)
        .bind(&student_id)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE session_digests \
         SET status = 'published', published_at = now(), \
             published_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL AND status = 'draft'",
    )
    .bind(digest_id.trim())
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "coordinator.digest_published",
        "session_digest",
        digest_id.trim(),
    )
    .await?;
    tx.commit().await?;
    let digest = load_digest(&state.pool, &center_id, digest_id.trim())
        .await?
        .ok_or_else(digest_not_found)?;
    Ok(Envelope::ok(digest))
}

/// `GET /api/v1/coordinator/digests/inbox` — the calling parent's
/// digest inbox, only for children still actively linked.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/digests/inbox",
    tag = "coordinator",
    description = "The calling parent's session digest inbox (FR-COORD-DIGEST-01): only digests snapshotted to the caller for a child whose parent link is still active, newest first; optional unreadOnly=true keeps unread ones; paginated page/perPage (default 20, max 100). Accounts without the PARENT role receive an empty page. Requires permission coordinator:digest-read.",
    params(DigestInboxQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Digest inbox page", body = Envelope<Vec<InboxDigest>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_digest_inbox(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<DigestInboxQuery>,
) -> Result<Json<Envelope<Vec<InboxDigest>>>, ApiError> {
    let (caller, center_id, roles) = require_digest(
        &state,
        &headers,
        "coordinator:digest-read",
        &DIGEST_READ_ROLES,
    )
    .await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    if !roles.iter().any(|role| role == "PARENT") {
        return Ok(Envelope::paged(Vec::new(), page_meta(page, per_page, 0)));
    }
    let unread_only = query.unread_only.unwrap_or(false);
    // The still-active link check is the authorization record:
    // unlinking a child hides their older digests too.
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM digest_recipients r \
         JOIN session_digests d ON d.id = r.digest_id \
             AND d.deleted_at IS NULL AND d.status = 'published' \
         JOIN parent_student_links l \
           ON l.parent_user_id = r.parent_user_id \
           AND l.student_user_id = r.student_id \
           AND l.center_id = $2::uuid AND l.deleted_at IS NULL \
         WHERE r.parent_user_id = $1::uuid \
           AND r.center_id = $2::uuid AND r.deleted_at IS NULL \
           AND (NOT $3 OR r.read_at IS NULL)",
    )
    .bind(caller.user_id())
    .bind(&center_id)
    .bind(unread_only)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(
        "SELECT d.id::text AS id, d.session_id::text AS session_id, \
             d.class_id::text AS class_id, c.code AS class_code, \
             c.name AS class_name, s.starts_at::text AS session_starts_at, \
             r.student_id::text AS student_id, \
             stu.full_name AS student_name, d.template_kind, d.title, \
             d.lesson_summary, d.praise_note, d.homework_reminder, \
             d.published_at::text AS published_at, \
             r.read_at::text AS read_at \
         FROM digest_recipients r \
         JOIN session_digests d ON d.id = r.digest_id \
             AND d.deleted_at IS NULL AND d.status = 'published' \
         JOIN classes c ON c.id = d.class_id \
         JOIN class_sessions s ON s.id = d.session_id \
         JOIN users stu ON stu.id = r.student_id \
         JOIN parent_student_links l \
           ON l.parent_user_id = r.parent_user_id \
           AND l.student_user_id = r.student_id \
           AND l.center_id = $2::uuid AND l.deleted_at IS NULL \
         WHERE r.parent_user_id = $1::uuid \
           AND r.center_id = $2::uuid AND r.deleted_at IS NULL \
           AND (NOT $3 OR r.read_at IS NULL) \
         ORDER BY d.published_at DESC, d.id DESC \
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
        items.push(InboxDigest {
            id: row.try_get("id")?,
            session_id: row.try_get("session_id")?,
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            session_starts_at: row.try_get("session_starts_at")?,
            student_id: row.try_get("student_id")?,
            student_name: row.try_get("student_name")?,
            template_kind: row.try_get("template_kind")?,
            title: row.try_get("title")?,
            lesson_summary: row.try_get("lesson_summary")?,
            praise_note: row.try_get("praise_note")?,
            homework_reminder: row.try_get("homework_reminder")?,
            published_at: row.try_get("published_at")?,
            read_at: row.try_get("read_at")?,
        });
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `PUT /api/v1/coordinator/digests/{id}/read` — mark one inbox
/// digest read; idempotent, the first read time wins.
#[utoipa::path(
    put,
    path = "/api/v1/coordinator/digests/{id}/read",
    tag = "coordinator",
    description = "Mark one digest in the calling parent's inbox as read; idempotent (the first read time is kept). A digest not snapshotted to the caller, or for a child no longer linked, answers DIGEST_NOT_FOUND. Requires permission coordinator:digest-read (PARENT).",
    params(("id" = String, Path, description = "Session digest id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Read receipt", body = Envelope<DigestReadReceipt>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn mark_digest_read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(digest_id): Path<String>,
) -> Result<Json<Envelope<DigestReadReceipt>>, ApiError> {
    let (caller, center_id, roles) = require_digest(
        &state,
        &headers,
        "coordinator:digest-read",
        &DIGEST_READ_ROLES,
    )
    .await?;
    if !roles.iter().any(|role| role == "PARENT")
        || uuid::Uuid::parse_str(digest_id.trim()).is_err()
    {
        return Err(digest_not_found());
    }
    let read_at: Option<String> = sqlx::query_scalar(
        "UPDATE digest_recipients r \
         SET read_at = COALESCE(r.read_at, now()), \
             updated_at = now(), updated_by = $1::uuid \
         FROM session_digests d \
         WHERE d.id = r.digest_id AND d.deleted_at IS NULL \
           AND d.status = 'published' \
           AND r.digest_id = $2::uuid \
           AND r.parent_user_id = $1::uuid \
           AND r.center_id = $3::uuid AND r.deleted_at IS NULL \
           AND EXISTS (SELECT 1 FROM parent_student_links l \
               WHERE l.parent_user_id = r.parent_user_id \
                 AND l.student_user_id = r.student_id \
                 AND l.center_id = $3::uuid \
                 AND l.deleted_at IS NULL) \
         RETURNING r.read_at::text",
    )
    .bind(caller.user_id())
    .bind(digest_id.trim())
    .bind(&center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(read_at) = read_at else {
        return Err(digest_not_found());
    };
    Ok(Envelope::ok(DigestReadReceipt {
        id: digest_id.trim().to_string(),
        read_at,
    }))
}

/// `GET /api/v1/coordinator/students/{id}/progress-report` — the
/// periodic progress report computed on read from attendance and
/// published homework grades; quiz/tuition parts stay explicitly
/// unavailable until those modules exist.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/students/{id}/progress-report",
    tag = "coordinator",
    description = "Periodic student progress report (FR-COORD-DIGEST-02), computed on read over the optional from/to window (ISO-8601 with offset): attendance counts and percent (present + late + made_up over marked rows of non-cancelled sessions), published-assignment totals, submitted/missing counts and the average percent of published grades only. Quiz average and the tuition/VietQR reminder are explicitly unavailable (quizAvailable/tuitionReminderAvailable false with explanatory notes) until the quiz and tuition modules exist; no figure is invented. Coordinators read any student of the center; a PARENT only a still-linked child, otherwise STUDENT_NOT_FOUND. Requires permission coordinator:digest-read.",
    params(("id" = String, Path, description = "Student user id"), ProgressReportQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Student progress report", body = Envelope<StudentProgressReport>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn student_progress_report(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(student_id): Path<String>,
    Query(query): Query<ProgressReportQuery>,
) -> Result<Json<Envelope<StudentProgressReport>>, ApiError> {
    let (caller, center_id, roles) = require_digest(
        &state,
        &headers,
        "coordinator:digest-read",
        &DIGEST_READ_ROLES,
    )
    .await?;
    let (from, to) = validate_incident_window(query.from.as_deref(), query.to.as_deref())?;
    if uuid::Uuid::parse_str(student_id.trim()).is_err() {
        return Err(student_not_found());
    }
    // Coordinators read the whole center; a parent only a child
    // with a still-active link (CHILD scope).
    let student_name: Option<String> = sqlx::query_scalar(
        "SELECT u.full_name FROM users u \
         WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
           AND ($3 OR EXISTS (SELECT 1 FROM parent_student_links l \
               WHERE l.parent_user_id = $4::uuid \
                 AND l.student_user_id = u.id \
                 AND l.center_id = $2::uuid \
                 AND l.deleted_at IS NULL))",
    )
    .bind(student_id.trim())
    .bind(&center_id)
    .bind(digest_whole_center(&roles))
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    let Some(student_name) = student_name else {
        return Err(student_not_found());
    };
    let attendance_row = sqlx::query(
        "SELECT count(*) AS marked, \
             count(*) FILTER (WHERE a.status = 'present') AS present, \
             count(*) FILTER (WHERE a.status = 'late') AS late, \
             count(*) FILTER (WHERE a.status = 'made_up') AS made_up, \
             count(*) FILTER (WHERE a.status = 'absent') AS absent, \
             count(*) FILTER (WHERE a.status = 'excused') AS excused \
         FROM student_attendance a \
         JOIN class_sessions s ON s.id = a.session_id \
             AND s.status <> 'cancelled' AND s.deleted_at IS NULL \
         WHERE a.student_id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL \
           AND ($3::timestamptz IS NULL OR s.starts_at >= $3::timestamptz) \
           AND ($4::timestamptz IS NULL OR s.starts_at <= $4::timestamptz)",
    )
    .bind(student_id.trim())
    .bind(&center_id)
    .bind(from.as_deref())
    .bind(to.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let marked: i64 = attendance_row.try_get("marked")?;
    let present: i64 = attendance_row.try_get("present")?;
    let late: i64 = attendance_row.try_get("late")?;
    let made_up: i64 = attendance_row.try_get("made_up")?;
    let attendance = AttendanceProgress {
        marked_sessions: marked,
        present,
        late,
        made_up,
        absent: attendance_row.try_get("absent")?,
        excused: attendance_row.try_get("excused")?,
        attendance_percent: percent(present + late + made_up, marked),
    };
    let assignment_row = sqlx::query(
        "SELECT count(*) AS total, \
             count(sub.id) AS submitted, \
             count(*) FILTER (WHERE sub.id IS NULL \
                 AND a.due_at IS NOT NULL AND a.due_at < now()) AS missing, \
             count(*) FILTER (WHERE a.grades_published \
                 AND sub.score IS NOT NULL) AS graded_published, \
             (avg(sub.score / a.max_score * 100) FILTER \
                 (WHERE a.grades_published \
                     AND sub.score IS NOT NULL))::float8 AS average_percent \
         FROM assignments a \
         JOIN enrollments e ON e.class_id = a.class_id \
           AND e.center_id = $2::uuid AND e.student_id = $1::uuid \
           AND e.status IN ('active', 'completed') \
           AND e.deleted_at IS NULL \
         LEFT JOIN assignment_submissions sub \
           ON sub.assignment_id = a.id \
           AND sub.student_id = $1::uuid AND sub.deleted_at IS NULL \
         WHERE a.center_id = $2::uuid AND a.deleted_at IS NULL \
           AND a.status = 'published' \
           AND ($3::timestamptz IS NULL \
               OR COALESCE(a.due_at, a.created_at) >= $3::timestamptz) \
           AND ($4::timestamptz IS NULL \
               OR COALESCE(a.due_at, a.created_at) <= $4::timestamptz)",
    )
    .bind(student_id.trim())
    .bind(&center_id)
    .bind(from.as_deref())
    .bind(to.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let average_percent: Option<f64> = assignment_row.try_get("average_percent")?;
    let assignments = AssignmentProgress {
        total_assignments: assignment_row.try_get("total")?,
        submitted: assignment_row.try_get("submitted")?,
        missing: assignment_row.try_get("missing")?,
        graded_published: assignment_row.try_get("graded_published")?,
        average_percent: average_percent.map(|value| (value * 10.0).round() / 10.0),
    };
    Ok(Envelope::ok(StudentProgressReport {
        student_id: student_id.trim().to_string(),
        student_name,
        from,
        to,
        attendance,
        assignments,
        quiz_available: false,
        quiz_average_percent: None,
        tuition_reminder_available: false,
        notes: vec![
            "Chưa có phân hệ thi trắc nghiệm (quiz) nên chưa tính điểm quiz trung bình."
                .to_string(),
            "Chưa có phân hệ học phí nên chưa gửi nhắc học phí kèm mã VietQR.".to_string(),
            "Báo cáo chỉ công bố trong ứng dụng; chưa gửi qua Zalo/email.".to_string(),
        ],
    }))
}

/// Create-material request body: prepare one welcome-kit item for
/// one actively enrolled student (status `pending` until the
/// deliver confirmation).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateMaterialRequest {
    pub class_id: String,
    pub student_id: String,
    /// `uniform`, `notebook`, `backpack` or `textbook_kit`.
    pub item_type: String,
    /// `S`, `M`, `L` or `XL`; required for the uniform only.
    pub size: Option<String>,
    /// At most 500 characters.
    pub note: Option<String>,
}

/// One material issuance row with class/student resolved.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MaterialIssuance {
    pub id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub student_id: String,
    pub student_name: String,
    /// `uniform`, `notebook`, `backpack` or `textbook_kit`.
    pub item_type: String,
    /// Uniform size; null for other items.
    pub size: Option<String>,
    /// `pending`, `issued` or `returned`.
    pub status: String,
    pub note: Option<String>,
    pub issued_at: Option<String>,
    pub issued_by_name: Option<String>,
    pub returned_at: Option<String>,
    pub returned_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One welcome-kit item state of one student in the class roster.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct StudentMaterialItem {
    pub item_type: String,
    /// `not_received`, `pending`, `issued` or `returned` (the
    /// latest row when the item was taken back).
    pub status: String,
    pub size: Option<String>,
    pub issuance_id: Option<String>,
    pub issued_at: Option<String>,
    pub returned_at: Option<String>,
}

/// One actively enrolled student with every welcome-kit item state.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ClassMaterialStudent {
    pub student_id: String,
    pub student_name: String,
    pub student_email: String,
    pub items: Vec<StudentMaterialItem>,
}

/// Per-item counts over the whole class roster.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MaterialItemSummary {
    pub item_type: String,
    pub issued: i64,
    pub pending: i64,
    /// No live pending/issued row (never prepared or returned).
    pub not_received: i64,
}

/// Class materials roster page payload: per-item summary over the
/// whole roster plus one page of students (meta carries paging).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ClassMaterials {
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub summary: Vec<MaterialItemSummary>,
    pub students: Vec<ClassMaterialStudent>,
}

/// One student still missing one welcome-kit item.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct NotReceivedMaterial {
    pub student_id: String,
    pub student_name: String,
    pub student_email: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub item_type: String,
    /// `not_received` (nothing prepared) or `pending` (prepared,
    /// not handed over yet).
    pub status: String,
    pub size: Option<String>,
    pub issuance_id: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct MaterialPageQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct NotReceivedQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional class filter.
    pub class_id: Option<String>,
    /// Optional item filter.
    pub item_type: Option<String>,
}

const MATERIAL_SELECT: &str = "SELECT m.id::text AS id, \
     m.class_id::text AS class_id, c.code AS class_code, \
     c.name AS class_name, m.student_id::text AS student_id, \
     stu.full_name AS student_name, m.item_type, m.size, m.status, \
     m.note, m.issued_at::text AS issued_at, \
     iss.full_name AS issued_by_name, \
     m.returned_at::text AS returned_at, \
     ret.full_name AS returned_by_name, \
     m.created_at::text AS created_at, \
     m.updated_at::text AS updated_at \
 FROM material_issuances m \
 JOIN classes c ON c.id = m.class_id \
 JOIN users stu ON stu.id = m.student_id \
 LEFT JOIN users iss ON iss.id = m.issued_by \
 LEFT JOIN users ret ON ret.id = m.returned_by";

fn material_from_row(row: &sqlx::postgres::PgRow) -> Result<MaterialIssuance, ApiError> {
    Ok(MaterialIssuance {
        id: row.try_get("id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        item_type: row.try_get("item_type")?,
        size: row.try_get("size")?,
        status: row.try_get("status")?,
        note: row.try_get("note")?,
        issued_at: row.try_get("issued_at")?,
        issued_by_name: row.try_get("issued_by_name")?,
        returned_at: row.try_get("returned_at")?,
        returned_by_name: row.try_get("returned_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_material(
    pool: &sqlx::PgPool,
    center_id: &str,
    material_id: &str,
) -> Result<Option<MaterialIssuance>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{MATERIAL_SELECT} WHERE m.id = $1::uuid \
           AND m.center_id = $2::uuid AND m.deleted_at IS NULL"
    )))
    .bind(material_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(material_from_row).transpose()
}

/// Roster x item catalog minus issued rows; the latest live row
/// tells pending apart from never-prepared/returned. Shared by the
/// count and page queries of the not-received list (binds: center,
/// class filter, item filter).
const NOT_RECEIVED_FROM: &str = "FROM enrollments e \
         JOIN classes c ON c.id = e.class_id AND c.deleted_at IS NULL \
         JOIN users u ON u.id = e.student_id \
         CROSS JOIN (VALUES ('uniform'), ('notebook'), \
             ('backpack'), ('textbook_kit')) AS items(item_type) \
         LEFT JOIN LATERAL ( \
             SELECT m.id, m.status, m.size FROM material_issuances m \
             WHERE m.center_id = $1::uuid AND m.deleted_at IS NULL \
               AND m.student_id = e.student_id \
               AND m.item_type = items.item_type \
             ORDER BY m.created_at DESC, m.id DESC LIMIT 1 \
         ) latest ON true \
         WHERE e.center_id = $1::uuid AND e.status = 'active' \
           AND e.deleted_at IS NULL \
           AND u.center_id = $1::uuid AND u.status = 'active' \
           AND ($2::uuid IS NULL OR e.class_id = $2::uuid) \
           AND ($3::text IS NULL OR items.item_type = $3) \
           AND (latest.status IS NULL OR latest.status <> 'issued')";

fn material_already_issued() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "MATERIAL_ALREADY_ISSUED",
        "Student already has this material prepared or issued.",
    )
}

/// `POST /api/v1/coordinator/materials` — prepare one welcome-kit
/// item for one student (pending until handed over).
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/materials",
    tag = "coordinator",
    description = "Prepare one student material (FR-COORD-MAT-01): itemType uniform/notebook/backpack/textbook_kit, size S/M/L/XL required for the uniform and rejected for other items, note at most 500 characters. The student must be actively enrolled in the class (otherwise STUDENT_NOT_FOUND; unknown class CLASS_NOT_FOUND). One live pending/issued row per student and item: preparing a duplicate answers MATERIAL_ALREADY_ISSUED. The row starts pending; PUT /api/v1/coordinator/materials/{id}/deliver confirms the hand-over. Requires permission coordinator:materials-write (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    request_body = CreateMaterialRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Prepared material issuance", body = Envelope<MaterialIssuance>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_material_issuance(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateMaterialRequest>,
) -> Result<Json<Envelope<MaterialIssuance>>, ApiError> {
    let (caller, center_id, _roles) = require_digest(
        &state,
        &headers,
        "coordinator:materials-write",
        &DIGEST_COORDINATOR_ROLES,
    )
    .await?;
    let validated = validate_material(&body.item_type, body.size.as_deref(), body.note.as_deref())?;
    if uuid::Uuid::parse_str(body.class_id.trim()).is_err() {
        return Err(class_not_found());
    }
    if uuid::Uuid::parse_str(body.student_id.trim()).is_err() {
        return Err(student_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let class_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM classes \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL)",
    )
    .bind(body.class_id.trim())
    .bind(&center_id)
    .fetch_one(&mut *tx)
    .await?;
    if !class_exists {
        return Err(class_not_found());
    }
    require_enrolled_student(
        &mut tx,
        &center_id,
        body.class_id.trim(),
        body.student_id.trim(),
    )
    .await?;
    let duplicate: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM material_issuances \
         WHERE center_id = $1::uuid AND student_id = $2::uuid \
           AND item_type = $3 AND deleted_at IS NULL \
           AND status IN ('pending', 'issued'))",
    )
    .bind(&center_id)
    .bind(body.student_id.trim())
    .bind(validated.item_type.as_str())
    .fetch_one(&mut *tx)
    .await?;
    if duplicate {
        return Err(material_already_issued());
    }
    let inserted = sqlx::query_scalar::<_, String>(
        "INSERT INTO material_issuances \
             (center_id, class_id, student_id, item_type, size, \
              note, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(body.class_id.trim())
    .bind(body.student_id.trim())
    .bind(validated.item_type.as_str())
    .bind(validated.size.as_deref())
    .bind(validated.note.as_deref())
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await;
    let material_id = match inserted {
        Ok(id) => id,
        // A concurrent preparation won the partial unique index.
        Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
            return Err(material_already_issued());
        }
        Err(error) => return Err(error.into()),
    };
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "coordinator.material_prepared",
        "material_issuance",
        &material_id,
    )
    .await?;
    tx.commit().await?;
    let material = load_material(&state.pool, &center_id, &material_id)
        .await?
        .ok_or_else(material_not_found)?;
    Ok(Envelope::ok(material))
}

/// Shared pending -> issued / issued -> returned transition with
/// the audit entry in the same transaction.
async fn transition_material(
    state: &AppState,
    headers: &HeaderMap,
    material_id: &str,
    from_status: &str,
    to_status: &str,
    audit_action: &str,
) -> Result<MaterialIssuance, ApiError> {
    let (caller, center_id, _roles) = require_digest(
        state,
        headers,
        "coordinator:materials-write",
        &DIGEST_COORDINATOR_ROLES,
    )
    .await?;
    if uuid::Uuid::parse_str(material_id.trim()).is_err() {
        return Err(material_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT status FROM material_issuances \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(material_id.trim())
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(status) = existing else {
        return Err(material_not_found());
    };
    if status != from_status {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Material issuance is not in the expected state.",
        ));
    }
    // issued stamps issued_at/by, returned stamps returned_at/by;
    // the CHECK in migration 0036 keeps the pairing true.
    let stamp = if to_status == "issued" {
        "issued_at = now(), issued_by = $4::uuid"
    } else {
        "returned_at = now(), returned_by = $4::uuid"
    };
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE material_issuances \
         SET status = $3, {stamp}, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL"
    )))
    .bind(material_id.trim())
    .bind(&center_id)
    .bind(to_status)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        audit_action,
        "material_issuance",
        material_id.trim(),
    )
    .await?;
    tx.commit().await?;
    load_material(&state.pool, &center_id, material_id.trim())
        .await?
        .ok_or_else(material_not_found)
}

/// `PUT /api/v1/coordinator/materials/{id}/deliver` — confirm the
/// hand-over of one prepared item.
#[utoipa::path(
    put,
    path = "/api/v1/coordinator/materials/{id}/deliver",
    tag = "coordinator",
    description = "Confirm handing over one prepared material (FR-COORD-MAT-01): pending -> issued, stamping issuedAt/issuedBy. Any other state answers INVALID_STATE_TRANSITION, another center's row MATERIAL_NOT_FOUND. Requires permission coordinator:materials-write (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(("id" = String, Path, description = "Material issuance id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Delivered material issuance", body = Envelope<MaterialIssuance>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn deliver_material(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(material_id): Path<String>,
) -> Result<Json<Envelope<MaterialIssuance>>, ApiError> {
    let material = transition_material(
        &state,
        &headers,
        &material_id,
        "pending",
        "issued",
        "coordinator.material_delivered",
    )
    .await?;
    Ok(Envelope::ok(material))
}

/// `PUT /api/v1/coordinator/materials/{id}/return` — take back one
/// issued item; it can be prepared again afterwards.
#[utoipa::path(
    put,
    path = "/api/v1/coordinator/materials/{id}/return",
    tag = "coordinator",
    description = "Take back one issued material (FR-COORD-MAT-01): issued -> returned, stamping returnedAt/returnedBy; the item can be prepared again as a new row afterwards. Any other state answers INVALID_STATE_TRANSITION, another center's row MATERIAL_NOT_FOUND. Requires permission coordinator:materials-write (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(("id" = String, Path, description = "Material issuance id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Returned material issuance", body = Envelope<MaterialIssuance>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn return_material(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(material_id): Path<String>,
) -> Result<Json<Envelope<MaterialIssuance>>, ApiError> {
    let material = transition_material(
        &state,
        &headers,
        &material_id,
        "issued",
        "returned",
        "coordinator.material_returned",
    )
    .await?;
    Ok(Envelope::ok(material))
}

/// `GET /api/v1/coordinator/classes/{id}/materials` — the class
/// roster with every welcome-kit item state per student, plus
/// per-item counts over the whole roster.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/classes/{id}/materials",
    tag = "coordinator",
    description = "Class materials roster (FR-COORD-MAT-01): actively enrolled students (paginated page/perPage, default 20, max 100) each with the state of uniform/notebook/backpack/textbook_kit (not_received, pending, issued or returned from the latest row), plus per-item issued/pending/not-received counts over the whole roster. A class of another center answers CLASS_NOT_FOUND. Requires permission coordinator:materials-read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(("id" = String, Path, description = "Class id"), MaterialPageQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Class materials roster page", body = Envelope<ClassMaterials>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_class_materials(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Query(query): Query<MaterialPageQuery>,
) -> Result<Json<Envelope<ClassMaterials>>, ApiError> {
    let (_caller, center_id, _roles) = require_digest(
        &state,
        &headers,
        "coordinator:materials-read",
        &DIGEST_COORDINATOR_ROLES,
    )
    .await?;
    if uuid::Uuid::parse_str(class_id.trim()).is_err() {
        return Err(class_not_found());
    }
    let class = sqlx::query(
        "SELECT code, name FROM classes \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(class_id.trim())
    .bind(&center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(class) = class else {
        return Err(class_not_found());
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM enrollments e \
         JOIN users u ON u.id = e.student_id \
         WHERE e.class_id = $1::uuid AND e.center_id = $2::uuid \
           AND e.status = 'active' AND e.deleted_at IS NULL \
           AND u.center_id = $2::uuid AND u.status = 'active'",
    )
    .bind(class_id.trim())
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    // Per-item summary over the whole roster: latest live row per
    // student/item decides issued/pending, the rest not received.
    let summary_rows = sqlx::query(
        "WITH roster AS ( \
             SELECT e.student_id FROM enrollments e \
             JOIN users u ON u.id = e.student_id \
             WHERE e.class_id = $1::uuid AND e.center_id = $2::uuid \
               AND e.status = 'active' AND e.deleted_at IS NULL \
               AND u.center_id = $2::uuid AND u.status = 'active' \
         ), latest AS ( \
             SELECT DISTINCT ON (m.student_id, m.item_type) \
                 m.student_id, m.item_type, m.status \
             FROM material_issuances m \
             JOIN roster r ON r.student_id = m.student_id \
             WHERE m.center_id = $2::uuid AND m.deleted_at IS NULL \
             ORDER BY m.student_id, m.item_type, m.created_at DESC, \
                 m.id DESC \
         ) \
         SELECT item_type, \
             count(*) FILTER (WHERE status = 'issued') AS issued, \
             count(*) FILTER (WHERE status = 'pending') AS pending \
         FROM latest GROUP BY item_type",
    )
    .bind(class_id.trim())
    .bind(&center_id)
    .fetch_all(&state.pool)
    .await?;
    let mut summary: Vec<MaterialItemSummary> = MaterialItemType::ALL
        .iter()
        .map(|item| MaterialItemSummary {
            item_type: item.as_str().to_string(),
            issued: 0,
            pending: 0,
            not_received: total,
        })
        .collect();
    for row in &summary_rows {
        let item_type: String = row.try_get("item_type")?;
        if let Some(slot) = summary.iter_mut().find(|slot| slot.item_type == item_type) {
            slot.issued = row.try_get("issued")?;
            slot.pending = row.try_get("pending")?;
            slot.not_received = total - slot.issued - slot.pending;
        }
    }
    let student_rows = sqlx::query(
        "SELECT e.student_id::text AS student_id, \
             u.full_name AS student_name, u.email AS student_email \
         FROM enrollments e \
         JOIN users u ON u.id = e.student_id \
         WHERE e.class_id = $1::uuid AND e.center_id = $2::uuid \
           AND e.status = 'active' AND e.deleted_at IS NULL \
           AND u.center_id = $2::uuid AND u.status = 'active' \
         ORDER BY u.full_name, e.student_id \
         LIMIT $3 OFFSET $4",
    )
    .bind(class_id.trim())
    .bind(&center_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let student_ids: Vec<String> = student_rows
        .iter()
        .map(|row| row.try_get::<String, _>("student_id"))
        .collect::<Result<_, _>>()?;
    // Latest issuance row per (student, item) for this page.
    let item_rows = if student_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query(
            "SELECT DISTINCT ON (m.student_id, m.item_type) \
                 m.student_id::text AS student_id, m.item_type, \
                 m.status, m.size, m.id::text AS issuance_id, \
                 m.issued_at::text AS issued_at, \
                 m.returned_at::text AS returned_at \
             FROM material_issuances m \
             WHERE m.center_id = $1::uuid AND m.deleted_at IS NULL \
               AND m.student_id = ANY($2::uuid[]) \
             ORDER BY m.student_id, m.item_type, m.created_at DESC, \
                 m.id DESC",
        )
        .bind(&center_id)
        .bind(&student_ids)
        .fetch_all(&state.pool)
        .await?
    };
    let mut students = Vec::with_capacity(student_rows.len());
    for row in &student_rows {
        let student_id: String = row.try_get("student_id")?;
        let mut items = Vec::with_capacity(MaterialItemType::ALL.len());
        for item_type in MaterialItemType::ALL {
            let found = item_rows.iter().find(|item_row| {
                item_row.try_get::<String, _>("student_id").ok().as_deref()
                    == Some(student_id.as_str())
                    && item_row.try_get::<String, _>("item_type").ok().as_deref()
                        == Some(item_type.as_str())
            });
            items.push(match found {
                Some(item_row) => StudentMaterialItem {
                    item_type: item_type.as_str().to_string(),
                    status: item_row.try_get("status")?,
                    size: item_row.try_get("size")?,
                    issuance_id: item_row.try_get("issuance_id")?,
                    issued_at: item_row.try_get("issued_at")?,
                    returned_at: item_row.try_get("returned_at")?,
                },
                None => StudentMaterialItem {
                    item_type: item_type.as_str().to_string(),
                    status: "not_received".to_string(),
                    size: None,
                    issuance_id: None,
                    issued_at: None,
                    returned_at: None,
                },
            });
        }
        students.push(ClassMaterialStudent {
            student_id,
            student_name: row.try_get("student_name")?,
            student_email: row.try_get("student_email")?,
            items,
        });
    }
    Ok(Envelope::paged(
        ClassMaterials {
            class_id: class_id.trim().to_string(),
            class_code: class.try_get("code")?,
            class_name: class.try_get("name")?,
            summary,
            students,
        },
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/coordinator/materials/not-received` — students
/// still missing a welcome-kit item, so nobody is skipped in the
/// first week.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/materials/not-received",
    tag = "coordinator",
    description = "Students still missing a welcome-kit item (FR-COORD-MAT-01): one row per actively enrolled student and item without an issued row, status not_received (nothing prepared, or taken back) or pending (prepared, not handed over yet); optional classId and itemType filters; paginated page/perPage (default 20, max 100). Requires permission coordinator:materials-read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center).",
    params(NotReceivedQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Not-received materials page", body = Envelope<Vec<NotReceivedMaterial>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_materials_not_received(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<NotReceivedQuery>,
) -> Result<Json<Envelope<Vec<NotReceivedMaterial>>>, ApiError> {
    let (_caller, center_id, _roles) = require_digest(
        &state,
        &headers,
        "coordinator:materials-read",
        &DIGEST_COORDINATOR_ROLES,
    )
    .await?;
    let class_filter = query
        .class_id
        .as_deref()
        .map(str::trim)
        .filter(|value| uuid::Uuid::parse_str(value).is_ok())
        .map(str::to_string);
    let item_filter = match query
        .item_type
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None => None,
        Some(value) => Some(MaterialItemType::parse(value)?.as_str().to_string()),
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) {NOT_RECEIVED_FROM}"
    )))
    .bind(&center_id)
    .bind(class_filter.as_deref())
    .bind(item_filter.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT e.student_id::text AS student_id, \
             u.full_name AS student_name, u.email AS student_email, \
             e.class_id::text AS class_id, c.code AS class_code, \
             c.name AS class_name, items.item_type, \
             CASE WHEN latest.status = 'pending' THEN 'pending' \
                  ELSE 'not_received' END AS status, \
             latest.size, latest.id::text AS issuance_id \
         {NOT_RECEIVED_FROM} \
         ORDER BY c.code, u.full_name, items.item_type \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(class_filter.as_deref())
    .bind(item_filter.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(NotReceivedMaterial {
            student_id: row.try_get("student_id")?,
            student_name: row.try_get("student_name")?,
            student_email: row.try_get("student_email")?,
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            item_type: row.try_get("item_type")?,
            status: row.try_get("status")?,
            size: row.try_get("size")?,
            issuance_id: row.try_get("issuance_id")?,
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

    #[test]
    fn transfer_request_shape_is_validated_per_kind() {
        let target = Some("22222222-2222-4222-8222-222222222222");
        // A transfer names a target class and no deferral window.
        let ok = validate_transfer_request("transfer", "  Đổi ca tối  ", target, None, None)
            .expect("transfer shape");
        assert_eq!(ok.kind, TransferRequestKind::Transfer);
        assert_eq!(ok.reason, "Đổi ca tối");
        assert!(validate_transfer_request("transfer", "reason", None, None, None).is_err());
        assert!(validate_transfer_request(
            "transfer",
            "reason",
            target,
            Some("2027-01-01"),
            Some("2027-03-01")
        )
        .is_err());
        // A deferral names a window and no target class.
        let ok = validate_transfer_request(
            "deferral",
            "Nghỉ sinh",
            None,
            Some("2027-01-15"),
            Some("2027-07-15"),
        )
        .expect("exactly six months");
        assert_eq!(ok.kind, TransferRequestKind::Deferral);
        assert!(validate_transfer_request(
            "deferral",
            "reason",
            target,
            Some("2027-01-15"),
            Some("2027-03-15")
        )
        .is_err());
        assert!(validate_transfer_request("deferral", "reason", None, None, None).is_err());
        // Unknown kind and empty/overlong reasons never validate.
        assert!(validate_transfer_request("pause", "reason", target, None, None).is_err());
        assert!(validate_transfer_request("transfer", "   ", target, None, None).is_err());
        let long_reason = "x".repeat(MAX_TRANSFER_REASON_CHARS + 1);
        assert!(validate_transfer_request("transfer", &long_reason, target, None, None).is_err());
    }

    #[test]
    fn deferral_window_is_capped_at_six_calendar_months() {
        let within = |start: &str, end: &str| {
            deferral_within_limit(
                parse_iso_date(start).expect("start date"),
                parse_iso_date(end).expect("end date"),
            )
        };
        assert!(within("2027-01-15", "2027-01-15"), "same day");
        assert!(within("2027-01-15", "2027-07-15"), "exactly six months");
        assert!(!within("2027-01-15", "2027-07-16"), "one day past");
        assert!(!within("2027-03-01", "2027-02-01"), "end before start");
        // Month-end clamping matches PostgreSQL interval arithmetic:
        // 31 Aug + 6 months lands on 28 Feb (29 in a leap year).
        assert!(within("2026-08-31", "2027-02-28"));
        assert!(!within("2026-08-31", "2027-03-01"));
        assert!(within("2027-08-31", "2028-02-29"));
        // Malformed and impossible dates never parse.
        assert!(parse_iso_date("2027-02-30").is_none());
        assert!(parse_iso_date("15/01/2027").is_none());
        assert!(validate_transfer_request(
            "deferral",
            "reason",
            None,
            Some("2027-01-15"),
            Some("2027-07-16")
        )
        .is_err());
    }

    #[test]
    fn reserved_credit_prorates_integer_vnd_without_inventing_amounts() {
        // 12,000,000 VND over 24 sessions, 6 attended: 18 remain.
        assert_eq!(reserved_credit_vnd(12_000_000, 24, 6), Some(9_000_000));
        // Nothing attended keeps the whole reference tuition.
        assert_eq!(reserved_credit_vnd(12_000_000, 24, 0), Some(12_000_000));
        // Fully attended (or past the total) leaves zero, never negative.
        assert_eq!(reserved_credit_vnd(12_000_000, 24, 24), Some(0));
        assert_eq!(reserved_credit_vnd(12_000_000, 24, 30), Some(0));
        // Integer VND, floored: 10,000,000 * 2 / 3.
        assert_eq!(reserved_credit_vnd(10_000_000, 3, 1), Some(6_666_666));
        // No reference tuition or no session total: no invented amount.
        assert_eq!(reserved_credit_vnd(0, 24, 6), None);
        assert_eq!(reserved_credit_vnd(12_000_000, 0, 0), None);
    }

    #[test]
    fn transfer_review_needs_an_approver_other_than_the_proposer() {
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        let proposer = "33333333-3333-4333-8333-333333333333";
        let reviewer = "44444444-4444-4444-8444-444444444444";
        // Second level: academic manager / super admin, not the proposer.
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER"] {
            assert!(
                can_review_transfer(&roles(&[role]), reviewer, Some(proposer)),
                "{role} reviews another person's request"
            );
            assert!(
                !can_review_transfer(&roles(&[role]), proposer, Some(proposer)),
                "{role} never approves their own request"
            );
        }
        // The coordinator proposes but never reviews, even someone
        // else's request; other roles never review either.
        for role in [
            "CLASS_COORDINATOR",
            "TEACHER",
            "TA",
            "EXAMINER",
            "STUDENT",
            "PARENT",
            "PLATFORM_ADMIN",
        ] {
            assert!(
                !can_review_transfer(&roles(&[role]), reviewer, Some(proposer)),
                "{role} cannot review"
            );
        }
        assert!(!can_review_transfer(&roles(&[]), reviewer, Some(proposer)));
        // Propose/read roles are the three coordinator roles.
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"] {
            assert!(
                can_work_transfers(&roles(&[role])),
                "{role} works transfers"
            );
        }
        assert!(!can_work_transfers(&roles(&["TEACHER"])));
        // Decision parsing is closed.
        assert_eq!(
            TransferDecision::parse("approve").expect("approve"),
            TransferDecision::Approve
        );
        assert_eq!(
            TransferDecision::parse(" Reject ").expect("reject"),
            TransferDecision::Reject
        );
        assert!(TransferDecision::parse("approved").is_err());
        assert_eq!(TransferDecision::Approve.resulting_status(), "approved");
        assert_eq!(TransferDecision::Reject.resulting_status(), "rejected");
    }

    #[test]
    fn transfer_list_filters_are_closed_sets() {
        assert_eq!(
            validate_transfer_filters(None, None).expect("no filters"),
            (None, None)
        );
        assert_eq!(
            validate_transfer_filters(Some("pending"), Some("deferral")).expect("filters"),
            (Some("pending".to_string()), Some("deferral".to_string()))
        );
        assert!(validate_transfer_filters(Some("waiting"), None).is_err());
        assert!(validate_transfer_filters(None, Some("pause")).is_err());
    }
    #[test]
    fn makeup_shape_validation_is_closed_per_type() {
        let target = Some("55555555-5555-4555-8555-555555555555");
        let instructor = Some("66666666-6666-4666-8666-666666666666");
        // Parallel class names only the target session.
        let parallel = validate_makeup_request(
            "parallel_class",
            target,
            None,
            None,
            None,
            None,
            None,
            Some("  Ghép lớp tối  "),
        )
        .expect("parallel shape");
        assert_eq!(parallel.kind, MakeupKind::ParallelClass);
        assert_eq!(parallel.coordinator_notes.as_deref(), Some("Ghép lớp tối"));
        assert!(validate_makeup_request(
            "parallel_class",
            None,
            None,
            None,
            None,
            None,
            None,
            None
        )
        .is_err());
        assert!(validate_makeup_request(
            "parallel_class",
            target,
            instructor,
            None,
            None,
            None,
            None,
            None
        )
        .is_err());
        assert!(validate_makeup_request(
            "parallel_class",
            target,
            None,
            Some("2027-01-15T19:00:00+07:00"),
            Some("2027-01-15T20:30:00+07:00"),
            None,
            None,
            None
        )
        .is_err());
        // One-on-one names instructor, window and room and/or meet.
        let tutor = validate_makeup_request(
            "tutor_1on1",
            None,
            instructor,
            Some("2027-01-15T19:00:00+07:00"),
            Some("2027-01-15T20:30:00+07:00"),
            None,
            Some("https://meet.example.com/abc"),
            None,
        )
        .expect("tutor shape");
        assert_eq!(tutor.kind, MakeupKind::TutorOneOnOne);
        assert!(validate_makeup_request(
            "tutor_1on1",
            target,
            instructor,
            Some("2027-01-15T19:00:00+07:00"),
            Some("2027-01-15T20:30:00+07:00"),
            None,
            Some("https://meet.example.com/abc"),
            None
        )
        .is_err());
        // No room and no meet URL, bad URL, unknown type.
        assert!(validate_makeup_request(
            "tutor_1on1",
            None,
            instructor,
            Some("2027-01-15T19:00:00+07:00"),
            Some("2027-01-15T20:30:00+07:00"),
            None,
            None,
            None
        )
        .is_err());
        assert!(validate_makeup_request(
            "tutor_1on1",
            None,
            instructor,
            Some("2027-01-15T19:00:00+07:00"),
            Some("2027-01-15T20:30:00+07:00"),
            None,
            Some("meet.example.com/abc"),
            None
        )
        .is_err());
        assert!(MakeupKind::parse("group").is_err());
        // Window bounds: 15 minutes to 12 hours, end after start.
        for (starts, ends) in [
            ("2027-01-15T19:00:00+07:00", "2027-01-15T19:10:00+07:00"),
            ("2027-01-15T19:00:00+07:00", "2027-01-16T08:00:00+07:00"),
            ("2027-01-15T20:30:00+07:00", "2027-01-15T19:00:00+07:00"),
            ("2027-01-15 19:00", "2027-01-15T20:30:00+07:00"),
        ] {
            assert!(
                validate_makeup_request(
                    "tutor_1on1",
                    None,
                    instructor,
                    Some(starts),
                    Some(ends),
                    None,
                    Some("https://meet.example.com/abc"),
                    None
                )
                .is_err(),
                "{starts}..{ends} rejected"
            );
        }
        // Note cap mirrors the migration CHECK.
        let long_note = "x".repeat(1001);
        assert!(validate_makeup_request(
            "parallel_class",
            target,
            None,
            None,
            None,
            None,
            None,
            Some(&long_note)
        )
        .is_err());
    }

    #[test]
    fn iso_timestamp_epoch_parsing_handles_offsets() {
        // 2027-01-15T19:00:00+07:00 is 12:00 UTC the same day.
        assert_eq!(
            parse_iso_timestamp_epoch("2027-01-15T19:00:00+07:00"),
            parse_iso_timestamp_epoch("2027-01-15T12:00:00Z")
        );
        assert_eq!(parse_iso_timestamp_epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_iso_timestamp_epoch("1970-01-01T07:00:00+07:00"),
            Some(0)
        );
        // Fractional seconds and omitted seconds parse.
        assert!(parse_iso_timestamp_epoch("2027-01-15T19:00:00.500Z").is_some());
        assert!(parse_iso_timestamp_epoch("2027-01-15T19:00Z").is_some());
        // Malformed or impossible values never parse.
        for raw in [
            "2027-02-30T19:00:00Z",
            "2027-01-15T25:00:00Z",
            "2027-01-15T19:00:00",
            "15/01/2027",
            "2027-01-15T19:00:00+25:00",
        ] {
            assert!(parse_iso_timestamp_epoch(raw).is_none(), "{raw}");
        }
    }

    #[test]
    fn makeup_roles_and_filters_follow_the_matrix() {
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        // Schedule/cancel/needs: the three coordinator roles.
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"] {
            assert!(has_makeup_role(&roles(&[role]), &MAKEUP_COORDINATOR_ROLES));
            assert!(makeup_whole_center(&roles(&[role])));
        }
        for role in [
            "TEACHER",
            "TA",
            "STUDENT",
            "PARENT",
            "EXAMINER",
            "PLATFORM_ADMIN",
        ] {
            assert!(
                !has_makeup_role(&roles(&[role]), &MAKEUP_COORDINATOR_ROLES),
                "{role} does not schedule makeups"
            );
            assert!(!makeup_whole_center(&roles(&[role])));
        }
        // Read adds TEACHER/TA/STUDENT/PARENT (scoped in handler),
        // attend adds TEACHER/TA; EXAMINER/PLATFORM_ADMIN neither.
        for role in ["TEACHER", "TA", "STUDENT", "PARENT"] {
            assert!(has_makeup_role(&roles(&[role]), &MAKEUP_READ_ROLES));
        }
        for role in ["TEACHER", "TA"] {
            assert!(has_makeup_role(&roles(&[role]), &MAKEUP_ATTEND_ROLES));
        }
        for role in ["STUDENT", "PARENT", "EXAMINER", "PLATFORM_ADMIN"] {
            assert!(!has_makeup_role(&roles(&[role]), &MAKEUP_ATTEND_ROLES));
        }
        assert!(!has_makeup_role(&roles(&["EXAMINER"]), &MAKEUP_READ_ROLES));
        // Outcome defaults to attended; filters are closed sets.
        assert_eq!(
            MakeupOutcome::parse(None).expect("default outcome"),
            MakeupOutcome::Attended
        );
        assert_eq!(
            MakeupOutcome::parse(Some(" Absent ")).expect("no-show"),
            MakeupOutcome::Absent
        );
        assert!(MakeupOutcome::parse(Some("cancelled")).is_err());
        assert_eq!(
            validate_makeup_filters(Some("scheduled"), Some("tutor_1on1")).expect("filters"),
            (
                Some("scheduled".to_string()),
                Some("tutor_1on1".to_string())
            )
        );
        assert!(validate_makeup_filters(Some("pending"), None).is_err());
        assert!(validate_makeup_filters(None, Some("group")).is_err());
    }
    #[test]
    fn incident_enums_parse_known_values_only() {
        assert_eq!(
            IncidentCategory::parse(" Power_Outage ").unwrap(),
            IncidentCategory::PowerOutage
        );
        assert_eq!(
            IncidentCategory::parse("teacher_unavailable").unwrap(),
            IncidentCategory::TeacherUnavailable
        );
        assert!(IncidentCategory::parse("fire").is_err());
        assert_eq!(
            IncidentSeverity::parse("CRITICAL").unwrap(),
            IncidentSeverity::Critical
        );
        assert!(IncidentSeverity::parse("urgent").is_err());
        assert_eq!(
            IncidentStatus::parse("in_progress").unwrap(),
            IncidentStatus::InProgress
        );
        assert!(IncidentStatus::parse("pending").is_err());
    }

    #[test]
    fn incident_validation_defaults_severity_and_caps_text() {
        let validated = validate_incident(
            "network_outage",
            None,
            "  LAN drop in lab 2  ",
            Some(" switched to the online link "),
            Some("2026-12-17T09:00:00+07:00"),
        )
        .unwrap();
        assert_eq!(validated.severity, IncidentSeverity::Medium);
        assert_eq!(validated.description, "LAN drop in lab 2");
        assert_eq!(
            validated.immediate_action.as_deref(),
            Some("switched to the online link")
        );
        assert!(validate_incident("other", None, "   ", None, None).is_err());
        assert!(validate_incident("other", Some("high"), "x", None, Some("17/12")).is_err());
        let long = "x".repeat(MAX_INCIDENT_ACTION_CHARS + 1);
        assert!(validate_incident("other", None, "x", Some(&long), None).is_err());
        let update = validate_incident_update("resolved", Some(" fixed "), Some("low")).unwrap();
        assert_eq!(update.status, IncidentStatus::Resolved);
        assert_eq!(update.resolution_note.as_deref(), Some("fixed"));
        assert_eq!(update.severity, Some(IncidentSeverity::Low));
        assert!(validate_incident_update("done", None, None).is_err());
    }

    #[test]
    fn incident_lifecycle_moves_forward_and_closed_is_terminal() {
        use IncidentStatus::{Closed, InProgress, Open, Resolved};
        for (from, to) in [
            (Open, InProgress),
            (Open, Resolved),
            (InProgress, Resolved),
            (Resolved, InProgress),
            (Resolved, Closed),
            (Open, Open),
            (Closed, Closed),
        ] {
            assert!(incident_transition_allowed(from, to), "{from:?} -> {to:?}");
        }
        for (from, to) in [
            (Open, Closed),
            (InProgress, Open),
            (InProgress, Closed),
            (Resolved, Open),
            (Closed, Open),
            (Closed, InProgress),
            (Closed, Resolved),
        ] {
            assert!(!incident_transition_allowed(from, to), "{from:?} -> {to:?}");
        }
    }

    #[test]
    fn incident_summary_counts_every_key_and_unresolved_critical() {
        let rows = vec![
            (
                "power_outage".to_string(),
                "critical".to_string(),
                "open".to_string(),
                2,
            ),
            (
                "power_outage".to_string(),
                "high".to_string(),
                "resolved".to_string(),
                1,
            ),
            (
                "teacher_unavailable".to_string(),
                "critical".to_string(),
                "in_progress".to_string(),
                1,
            ),
            (
                "other".to_string(),
                "low".to_string(),
                "closed".to_string(),
                3,
            ),
        ];
        let summary = summarize_incidents(&rows);
        assert_eq!(summary.total, 7);
        assert_eq!(summary.unresolved, 3);
        assert_eq!(summary.critical_unresolved, 3);
        assert_eq!(summary.by_category.len(), 7);
        assert_eq!(summary.by_severity.len(), 4);
        assert_eq!(summary.by_status.len(), 4);
        let count = |slots: &[IncidentCount], key: &str| {
            slots.iter().find(|slot| slot.key == key).unwrap().count
        };
        assert_eq!(count(&summary.by_category, "power_outage"), 3);
        assert_eq!(count(&summary.by_category, "network_outage"), 0);
        assert_eq!(count(&summary.by_severity, "critical"), 3);
        assert_eq!(count(&summary.by_status, "closed"), 3);
        let empty = summarize_incidents(&[]);
        assert_eq!(empty.total, 0);
        assert!(empty.by_status.iter().all(|slot| slot.count == 0));
    }

    #[test]
    fn incident_roles_and_filters_follow_the_matrix() {
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"] {
            assert!(has_incident_role(&roles(&[role]), &INCIDENT_READ_ROLES));
            assert!(has_incident_role(
                &roles(&[role]),
                &INCIDENT_COORDINATOR_ROLES
            ));
            assert!(incident_whole_center(&roles(&[role])));
        }
        for role in ["TEACHER", "TA"] {
            assert!(has_incident_role(&roles(&[role]), &INCIDENT_READ_ROLES));
            assert!(!has_incident_role(
                &roles(&[role]),
                &INCIDENT_COORDINATOR_ROLES
            ));
            assert!(!incident_whole_center(&roles(&[role])));
        }
        for role in ["STUDENT", "PARENT", "EXAMINER", "PLATFORM_ADMIN"] {
            assert!(!has_incident_role(&roles(&[role]), &INCIDENT_READ_ROLES));
        }
        assert_eq!(
            validate_incident_filters(Some("open"), Some("high"), Some("other")).unwrap(),
            (
                Some("open".to_string()),
                Some("high".to_string()),
                Some("other".to_string())
            )
        );
        assert!(validate_incident_filters(Some("pending"), None, None).is_err());
        assert!(validate_incident_filters(None, Some("urgent"), None).is_err());
        assert!(validate_incident_window(Some("2026-12-01T00:00:00+07:00"), None).is_ok());
        assert!(validate_incident_window(None, Some("tomorrow")).is_err());
    }

    #[test]
    fn digest_validation_trims_and_checks_template_and_caps() {
        let ok = validate_digest(
            Some("praise"),
            "  Tuyên dương  ",
            "  Đã học vòng lặp  ",
            Some("  Xuất sắc  "),
            Some("   "),
            None,
        )
        .unwrap();
        assert_eq!(ok.template_kind, DigestTemplateKind::Praise);
        assert_eq!(ok.title, "Tuyên dương");
        assert_eq!(ok.lesson_summary, "Đã học vòng lặp");
        assert_eq!(ok.praise_note.as_deref(), Some("Xuất sắc"));
        assert_eq!(ok.homework_reminder, None);
        // Default template kind and a valid target student.
        let defaulted = validate_digest(
            None,
            "Tóm tắt",
            "Nội dung",
            None,
            None,
            Some("11111111-1111-4111-8111-111111111111"),
        )
        .unwrap();
        assert_eq!(defaulted.template_kind, DigestTemplateKind::LessonSummary);
        assert!(defaulted.student_id.is_some());
        assert!(validate_digest(Some("zalo"), "T", "N", None, None, None).is_err());
        assert!(validate_digest(None, "  ", "N", None, None, None).is_err());
        assert!(validate_digest(None, "T", "  ", None, None, None).is_err());
        assert!(validate_digest(
            None,
            &"x".repeat(MAX_DIGEST_TITLE_CHARS + 1),
            "N",
            None,
            None,
            None
        )
        .is_err());
        assert!(validate_digest(
            None,
            "T",
            "N",
            Some(&"x".repeat(MAX_DIGEST_NOTE_CHARS + 1)),
            None,
            None
        )
        .is_err());
        // A malformed target student hides behind STUDENT_NOT_FOUND.
        let err = validate_digest(None, "T", "N", None, None, Some("nope"))
            .err()
            .unwrap();
        assert_eq!(err.code, "STUDENT_NOT_FOUND");
        // Every template kind is in the built-in catalog.
        let templates = digest_templates();
        assert_eq!(templates.len(), 4);
        for kind in [
            DigestTemplateKind::LessonSummary,
            DigestTemplateKind::Praise,
            DigestTemplateKind::HomeworkReminder,
            DigestTemplateKind::Custom,
        ] {
            assert!(templates.iter().any(|t| t.kind == kind.as_str()));
        }
    }

    #[test]
    fn material_validation_requires_uniform_size_only() {
        let uniform = validate_material("uniform", Some("M"), Some("  ghi chú ")).unwrap();
        assert_eq!(uniform.item_type, MaterialItemType::Uniform);
        assert_eq!(uniform.size.as_deref(), Some("M"));
        assert_eq!(uniform.note.as_deref(), Some("ghi chú"));
        for size in ["S", "M", "L", "XL"] {
            assert!(validate_material("uniform", Some(size), None).is_ok());
        }
        assert!(validate_material("uniform", None, None).is_err());
        assert!(validate_material("uniform", Some("XXL"), None).is_err());
        for item in ["notebook", "backpack", "textbook_kit"] {
            assert!(validate_material(item, None, None).is_ok());
            assert!(validate_material(item, Some("M"), None).is_err());
        }
        assert!(validate_material("laptop", None, None).is_err());
        assert!(validate_material(
            "notebook",
            None,
            Some(&"x".repeat(MAX_MATERIAL_NOTE_CHARS + 1))
        )
        .is_err());
    }

    #[test]
    fn digest_roles_and_percent_follow_the_matrix() {
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"] {
            assert!(has_digest_role(&roles(&[role]), &DIGEST_READ_ROLES));
            assert!(has_digest_role(&roles(&[role]), &DIGEST_COORDINATOR_ROLES));
            assert!(digest_whole_center(&roles(&[role])));
        }
        // Parent reads only the child scope, never the whole center.
        assert!(has_digest_role(&roles(&["PARENT"]), &DIGEST_READ_ROLES));
        assert!(!has_digest_role(
            &roles(&["PARENT"]),
            &DIGEST_COORDINATOR_ROLES
        ));
        assert!(!digest_whole_center(&roles(&["PARENT"])));
        for role in ["TEACHER", "TA", "STUDENT", "EXAMINER", "PLATFORM_ADMIN"] {
            assert!(!has_digest_role(&roles(&[role]), &DIGEST_READ_ROLES));
        }
        assert_eq!(percent(3, 4), Some(75.0));
        assert_eq!(percent(1, 3), Some(33.3));
        assert_eq!(percent(0, 5), Some(0.0));
        // Nothing marked yet is unknown, not a fake 0%.
        assert_eq!(percent(0, 0), None);
    }
}
