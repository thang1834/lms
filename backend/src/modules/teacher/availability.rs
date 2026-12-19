//! HTTP handlers for the weekly teacher availability calendar
//! (phase 6, issue #10, FR-SUB-01).
//!
//! A teacher declares recurring weekly slots -- ISO weekday,
//! local start/end time, `available` (free to teach) or
//! `unavailable` (busy, do not schedule) -- so the training
//! office can avoid busy hours when scheduling classes and the
//! substitute marketplace can flag whether an open session
//! falls inside the caller's declared free time
//! (`callerAvailability` on substitute rows, computed from the
//! same table; it only warns, claiming is never blocked by an
//! undeclared or busy declaration, the schedule-conflict guard
//! of FR-SUB-02 stays the only hard stop).
//!
//! Writes replace the teacher's whole week in one transaction
//! (`PUT .../availability/me`), which is idempotent in state:
//! sending the same week twice leaves the same declaration.
//! Overlapping slots of either kind on one weekday are refused
//! (`AVAILABILITY_SLOT_OVERLAP`): the handler validates first
//! for a friendly error and the exclusion constraint of
//! migration 0039 is the database backstop. Managers read every
//! teacher of the center and classify them for one concrete
//! time window (`available` / `busy` / `undeclared`, where a
//! teaching or assisting session overlapping the window also
//! counts as busy), but never edit a declaration on a
//! teacher's behalf.
//!
//! Times are local wall-clock in `Asia/Ho_Chi_Minh`, the fixed
//! timezone the cockpit and coordinator board already resolve
//! in while centers have no timezone column. A window query
//! must stay inside one local day so it maps to exactly one
//! weekday of the recurring pattern.
//!
//! Scope mirrors the substitute slice: the caller's
//! `center_id` scopes every row, platform accounts are
//! refused, and a teacher outside the caller's center answers
//! the same not-found as a missing one. RBAC matrix section
//! 3.3: `availability:read` goes to the three manager roles
//! (whole center) and `TEACHER` (own week only),
//! `availability:write` is `TEACHER` own week only. `TA`
//! receives neither in this slice -- FR-SUB-01 speaks of
//! teachers and the marketplace already excludes TA from
//! claiming -- and `EXAMINER`/`STUDENT`/`PARENT` get nothing.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::teacher::handler::{
    audit_tx, caller_roles, has_role, permission_denied, require_center, MANAGER_ROLES,
};

/// Timezone the weekly wall-clock slots resolve in. Centers
/// have no timezone column yet and the product operates in
/// Vietnam, the same constant as the cockpit.
pub(crate) const AVAILABILITY_TIMEZONE: &str = "Asia/Ho_Chi_Minh";
/// Slot kinds, mirrored by the CHECK constraint in 0039.
const SLOT_KINDS: [&str; 2] = ["available", "unavailable"];
/// Note cap, mirrored by the CHECK constraint in 0039.
const MAX_NOTE_CHARS: usize = 200;
/// One week of declarations; the cap only guards a pathological
/// payload (7 days, several slots a day, stays far below it).
const MAX_SLOTS: usize = 100;
const MINUTES_PER_DAY: i64 = 1440;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One recurring weekly slot. `weekday` is ISO (1 = Monday ..
/// 7 = Sunday); times are local `HH:MM` in `timezone` of the
/// enclosing week, with `24:00` allowed as an end time.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AvailabilitySlot {
    pub id: String,
    pub weekday: i64,
    pub start_time: String,
    pub end_time: String,
    /// `available` (free to teach) or `unavailable` (busy).
    pub kind: String,
    pub note: Option<String>,
}

/// One teacher's declared week, slots in weekday/start order.
/// An empty `slots` list means the teacher has not declared
/// anything yet.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TeacherAvailability {
    pub teacher_id: String,
    pub teacher_name: Option<String>,
    /// Timezone the slot wall-clock times resolve in.
    pub timezone: String,
    pub slots: Vec<AvailabilitySlot>,
}

/// One slot of the replace-whole-week body.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AvailabilitySlotInput {
    /// ISO weekday, 1 = Monday .. 7 = Sunday.
    pub weekday: i64,
    /// Local start time `HH:MM`.
    pub start_time: String,
    /// Local end time `HH:MM`, after the start; `24:00` ends
    /// the day.
    pub end_time: String,
    /// `available` or `unavailable`.
    pub kind: String,
    /// Optional note, at most 200 characters.
    pub note: Option<String>,
}

/// Body of `PUT /api/v1/teacher/availability/me`: the complete
/// new week. An empty list clears the declaration.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReplaceAvailabilityRequest {
    pub slots: Vec<AvailabilitySlotInput>,
}

/// Query of `GET /api/v1/teacher/availability/teachers`: one
/// concrete window inside a single local day, classified
/// against every teacher's weekly declaration.
#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct TeachersAvailabilityQuery {
    /// Window start, RFC 3339 timestamp.
    pub from: Option<String>,
    /// Window end, RFC 3339 timestamp after `from`, same local
    /// day (`Asia/Ho_Chi_Minh`).
    pub to: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// One teacher classified for the queried window, for the
/// manager scheduling view.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TeacherAvailabilitySummary {
    pub teacher_id: String,
    pub teacher_name: String,
    /// `available` (a declared free slot covers the whole
    /// window), `busy` (a declared busy slot overlaps it, or
    /// the teacher already teaches/assists an overlapping
    /// session) or `undeclared` (no declaration covers it).
    pub status: String,
    /// True when an overlapping teaching/assisting session is
    /// (part of) why the teacher is busy.
    pub has_teaching_conflict: bool,
    /// Declared slots in the whole week; 0 means the teacher
    /// has not declared anything yet.
    pub declared_slot_count: i64,
    /// Declared slots overlapping the window, in start order.
    pub window_slots: Vec<AvailabilitySlot>,
}

// ---------------------------------------------------------------------
// Pure validation (unit-tested)
// ---------------------------------------------------------------------

/// One validated slot ready to store, times as minutes after
/// local midnight like the table.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ValidatedSlot {
    weekday: i64,
    start_minute: i64,
    end_minute: i64,
    kind: String,
    note: Option<String>,
}

/// Which end of a slot a time bounds; only an end may be
/// `24:00`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TimeBound {
    Start,
    End,
}

/// Parses `HH:MM` to minutes after midnight. `24:00` is only
/// accepted as an end time.
fn parse_time(raw: &str, bound: TimeBound) -> Result<i64, ApiError> {
    let invalid = || ApiError::validation("startTime and endTime must be HH:MM local times.");
    let raw = raw.trim();
    let mut parts = raw.split(':');
    let (Some(hour), Some(minute), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(invalid());
    };
    if hour.len() != 2 || minute.len() != 2 {
        return Err(invalid());
    }
    let hour: i64 = hour.parse().map_err(|_| invalid())?;
    let minute: i64 = minute.parse().map_err(|_| invalid())?;
    if !(0..=59).contains(&minute) {
        return Err(invalid());
    }
    if hour == 24 && minute == 0 && bound == TimeBound::End {
        return Ok(MINUTES_PER_DAY);
    }
    if !(0..=23).contains(&hour) {
        return Err(invalid());
    }
    Ok(hour * 60 + minute)
}

fn format_time(minute: i64) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

fn overlap_error() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "AVAILABILITY_SLOT_OVERLAP",
        "Availability slots overlap on the same weekday.",
    )
}

/// Validates the replace-whole-week body: weekday/kind/time
/// shape, note caps, and no overlapping slots of either kind
/// on one weekday (touching slots, one ending where the next
/// starts, are fine). Returns slots sorted weekday/start.
fn validate_week(body: &ReplaceAvailabilityRequest) -> Result<Vec<ValidatedSlot>, ApiError> {
    if body.slots.len() > MAX_SLOTS {
        return Err(ApiError::validation(
            "slots must contain at most 100 entries.",
        ));
    }
    // Capacity is clamped to the validated slot cap so the
    // allocation size never depends on unbounded client input.
    let mut slots = Vec::with_capacity(body.slots.len().min(MAX_SLOTS));
    for input in &body.slots {
        if !(1..=7).contains(&input.weekday) {
            return Err(ApiError::validation(
                "weekday must be between 1 (Monday) and 7 (Sunday).",
            ));
        }
        let kind = input.kind.trim();
        if !SLOT_KINDS.contains(&kind) {
            return Err(ApiError::validation(
                "kind must be one of available, unavailable.",
            ));
        }
        let start_minute = parse_time(&input.start_time, TimeBound::Start)?;
        let end_minute = parse_time(&input.end_time, TimeBound::End)?;
        if start_minute >= end_minute {
            return Err(ApiError::validation("endTime must be after startTime."));
        }
        let note = match input.note.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(note) if note.chars().count() <= MAX_NOTE_CHARS => Some(note.to_string()),
            Some(_) => return Err(ApiError::validation("note must be at most 200 characters.")),
        };
        slots.push(ValidatedSlot {
            weekday: input.weekday,
            start_minute,
            end_minute,
            kind: kind.to_string(),
            note,
        });
    }
    slots.sort_by_key(|slot| (slot.weekday, slot.start_minute, slot.end_minute));
    for pair in slots.windows(2) {
        let (previous, next) = (&pair[0], &pair[1]);
        if previous.weekday == next.weekday && next.start_minute < previous.end_minute {
            return Err(overlap_error());
        }
    }
    Ok(slots)
}

/// Shape-checks an RFC 3339 timestamp (`YYYY-MM-DDTHH:MM` with
/// optional seconds/fraction and a `Z` or `±HH:MM` offset) so
/// the database cast that follows can never fail on user
/// input; calendar ranges, including days in month, are
/// checked here because there is no date library in the
/// dependency set.
fn validate_timestamp(raw: &str) -> Result<String, ApiError> {
    let invalid = || ApiError::validation("from and to must be RFC 3339 timestamps.");
    let raw = raw.trim();
    let bytes = raw.as_bytes();
    // 2026-12-17T18:00 at minimum, plus an offset designator.
    if bytes.len() < 17 {
        return Err(invalid());
    }
    let digit = |index: usize| bytes[index].is_ascii_digit();
    let shape = [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15]
        .iter()
        .all(|&index| digit(index))
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && (bytes[10] == b'T' || bytes[10] == b't')
        && bytes[13] == b':';
    if !shape {
        return Err(invalid());
    }
    let number =
        |from: usize, len: usize| -> i64 { raw[from..from + len].parse().expect("digits checked") };
    let (year, month, day) = (number(0, 4), number(5, 2), number(8, 2));
    let (hour, minute) = (number(11, 2), number(14, 2));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return Err(invalid()),
    };
    if day < 1 || day > days_in_month || hour > 23 || minute > 59 {
        return Err(invalid());
    }
    // Remainder: optional :SS(.fraction), then Z or ±HH:MM.
    let mut rest = &raw[16..];
    if let Some(seconds) = rest.strip_prefix(':') {
        if seconds.len() < 2 || !seconds.as_bytes()[..2].iter().all(u8::is_ascii_digit) {
            return Err(invalid());
        }
        if seconds[..2].parse::<i64>().expect("digits checked") > 60 {
            return Err(invalid());
        }
        rest = &seconds[2..];
        if let Some(fraction) = rest.strip_prefix('.') {
            let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return Err(invalid());
            }
            rest = &fraction[digits..];
        }
    }
    let offset_ok = rest == "Z"
        || rest == "z"
        || (rest.len() == 6
            && (rest.starts_with('+') || rest.starts_with('-'))
            && rest.as_bytes()[3] == b':'
            && [1, 2, 4, 5]
                .iter()
                .all(|&index| rest.as_bytes()[index].is_ascii_digit())
            && rest[1..3].parse::<i64>().expect("digits checked") <= 14
            && rest[4..6].parse::<i64>().expect("digits checked") <= 59);
    if !offset_ok {
        return Err(invalid());
    }
    Ok(raw.to_string())
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

/// Active teachers of the center ($1 = center id), shared by
/// the manager window list and its count.
const TEACHER_BASE: &str = "FROM users u \
     WHERE u.center_id = $1::uuid AND u.status = 'active' \
       AND EXISTS (SELECT 1 FROM user_roles ur \
                   JOIN roles r ON r.id = ur.role_id \
                       AND r.code = 'TEACHER' \
                   WHERE ur.user_id = u.id)";

fn teacher_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "TEACHER_NOT_FOUND",
        "Teacher not found.",
    )
}

/// Requires the given availability permission, a center scope
/// and a matrix role; returns the caller, their center id and
/// their role codes.
async fn require_availability(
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

fn row_to_slot(row: &sqlx::postgres::PgRow) -> Result<AvailabilitySlot, ApiError> {
    Ok(AvailabilitySlot {
        id: row.try_get("id")?,
        weekday: row.try_get::<i16, _>("weekday")?.into(),
        start_time: format_time(row.try_get::<i16, _>("start_minute")?.into()),
        end_time: format_time(row.try_get::<i16, _>("end_minute")?.into()),
        kind: row.try_get("kind")?,
        note: row.try_get("note")?,
    })
}

/// Loads one teacher's declared week in weekday/start order.
async fn load_slots(
    state: &AppState,
    center_id: &str,
    teacher_id: &str,
) -> Result<Vec<AvailabilitySlot>, ApiError> {
    let rows = sqlx::query(
        "SELECT id::text AS id, weekday, start_minute, end_minute, \
             kind, note \
         FROM teacher_availability_slots \
         WHERE center_id = $1::uuid AND teacher_id = $2::uuid \
           AND deleted_at IS NULL \
         ORDER BY weekday, start_minute",
    )
    .bind(center_id)
    .bind(teacher_id)
    .fetch_all(&state.pool)
    .await?;
    rows.iter().map(row_to_slot).collect()
}

async fn load_week(
    state: &AppState,
    center_id: &str,
    teacher_id: &str,
    teacher_name: Option<String>,
) -> Result<TeacherAvailability, ApiError> {
    Ok(TeacherAvailability {
        teacher_id: teacher_id.to_string(),
        teacher_name,
        timezone: AVAILABILITY_TIMEZONE.to_string(),
        slots: load_slots(state, center_id, teacher_id).await?,
    })
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/teacher/availability/me` — the caller's own
/// declared week.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/availability/me",
    tag = "teacher",
    description = "The caller's own weekly availability declaration (FR-SUB-01): recurring slots with ISO weekday (1 = Monday .. 7 = Sunday), local HH:MM start/end in Asia/Ho_Chi_Minh, kind available/unavailable and an optional note, in weekday/start order. An empty slots list means nothing declared yet. Requires permission availability:read with the TEACHER role; managers read other teachers through the teachers endpoints and never edit a declaration.",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Own weekly availability", body = Envelope<TeacherAvailability>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_my_availability(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<TeacherAvailability>>, ApiError> {
    let (caller, center_id, _roles) =
        require_availability(&state, &headers, "availability:read", &["TEACHER"]).await?;
    let name: Option<String> =
        sqlx::query_scalar("SELECT full_name FROM users WHERE id = $1::uuid")
            .bind(caller.user_id())
            .fetch_optional(&state.pool)
            .await?;
    let week = load_week(&state, &center_id, caller.user_id(), name).await?;
    Ok(Envelope::ok(week))
}

/// `PUT /api/v1/teacher/availability/me` — replace the
/// caller's whole week.
#[utoipa::path(
    put,
    path = "/api/v1/teacher/availability/me",
    tag = "teacher",
    description = "Replace the caller's whole weekly availability declaration (FR-SUB-01) in one transaction; sending the same week twice leaves the same declaration, and an empty slots list clears it. Each slot: ISO weekday 1-7, local HH:MM startTime/endTime (24:00 allowed as end), kind available/unavailable, optional note up to 200 characters, at most 100 slots. Overlapping slots of either kind on one weekday answer 409 AVAILABILITY_SLOT_OVERLAP (touching slots are fine); the database exclusion constraint enforces the same rule. Requires permission availability:write (TEACHER only, own week only; managers cannot edit on a teacher's behalf).",
    request_body = ReplaceAvailabilityRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Stored weekly availability", body = Envelope<TeacherAvailability>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn replace_my_availability(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ReplaceAvailabilityRequest>,
) -> Result<Json<Envelope<TeacherAvailability>>, ApiError> {
    let (caller, center_id, _roles) =
        require_availability(&state, &headers, "availability:write", &["TEACHER"]).await?;
    let slots = validate_week(&body)?;
    let mut tx = state.pool.begin().await?;
    // Locking the teacher's user row serializes concurrent
    // whole-week replaces of the same teacher.
    let teacher_name: Option<String> = sqlx::query_scalar(
        "SELECT full_name FROM users \
         WHERE id = $1::uuid AND center_id = $2::uuid AND status = 'active' \
         FOR UPDATE",
    )
    .bind(caller.user_id())
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(teacher_name) = teacher_name else {
        return Err(permission_denied());
    };
    sqlx::query(
        "UPDATE teacher_availability_slots \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid AND teacher_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    for slot in &slots {
        sqlx::query(
            "INSERT INTO teacher_availability_slots ( \
                 center_id, teacher_id, weekday, start_minute, \
                 end_minute, kind, note, created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, \
                 $2::uuid, $2::uuid)",
        )
        .bind(&center_id)
        .bind(caller.user_id())
        .bind(i16::try_from(slot.weekday).expect("weekday 1-7"))
        .bind(i16::try_from(slot.start_minute).expect("minute of day"))
        .bind(i16::try_from(slot.end_minute).expect("minute of day"))
        .bind(&slot.kind)
        .bind(&slot.note)
        .execute(&mut *tx)
        .await
        .map_err(|error| match &error {
            // Exclusion constraint backstop behind validation.
            sqlx::Error::Database(db) if db.code().as_deref() == Some("23P01") => overlap_error(),
            _ => ApiError::from(error),
        })?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "teacher_availability.updated",
        "teacher_availability",
        caller.user_id(),
    )
    .await?;
    tx.commit().await?;
    let week = load_week(&state, &center_id, caller.user_id(), Some(teacher_name)).await?;
    Ok(Envelope::ok(week))
}

/// `GET /api/v1/teacher/availability/teachers` — every teacher
/// of the center classified for one concrete window.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/availability/teachers",
    tag = "teacher",
    description = "Classify every active teacher of the center for one concrete time window (FR-SUB-01 scheduling view), paginated page/perPage (default 20, max 100), name order. from/to are required RFC 3339 timestamps, to after from, inside one local day (Asia/Ho_Chi_Minh) so the window maps to one weekday of the recurring declaration. Each row: status available (a declared free slot covers the whole window), busy (a declared busy slot overlaps it or the teacher already teaches/assists an overlapping non-cancelled session, flagged hasTeachingConflict) or undeclared, the declared slot count of the whole week, and the declared slots overlapping the window. Requires permission availability:read with a manager role (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR); a teacher asking answers PERMISSION_DENIED.",
    params(TeachersAvailabilityQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of teachers classified for the window", body = Envelope<Vec<TeacherAvailabilitySummary>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_teachers_availability(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TeachersAvailabilityQuery>,
) -> Result<Json<Envelope<Vec<TeacherAvailabilitySummary>>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_availability(&state, &headers, "availability:read", &MANAGER_ROLES).await?;
    let (Some(from), Some(to)) = (query.from.as_deref(), query.to.as_deref()) else {
        return Err(ApiError::validation(
            "from and to query parameters are required.",
        ));
    };
    let from = validate_timestamp(from)?;
    let to = validate_timestamp(to)?;
    // Resolve the window to one local weekday and minute range;
    // the database clock/timezone rules decide, not the client.
    let window = sqlx::query(
        "SELECT extract(isodow FROM ($1::timestamptz AT TIME ZONE $3))::int \
                 AS weekday, \
             (extract(hour FROM ($1::timestamptz AT TIME ZONE $3)) * 60 \
              + extract(minute FROM ($1::timestamptz AT TIME ZONE $3)))::int \
                 AS start_minute, \
             (extract(hour FROM ($2::timestamptz AT TIME ZONE $3)) * 60 \
              + extract(minute FROM ($2::timestamptz AT TIME ZONE $3)))::int \
                 AS end_minute, \
             ($1::timestamptz AT TIME ZONE $3)::date \
                 = ($2::timestamptz AT TIME ZONE $3)::date AS same_day, \
             $2::timestamptz > $1::timestamptz AS ordered",
    )
    .bind(&from)
    .bind(&to)
    .bind(AVAILABILITY_TIMEZONE)
    .fetch_one(&state.pool)
    .await?;
    let same_day: bool = window.try_get("same_day")?;
    let ordered: bool = window.try_get("ordered")?;
    if !ordered {
        return Err(ApiError::validation("to must be after from."));
    }
    if !same_day {
        return Err(ApiError::validation(
            "from and to must fall on the same local day.",
        ));
    }
    let weekday: i32 = window.try_get("weekday")?;
    let start_minute: i32 = window.try_get("start_minute")?;
    let end_minute: i32 = window.try_get("end_minute")?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*)::bigint {TEACHER_BASE}"
    )))
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT u.id::text AS teacher_id, u.full_name AS teacher_name, \
             EXISTS (SELECT 1 FROM class_sessions s \
                     JOIN classes c ON c.id = s.class_id \
                     WHERE s.center_id = $1::uuid \
                       AND s.deleted_at IS NULL AND c.deleted_at IS NULL \
                       AND s.status <> 'cancelled' \
                       AND s.starts_at < $6::timestamptz \
                       AND s.ends_at > $5::timestamptz \
                       AND (COALESCE(s.teacher_id, c.teacher_id) = u.id \
                         OR COALESCE(s.assistant_id, c.assistant_id) = u.id)) \
                 AS has_teaching_conflict, \
             EXISTS (SELECT 1 FROM teacher_availability_slots a \
                     WHERE a.center_id = $1::uuid AND a.teacher_id = u.id \
                       AND a.deleted_at IS NULL AND a.weekday = $2 \
                       AND a.kind = 'unavailable' \
                       AND a.start_minute < $4 AND a.end_minute > $3) \
                 AS declared_busy, \
             EXISTS (SELECT 1 FROM teacher_availability_slots a \
                     WHERE a.center_id = $1::uuid AND a.teacher_id = u.id \
                       AND a.deleted_at IS NULL AND a.weekday = $2 \
                       AND a.kind = 'available' \
                       AND a.start_minute <= $3 AND a.end_minute >= $4) \
                 AS declared_available, \
             (SELECT count(*)::bigint FROM teacher_availability_slots a \
              WHERE a.center_id = $1::uuid AND a.teacher_id = u.id \
                AND a.deleted_at IS NULL) AS declared_slot_count \
         {TEACHER_BASE} \
         ORDER BY u.full_name, u.id \
         LIMIT $7 OFFSET $8"
    )))
    .bind(&center_id)
    .bind(i16::try_from(weekday).expect("weekday 1-7"))
    .bind(i16::try_from(start_minute).expect("minute of day"))
    .bind(i16::try_from(end_minute).expect("minute of day"))
    .bind(&from)
    .bind(&to)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let teacher_ids: Vec<String> = rows
        .iter()
        .map(|row| row.try_get::<String, _>("teacher_id"))
        .collect::<Result<_, _>>()?;
    // Declared slots overlapping the window for the page's
    // teachers, grouped back in Rust.
    let slot_rows = if teacher_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query(
            "SELECT id::text AS id, teacher_id::text AS teacher_id, \
                 weekday, start_minute, end_minute, kind, note \
             FROM teacher_availability_slots \
             WHERE center_id = $1::uuid AND deleted_at IS NULL \
               AND teacher_id::text = ANY($2) \
               AND weekday = $3 \
               AND start_minute < $5 AND end_minute > $4 \
             ORDER BY start_minute",
        )
        .bind(&center_id)
        .bind(&teacher_ids)
        .bind(i16::try_from(weekday).expect("weekday 1-7"))
        .bind(i16::try_from(start_minute).expect("minute of day"))
        .bind(i16::try_from(end_minute).expect("minute of day"))
        .fetch_all(&state.pool)
        .await?
    };
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        let teacher_id: String = row.try_get("teacher_id")?;
        let has_teaching_conflict: bool = row.try_get("has_teaching_conflict")?;
        let declared_busy: bool = row.try_get("declared_busy")?;
        let declared_available: bool = row.try_get("declared_available")?;
        let status = if has_teaching_conflict || declared_busy {
            "busy"
        } else if declared_available {
            "available"
        } else {
            "undeclared"
        };
        let mut window_slots = Vec::new();
        for slot_row in &slot_rows {
            if slot_row.try_get::<String, _>("teacher_id")? == teacher_id {
                window_slots.push(row_to_slot(slot_row)?);
            }
        }
        items.push(TeacherAvailabilitySummary {
            teacher_id,
            teacher_name: row.try_get("teacher_name")?,
            status: status.to_string(),
            has_teaching_conflict,
            declared_slot_count: row.try_get("declared_slot_count")?,
            window_slots,
        });
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `GET /api/v1/teacher/availability/teachers/{teacherId}` —
/// one teacher's declared week, for managers.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/availability/teachers/{teacherId}",
    tag = "teacher",
    description = "One active teacher's weekly availability declaration (FR-SUB-01), same shape as the own-week read. A user who is not an active teacher of the caller's center answers 404 TEACHER_NOT_FOUND, like a missing one. Requires permission availability:read with a manager role (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR); managers only read, the teacher edits their own declaration.",
    params(("teacherId" = String, Path, description = "Teacher user id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Teacher weekly availability", body = Envelope<TeacherAvailability>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_teacher_availability(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(teacher_id): Path<String>,
) -> Result<Json<Envelope<TeacherAvailability>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_availability(&state, &headers, "availability:read", &MANAGER_ROLES).await?;
    let teacher_id = teacher_id.trim();
    if uuid::Uuid::parse_str(teacher_id).is_err() {
        return Err(teacher_not_found());
    }
    let teacher_name: Option<String> = sqlx::query_scalar(
        "SELECT u.full_name FROM users u \
         WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
           AND u.status = 'active' \
           AND EXISTS (SELECT 1 FROM user_roles ur \
                       JOIN roles r ON r.id = ur.role_id \
                           AND r.code = 'TEACHER' \
                       WHERE ur.user_id = u.id)",
    )
    .bind(teacher_id)
    .bind(&center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(teacher_name) = teacher_name else {
        return Err(teacher_not_found());
    };
    let week = load_week(&state, &center_id, teacher_id, Some(teacher_name)).await?;
    Ok(Envelope::ok(week))
}

#[cfg(test)]
mod tests {
    use super::{
        format_time, parse_time, validate_timestamp, validate_week, AvailabilitySlotInput,
        ReplaceAvailabilityRequest, TimeBound,
    };

    fn slot(weekday: i64, start: &str, end: &str, kind: &str) -> AvailabilitySlotInput {
        AvailabilitySlotInput {
            weekday,
            start_time: start.to_string(),
            end_time: end.to_string(),
            kind: kind.to_string(),
            note: None,
        }
    }

    #[test]
    fn parse_time_accepts_hh_mm_and_day_end_only_as_end() {
        assert_eq!(parse_time("00:00", TimeBound::Start).expect("midnight"), 0);
        assert_eq!(
            parse_time("18:30", TimeBound::Start).expect("evening"),
            18 * 60 + 30
        );
        assert_eq!(parse_time("24:00", TimeBound::End).expect("day end"), 1440);
        assert!(
            parse_time("24:00", TimeBound::Start).is_err(),
            "24:00 is not a start"
        );
        assert!(parse_time("24:01", TimeBound::End).is_err(), "past day end");
        assert!(
            parse_time("9:00", TimeBound::Start).is_err(),
            "needs two digits"
        );
        assert!(
            parse_time("18:60", TimeBound::Start).is_err(),
            "minute range"
        );
        assert!(parse_time("18h30", TimeBound::Start).is_err(), "separator");
        assert_eq!(format_time(0), "00:00");
        assert_eq!(format_time(1440), "24:00");
    }

    #[test]
    fn validate_week_sorts_and_trims_notes() {
        let mut evening = slot(3, "18:00", "21:00", "available");
        evening.note = Some("  dạy được lớp tối  ".to_string());
        let body = ReplaceAvailabilityRequest {
            slots: vec![evening, slot(1, "08:00", "11:00", "unavailable")],
        };
        let slots = validate_week(&body).expect("valid week");
        assert_eq!(slots[0].weekday, 1, "sorted by weekday first");
        assert_eq!(slots[1].note.as_deref(), Some("dạy được lớp tối"));
    }

    #[test]
    fn validate_week_allows_touching_but_not_overlapping_slots() {
        let touching = ReplaceAvailabilityRequest {
            slots: vec![
                slot(2, "08:00", "11:00", "available"),
                slot(2, "11:00", "12:00", "unavailable"),
                slot(3, "08:00", "11:00", "unavailable"),
            ],
        };
        assert!(validate_week(&touching).is_ok(), "touching and other days");
        let overlapping = ReplaceAvailabilityRequest {
            slots: vec![
                slot(2, "08:00", "11:00", "available"),
                slot(2, "10:30", "12:00", "unavailable"),
            ],
        };
        let error = validate_week(&overlapping).expect_err("overlap refused");
        assert_eq!(error.code, "AVAILABILITY_SLOT_OVERLAP");
        let contained = ReplaceAvailabilityRequest {
            slots: vec![
                slot(2, "08:00", "12:00", "available"),
                slot(2, "09:00", "10:00", "available"),
            ],
        };
        assert!(
            validate_week(&contained).is_err(),
            "contained slot overlaps"
        );
    }

    #[test]
    fn validate_week_rejects_bad_shape() {
        for body in [
            ReplaceAvailabilityRequest {
                slots: vec![slot(0, "08:00", "11:00", "available")],
            },
            ReplaceAvailabilityRequest {
                slots: vec![slot(8, "08:00", "11:00", "available")],
            },
            ReplaceAvailabilityRequest {
                slots: vec![slot(1, "11:00", "11:00", "available")],
            },
            ReplaceAvailabilityRequest {
                slots: vec![slot(1, "12:00", "11:00", "available")],
            },
            ReplaceAvailabilityRequest {
                slots: vec![slot(1, "08:00", "11:00", "free")],
            },
        ] {
            assert!(validate_week(&body).is_err(), "invalid slot shape");
        }
        let mut long_note = slot(1, "08:00", "11:00", "available");
        long_note.note = Some("x".repeat(201));
        assert!(
            validate_week(&ReplaceAvailabilityRequest {
                slots: vec![long_note]
            })
            .is_err(),
            "note over 200 characters"
        );
        assert!(
            validate_week(&ReplaceAvailabilityRequest { slots: vec![] })
                .expect("empty week clears")
                .is_empty(),
            "empty week is valid"
        );
    }

    #[test]
    fn validate_timestamp_accepts_rfc3339_shapes() {
        for raw in [
            "2026-12-17T18:00:00+07:00",
            "2026-12-17T11:00:00Z",
            "2026-12-17T18:00+07:00",
            "2026-12-17T18:00:00.500+07:00",
            "2028-02-29T08:00:00+07:00",
        ] {
            assert!(validate_timestamp(raw).is_ok(), "{raw} accepted");
        }
        for raw in [
            "2026-12-17 18:00:00+07:00",
            "2026-12-17T18:00:00",
            "2026-13-17T18:00:00+07:00",
            "2026-02-29T18:00:00+07:00",
            "2026-12-17T24:00:00+07:00",
            "17/12/2026",
            "",
        ] {
            assert!(validate_timestamp(raw).is_err(), "{raw} refused");
        }
    }
}
