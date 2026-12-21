//! Service layer for automatic schedule
//! planning (feature 64): week plans with a
//! draft/solved/approved/applied/archived
//! lifecycle, demands a manager states per
//! class, and a deterministic greedy solver.
//! Handlers authenticate and check the
//! permission; this layer re-checks the matrix
//! role from the caller's roles, so a custom
//! role holding a permission alone reaches
//! nothing.
//!
//! Solver: demands are placed in a fixed order
//! (priority, then sessions per week, then
//! creation), one session at a time, each time
//! choosing the cheapest feasible
//! (weekday, start, room) on the plan grid.
//! Hard rules never bend: no teacher, class or
//! room overlap inside the plan, the room seats
//! the group and matches the requested type,
//! and a linked teacher's declared unavailable
//! slots are avoided. Soft cost follows the
//! plan weights: preferred day, room fit,
//! teacher balance across the day and spreading
//! one demand over different days, plus a small
//! preferred-start deviation. Sessions that fit
//! nowhere become conflicts with a reason kind.
//! The same inputs always produce the same
//! placements, so a re-solve is reproducible.
//!
//! Boundary: applying an approved plan only
//! stamps the registry. It never writes or
//! overwrites real `class_sessions`, and
//! existing sessions are not read as blockers;
//! which sessions a plan may replace is still
//! an owner decision.
//!
//! Assumptions pending the owner's word: the
//! objective weights and defaults, the quality
//! score formula, the greedy order, and the
//! roles in the migration.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::auto_scheduling::repository::{
    self, ConflictFields, ConflictRow, DemandFields, DemandRow, PlacementFields, PlacementRow,
    PlanFields, PlanRow, RoomRow, SummaryRow, UnavailableRow,
};

pub const PLAN_STATUSES: [&str; 5] = ["draft", "solved", "approved", "applied", "archived"];
pub const ROOM_TYPES: [&str; 7] = [
    "classroom",
    "computer_lab",
    "lab",
    "music",
    "art",
    "meeting",
    "other",
];
pub const SLOT_MINUTES: [i32; 4] = [15, 30, 45, 60];
/// A plan never solves more demands than this,
/// so one solve stays a bounded request.
pub const MAX_DEMANDS_PER_PLAN: i64 = 200;

/// Roles that may read schedule plans.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage schedule plans.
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

fn plan_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SCHEDULE_PLAN_NOT_FOUND",
        "The requested schedule plan does not exist.",
    )
}

fn demand_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SCHEDULE_DEMAND_NOT_FOUND",
        "The requested schedule demand does not exist.",
    )
}

fn invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SCHEDULE_PLAN_INVALID_TRANSITION",
        "This schedule plan cannot change state that way.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn plan_locked(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SCHEDULE_PLAN_LOCKED",
        "This schedule plan no longer accepts edits; archive it and start a new plan.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn no_demands() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SCHEDULE_PLAN_NO_DEMANDS",
        "Add at least one demand before solving this plan.",
    )
}

fn no_rooms() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SCHEDULE_PLAN_NO_ROOMS",
        "The center has no active room to schedule into.",
    )
}

fn teacher_not_found() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SCHEDULE_TEACHER_NOT_FOUND",
        "The linked teacher is not an active teacher of this center.",
    )
}

// ---------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------

/// Canonical UUID text form, so a malformed id
/// answers the same not-found as a foreign one.
pub fn valid_uuid(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.chars().all(|ch| ch.is_ascii_hexdigit()))
}

fn field_error(field: &str, message: &'static str) -> ApiError {
    let mut error = ApiError::validation(message);
    error.details = Some(serde_json::json!({ "field": field }));
    error
}

fn clean_label(raw: &str, field: &str, max: usize) -> Result<String, ApiError> {
    let value = raw.trim().to_string();
    if value.is_empty() || value.chars().count() > max {
        return Err(field_error(field, "This field has an invalid length."));
    }
    Ok(value)
}

fn clean_optional_label(
    raw: Option<&str>,
    field: &str,
    max: usize,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => Ok(Some(clean_label(value, field, max)?)),
    }
}

/// Parses a weekday list such as `1,2,3,4,5,6`
/// (ISO weekdays, Monday first) into a sorted,
/// deduplicated vector. Empty or out-of-range
/// input is a validation error.
pub fn parse_days(raw: &str, field: &str) -> Result<Vec<i32>, ApiError> {
    let mut days: Vec<i32> = Vec::new();
    for part in raw.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let day: i32 = part.parse().map_err(|_| {
            field_error(field, "Weekdays must be ISO weekdays 1-7, comma separated.")
        })?;
        if !(1..=7).contains(&day) {
            return Err(field_error(
                field,
                "Weekdays must be ISO weekdays 1-7, comma separated.",
            ));
        }
        if !days.contains(&day) {
            days.push(day);
        }
    }
    if days.is_empty() {
        return Err(field_error(
            field,
            "Weekdays must list at least one ISO weekday 1-7.",
        ));
    }
    days.sort_unstable();
    Ok(days)
}

pub fn format_days(days: &[i32]) -> String {
    days.iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

/// A `YYYY-MM-DD` date that really exists,
/// checked without a calendar dependency.
pub fn clean_date(raw: &str, field: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    let parts: Vec<&str> = value.split('-').collect();
    let valid_shape = parts.len() == 3
        && parts[0].len() == 4
        && parts[1].len() == 2
        && parts[2].len() == 2
        && parts
            .iter()
            .all(|part| part.chars().all(|ch| ch.is_ascii_digit()));
    if !valid_shape {
        return Err(field_error(field, "This field must be a YYYY-MM-DD date."));
    }
    let year: i32 = parts[0].parse().unwrap_or(0);
    let month: u32 = parts[1].parse().unwrap_or(0);
    let day: u32 = parts[2].parse().unwrap_or(0);
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    if !(2000..=2100).contains(&year) || day == 0 || day > month_days {
        return Err(field_error(
            field,
            "This field must be a real YYYY-MM-DD date.",
        ));
    }
    Ok(value.to_string())
}

fn bounded(value: i32, min: i32, max: i32, field: &str) -> Result<i32, ApiError> {
    if (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(field_error(
            field,
            "This field is outside its allowed range.",
        ))
    }
}

/// Normalized identity for overlap checks: the
/// linked teacher id when present, otherwise the
/// trimmed lowercase label, so two demands naming
/// the same teacher never double-book them.
pub fn teacher_key(demand: &DemandRow) -> String {
    match &demand.teacher_id {
        Some(id) => format!("id:{id}"),
        None => format!("label:{}", demand.teacher_label.trim().to_lowercase()),
    }
}

pub fn class_key(demand: &DemandRow) -> String {
    demand.class_label.trim().to_lowercase()
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

pub struct PlanInput {
    pub name: String,
    pub week_start: String,
    pub working_days: Option<String>,
    pub day_start_minute: Option<i32>,
    pub day_end_minute: Option<i32>,
    pub slot_minutes: Option<i32>,
    pub weight_preferred_day: Option<i32>,
    pub weight_room_fit: Option<i32>,
    pub weight_teacher_balance: Option<i32>,
    pub weight_spread: Option<i32>,
}

fn plan_fields(input: &PlanInput) -> Result<PlanFields, ApiError> {
    let working_days = match &input.working_days {
        Some(raw) => format_days(&parse_days(raw, "workingDays")?),
        None => "1,2,3,4,5,6".to_string(),
    };
    let day_start_minute = bounded(
        input.day_start_minute.unwrap_or(420),
        0,
        1439,
        "dayStartMinute",
    )?;
    let day_end_minute = bounded(
        input.day_end_minute.unwrap_or(1260),
        1,
        1440,
        "dayEndMinute",
    )?;
    if day_start_minute >= day_end_minute {
        return Err(ApiError::validation(
            "dayStartMinute must be before dayEndMinute.",
        ));
    }
    let slot_minutes = input.slot_minutes.unwrap_or(30);
    if !SLOT_MINUTES.contains(&slot_minutes) {
        return Err(ApiError::validation(
            "slotMinutes must be one of 15, 30, 45 or 60.",
        ));
    }
    Ok(PlanFields {
        name: clean_label(&input.name, "name", 160)?,
        week_start: clean_date(&input.week_start, "weekStart")?,
        working_days,
        day_start_minute,
        day_end_minute,
        slot_minutes,
        weight_preferred_day: bounded(
            input.weight_preferred_day.unwrap_or(40),
            0,
            100,
            "weightPreferredDay",
        )?,
        weight_room_fit: bounded(input.weight_room_fit.unwrap_or(20), 0, 100, "weightRoomFit")?,
        weight_teacher_balance: bounded(
            input.weight_teacher_balance.unwrap_or(20),
            0,
            100,
            "weightTeacherBalance",
        )?,
        weight_spread: bounded(input.weight_spread.unwrap_or(20), 0, 100, "weightSpread")?,
    })
}

pub struct DemandInput {
    pub class_label: String,
    pub subject_label: Option<String>,
    pub teacher_label: String,
    pub teacher_id: Option<String>,
    pub sessions_per_week: Option<i32>,
    pub duration_minutes: Option<i32>,
    pub group_size: Option<i32>,
    pub preferred_days: Option<String>,
    pub preferred_start_minute: Option<i32>,
    pub room_type: Option<String>,
    pub priority: Option<i32>,
}

fn demand_fields(input: &DemandInput) -> Result<DemandFields, ApiError> {
    let teacher_id = match &input.teacher_id {
        None => None,
        Some(raw) if raw.trim().is_empty() => None,
        Some(raw) if valid_uuid(raw.trim()) => Some(raw.trim().to_string()),
        Some(_) => return Err(teacher_not_found()),
    };
    let preferred_days = match &input.preferred_days {
        None => None,
        Some(raw) if raw.trim().is_empty() => None,
        Some(raw) => Some(format_days(&parse_days(raw, "preferredDays")?)),
    };
    let room_type = match &input.room_type {
        None => None,
        Some(raw) if raw.trim().is_empty() => None,
        Some(raw) if ROOM_TYPES.contains(&raw.trim()) => Some(raw.trim().to_string()),
        Some(_) => return Err(ApiError::validation("roomType must be a known room type.")),
    };
    Ok(DemandFields {
        class_label: clean_label(&input.class_label, "classLabel", 160)?,
        subject_label: clean_optional_label(input.subject_label.as_deref(), "subjectLabel", 160)?,
        teacher_label: clean_label(&input.teacher_label, "teacherLabel", 160)?,
        teacher_id,
        sessions_per_week: bounded(
            input.sessions_per_week.unwrap_or(2),
            1,
            14,
            "sessionsPerWeek",
        )?,
        duration_minutes: bounded(
            input.duration_minutes.unwrap_or(90),
            15,
            480,
            "durationMinutes",
        )?,
        group_size: bounded(input.group_size.unwrap_or(20), 1, 500, "groupSize")?,
        preferred_days,
        preferred_start_minute: input
            .preferred_start_minute
            .map(|value| bounded(value, 0, 1439, "preferredStartMinute"))
            .transpose()?,
        room_type,
        priority: bounded(input.priority.unwrap_or(3), 1, 5, "priority")?,
    })
}

// ---------------------------------------------------------------------
// Solver (pure, deterministic)
// ---------------------------------------------------------------------

/// One session the solver placed, before it is
/// written to the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolvedPlacement {
    pub demand_id: String,
    pub weekday: i32,
    pub start_minute: i32,
    pub end_minute: i32,
    pub room_id: String,
    pub room_label: String,
    pub room_capacity: i32,
    pub cost: i32,
}

/// Sessions of one demand that fit nowhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolvedConflict {
    pub demand_id: String,
    pub kind: String,
    pub missing_sessions: i32,
}

pub struct SolveOutcome {
    pub placements: Vec<SolvedPlacement>,
    pub conflicts: Vec<SolvedConflict>,
    pub quality_score_bp: i32,
    pub placed_sessions: i32,
    pub unplaced_sessions: i32,
}

struct Busy {
    key: String,
    weekday: i32,
    start: i32,
    end: i32,
}

fn overlaps(busy: &[Busy], key: &str, weekday: i32, start: i32, end: i32) -> bool {
    busy.iter().any(|slot| {
        slot.key == key && slot.weekday == weekday && start < slot.end && slot.start < end
    })
}

/// Runs the deterministic greedy solver. Pure:
/// the same plan, demands, rooms and unavailable
/// slots always yield the same outcome.
pub fn solve(
    plan: &PlanRow,
    demands: &[DemandRow],
    rooms: &[RoomRow],
    unavailable: &[UnavailableRow],
) -> SolveOutcome {
    let working_days = parse_days(&plan.working_days, "workingDays").unwrap_or_default();
    let mut teacher_busy: Vec<Busy> = Vec::new();
    let mut class_busy: Vec<Busy> = Vec::new();
    let mut room_busy: Vec<Busy> = Vec::new();
    // Sessions already placed per (teacher, weekday)
    // and per (demand, weekday) drive the balance
    // and spread costs.
    let mut teacher_day_load: Vec<(String, i32, i32)> = Vec::new();
    let mut demand_day_count: Vec<(String, i32, i32)> = Vec::new();
    let mut placements: Vec<SolvedPlacement> = Vec::new();
    let mut conflicts: Vec<SolvedConflict> = Vec::new();
    let mut total_sessions: i32 = 0;
    let mut total_cost: i64 = 0;

    for demand in demands {
        total_sessions += demand.sessions_per_week;
        let preferred_days: Vec<i32> = demand
            .preferred_days
            .as_deref()
            .and_then(|raw| parse_days(raw, "preferredDays").ok())
            .unwrap_or_default();
        let fitting_rooms: Vec<&RoomRow> = rooms
            .iter()
            .filter(|room| room.capacity >= demand.group_size)
            .filter(|room| {
                demand
                    .room_type
                    .as_deref()
                    .is_none_or(|kind| room.room_type == kind)
            })
            .collect();
        let mut missing: i32 = 0;
        for _ in 0..demand.sessions_per_week {
            // Candidate search: cheapest feasible
            // (weekday, start, room); ties break by
            // weekday, start, then room code so the
            // result never depends on hash order.
            let mut best: Option<(i32, i32, i32, String, &RoomRow)> = None;
            for &weekday in &working_days {
                let mut start = plan.day_start_minute;
                while start + demand.duration_minutes <= plan.day_end_minute {
                    let end = start + demand.duration_minutes;
                    let teacher_free =
                        !overlaps(&teacher_busy, &teacher_key(demand), weekday, start, end)
                            && !demand.teacher_id.as_deref().is_some_and(|teacher_id| {
                                unavailable.iter().any(|slot| {
                                    slot.teacher_id == teacher_id
                                        && slot.weekday == weekday
                                        && start < slot.end_minute
                                        && slot.start_minute < end
                                })
                            });
                    let class_free =
                        !overlaps(&class_busy, &class_key(demand), weekday, start, end);
                    if teacher_free && class_free {
                        for room in &fitting_rooms {
                            if overlaps(&room_busy, &room.id, weekday, start, end) {
                                continue;
                            }
                            let cost = placement_cost(
                                plan,
                                demand,
                                &preferred_days,
                                weekday,
                                start,
                                room,
                                &teacher_day_load,
                                &demand_day_count,
                            );
                            let candidate = (cost, weekday, start, room.code.clone(), *room);
                            let better = match &best {
                                None => true,
                                Some(current) => {
                                    (candidate.0, candidate.1, candidate.2, &candidate.3)
                                        < (current.0, current.1, current.2, &current.3)
                                }
                            };
                            if better {
                                best = Some(candidate);
                            }
                        }
                    }
                    start += plan.slot_minutes;
                }
            }
            match best {
                Some((cost, weekday, start, _code, room)) => {
                    let end = start + demand.duration_minutes;
                    teacher_busy.push(Busy {
                        key: teacher_key(demand),
                        weekday,
                        start,
                        end,
                    });
                    class_busy.push(Busy {
                        key: class_key(demand),
                        weekday,
                        start,
                        end,
                    });
                    room_busy.push(Busy {
                        key: room.id.clone(),
                        weekday,
                        start,
                        end,
                    });
                    bump(&mut teacher_day_load, &teacher_key(demand), weekday);
                    bump(&mut demand_day_count, &demand.id, weekday);
                    total_cost += i64::from(cost);
                    placements.push(SolvedPlacement {
                        demand_id: demand.id.clone(),
                        weekday,
                        start_minute: start,
                        end_minute: end,
                        room_id: room.id.clone(),
                        room_label: format!("{} · {}", room.code, room.name),
                        room_capacity: room.capacity,
                        cost,
                    });
                }
                None => missing += 1,
            }
        }
        if missing > 0 {
            let kind = if rooms.iter().all(|room| room.capacity < demand.group_size) {
                "no_room_capacity"
            } else if fitting_rooms.is_empty() {
                "no_room_type"
            } else {
                "no_slot_available"
            };
            conflicts.push(SolvedConflict {
                demand_id: demand.id.clone(),
                kind: kind.to_string(),
                missing_sessions: missing,
            });
        }
    }

    let placed_sessions = i32::try_from(placements.len()).unwrap_or(i32::MAX);
    let unplaced_sessions = total_sessions - placed_sessions;
    SolveOutcome {
        quality_score_bp: quality_score_bp(
            placed_sessions,
            total_sessions,
            total_cost,
            max_session_cost(plan),
        ),
        placements,
        conflicts,
        placed_sessions,
        unplaced_sessions,
    }
}

fn bump(counts: &mut Vec<(String, i32, i32)>, key: &str, weekday: i32) {
    if let Some(entry) = counts
        .iter_mut()
        .find(|entry| entry.0 == key && entry.1 == weekday)
    {
        entry.2 += 1;
    } else {
        counts.push((key.to_string(), weekday, 1));
    }
}

fn count_of(counts: &[(String, i32, i32)], key: &str, weekday: i32) -> i32 {
    counts
        .iter()
        .find(|entry| entry.0 == key && entry.1 == weekday)
        .map_or(0, |entry| entry.2)
}

/// Soft cost of one candidate placement. Every
/// term scales with its plan weight, so setting
/// a weight to zero removes that preference.
#[expect(
    clippy::too_many_arguments,
    reason = "the cost terms each read one solver input; bundling them would hide the objective"
)]
fn placement_cost(
    plan: &PlanRow,
    demand: &DemandRow,
    preferred_days: &[i32],
    weekday: i32,
    start: i32,
    room: &RoomRow,
    teacher_day_load: &[(String, i32, i32)],
    demand_day_count: &[(String, i32, i32)],
) -> i32 {
    let mut cost: i32 = 0;
    if !preferred_days.is_empty() && !preferred_days.contains(&weekday) {
        cost += plan.weight_preferred_day * 10;
    }
    // Room fit: wasted seats as a share of the
    // room, so a snug room beats a hall.
    let waste_bp = (room.capacity - demand.group_size) * 100 / room.capacity.max(1);
    cost += plan.weight_room_fit * waste_bp / 10;
    // Teacher balance: each session already on
    // that weekday makes the next one pricier.
    cost +=
        plan.weight_teacher_balance * count_of(teacher_day_load, &teacher_key(demand), weekday) * 5;
    // Spread: a second session of the same demand
    // on one day is allowed but discouraged.
    cost += plan.weight_spread * count_of(demand_day_count, &demand.id, weekday) * 10;
    // Preferred start deviation, one point per
    // slot step away, capped so it never drowns
    // the weighted terms.
    if let Some(preferred) = demand.preferred_start_minute {
        let steps = (start - preferred).abs() / plan.slot_minutes.max(1);
        cost += steps.min(20);
    }
    cost
}

/// The cost of a placement that misses every
/// preference, used to normalize quality.
fn max_session_cost(plan: &PlanRow) -> i64 {
    i64::from(
        plan.weight_preferred_day * 10
            + plan.weight_room_fit * 10
            + plan.weight_teacher_balance * 20
            + plan.weight_spread * 20
            + 20,
    )
    .max(1)
}

/// Quality in basis points: 70% of the score is
/// placing every session, 30% is placing them
/// cheaply against the objective weights.
pub fn quality_score_bp(
    placed: i32,
    total: i32,
    total_cost: i64,
    max_cost_per_session: i64,
) -> i32 {
    if total <= 0 {
        return 0;
    }
    let placed_bp = i64::from(placed) * 7000 / i64::from(total);
    let cheap_bp = if placed > 0 {
        let average = total_cost / i64::from(placed);
        let ratio_bp = (average * 10000 / max_cost_per_session.max(1)).min(10000);
        (10000 - ratio_bp) * 3000 / 10000
    } else {
        0
    };
    i32::try_from((placed_bp + cheap_bp).clamp(0, 10000)).unwrap_or(0)
}

// ---------------------------------------------------------------------
// Plans
// ---------------------------------------------------------------------

pub struct PlanListQuery<'a> {
    pub status: Option<&'a str>,
}

pub async fn list_plans(
    pool: &PgPool,
    caller: &Caller,
    query: PlanListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PlanRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None | Some("" | "all") => None,
        Some(value) if PLAN_STATUSES.contains(&value) => Some(value),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be a known schedule plan status.",
            ))
        }
    };
    repository::list_plans(pool, &caller.center_id, status, limit, offset).await
}

pub async fn get_plan(pool: &PgPool, caller: &Caller, plan_id: &str) -> Result<PlanRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(plan_id) {
        return Err(plan_not_found());
    }
    repository::fetch_plan(pool, &caller.center_id, plan_id)
        .await?
        .ok_or_else(plan_not_found)
}

pub async fn create_plan(
    pool: &PgPool,
    caller: &Caller,
    input: PlanInput,
) -> Result<PlanRow, ApiError> {
    require_manager(caller)?;
    let fields = plan_fields(&input)?;
    let mut tx = pool.begin().await?;
    let plan =
        repository::insert_plan(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "auto_scheduling.plan.create",
        "schedule_plan",
        &plan.id,
        serde_json::json!({
            "status": plan.status,
            "workingDays": plan.working_days,
            "slotMinutes": plan.slot_minutes,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(plan)
}

pub async fn update_plan(
    pool: &PgPool,
    caller: &Caller,
    plan_id: &str,
    input: PlanInput,
) -> Result<PlanRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(plan_id) {
        return Err(plan_not_found());
    }
    let fields = plan_fields(&input)?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_plan(&mut tx, &caller.center_id, plan_id)
        .await?
        .ok_or_else(plan_not_found)?;
    if locked.status != "draft" && locked.status != "solved" {
        return Err(plan_locked(&locked.status));
    }
    // Editing the grid or weights invalidates a
    // previous solve, so the plan returns to
    // draft with no placements.
    if locked.status == "solved" {
        repository::reset_solve(&mut tx, &caller.center_id, &caller.user_id, plan_id).await?;
    }
    let plan = repository::update_plan(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        plan_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "auto_scheduling.plan.update",
        "schedule_plan",
        &plan.id,
        serde_json::json!({ "status": plan.status }),
    )
    .await?;
    tx.commit().await?;
    Ok(plan)
}

/// Plan lifecycle: draft/solved --solve--> solved,
/// solved -> approved -> applied, and archive
/// from draft, solved or approved. Applying only
/// stamps the registry; it never writes real
/// sessions.
pub async fn set_plan_status(
    pool: &PgPool,
    caller: &Caller,
    plan_id: &str,
    target: &str,
) -> Result<PlanRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(plan_id) {
        return Err(plan_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_plan(&mut tx, &caller.center_id, plan_id)
        .await?
        .ok_or_else(plan_not_found)?;
    let allowed = matches!(
        (locked.status.as_str(), target),
        ("solved", "approved")
            | ("approved", "applied")
            | ("draft" | "solved" | "approved", "archived")
    );
    if !allowed {
        return Err(invalid_transition(&locked.status));
    }
    let plan =
        repository::set_plan_status(&mut tx, &caller.center_id, &caller.user_id, plan_id, target)
            .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "auto_scheduling.plan.status",
        "schedule_plan",
        &plan.id,
        serde_json::json!({
            "from": locked.status,
            "to": plan.status,
            "placedSessions": plan.placed_sessions,
            "unplacedSessions": plan.unplaced_sessions,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(plan)
}

pub async fn delete_plan(
    pool: &PgPool,
    caller: &Caller,
    plan_id: &str,
) -> Result<PlanRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(plan_id) {
        return Err(plan_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_plan(&mut tx, &caller.center_id, plan_id)
        .await?
        .ok_or_else(plan_not_found)?;
    if locked.status != "draft" && locked.status != "archived" {
        return Err(invalid_transition(&locked.status));
    }
    let plan =
        repository::delete_plan(&mut tx, &caller.center_id, &caller.user_id, plan_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "auto_scheduling.plan.delete",
        "schedule_plan",
        &plan.id,
        serde_json::json!({ "status": locked.status }),
    )
    .await?;
    tx.commit().await?;
    Ok(plan)
}

/// Solves (or re-solves) a draft or solved plan
/// and stores placements, conflicts and the
/// quality score in one transaction.
pub async fn solve_plan(
    pool: &PgPool,
    caller: &Caller,
    plan_id: &str,
) -> Result<PlanRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(plan_id) {
        return Err(plan_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_plan(&mut tx, &caller.center_id, plan_id)
        .await?
        .ok_or_else(plan_not_found)?;
    if locked.status != "draft" && locked.status != "solved" {
        return Err(plan_locked(&locked.status));
    }
    let plan = repository::fetch_plan(pool, &caller.center_id, plan_id)
        .await?
        .ok_or_else(plan_not_found)?;
    let demands = repository::demands_for_solve(&mut tx, &caller.center_id, plan_id).await?;
    if demands.is_empty() {
        return Err(no_demands());
    }
    let rooms = repository::active_rooms(&mut tx, &caller.center_id).await?;
    if rooms.is_empty() {
        return Err(no_rooms());
    }
    let teacher_ids: Vec<String> = demands
        .iter()
        .filter_map(|demand| demand.teacher_id.clone())
        .collect();
    let unavailable =
        repository::unavailable_slots(&mut tx, &caller.center_id, &teacher_ids).await?;
    let outcome = solve(&plan, &demands, &rooms, &unavailable);
    repository::reset_solve(&mut tx, &caller.center_id, &caller.user_id, plan_id).await?;
    for placement in &outcome.placements {
        repository::insert_placement(
            &mut tx,
            &caller.center_id,
            &caller.user_id,
            plan_id,
            &PlacementFields {
                demand_id: placement.demand_id.clone(),
                weekday: placement.weekday,
                start_minute: placement.start_minute,
                end_minute: placement.end_minute,
                room_id: placement.room_id.clone(),
                room_label: placement.room_label.clone(),
                room_capacity: placement.room_capacity,
                cost: placement.cost,
            },
        )
        .await?;
    }
    for conflict in &outcome.conflicts {
        repository::insert_conflict(
            &mut tx,
            &caller.center_id,
            &caller.user_id,
            plan_id,
            &ConflictFields {
                demand_id: conflict.demand_id.clone(),
                kind: conflict.kind.clone(),
                missing_sessions: conflict.missing_sessions,
            },
        )
        .await?;
    }
    let solved = repository::stamp_solved(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        plan_id,
        outcome.quality_score_bp,
        outcome.placed_sessions,
        outcome.unplaced_sessions,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "auto_scheduling.plan.solve",
        "schedule_plan",
        &solved.id,
        serde_json::json!({
            "status": solved.status,
            "qualityScoreBp": outcome.quality_score_bp,
            "placedSessions": outcome.placed_sessions,
            "unplacedSessions": outcome.unplaced_sessions,
            "conflicts": outcome.conflicts.len(),
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(solved)
}

// ---------------------------------------------------------------------
// Demands, placements, conflicts, summary
// ---------------------------------------------------------------------

pub async fn list_demands(
    pool: &PgPool,
    caller: &Caller,
    plan_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<DemandRow>, i64), ApiError> {
    let _plan = get_plan(pool, caller, plan_id).await?;
    repository::list_demands(pool, &caller.center_id, plan_id, limit, offset).await
}

pub async fn create_demand(
    pool: &PgPool,
    caller: &Caller,
    plan_id: &str,
    input: DemandInput,
) -> Result<DemandRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(plan_id) {
        return Err(plan_not_found());
    }
    let fields = demand_fields(&input)?;
    if let Some(teacher_id) = &fields.teacher_id {
        if !repository::teacher_in_center(pool, &caller.center_id, teacher_id).await? {
            return Err(teacher_not_found());
        }
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_plan(&mut tx, &caller.center_id, plan_id)
        .await?
        .ok_or_else(plan_not_found)?;
    if locked.status != "draft" && locked.status != "solved" {
        return Err(plan_locked(&locked.status));
    }
    let (_demands, total) =
        repository::list_demands(pool, &caller.center_id, plan_id, 1, 0).await?;
    if total >= MAX_DEMANDS_PER_PLAN {
        return Err(ApiError::validation(
            "A plan holds at most 200 demands; split the week into two plans.",
        ));
    }
    if locked.status == "solved" {
        repository::reset_solve(&mut tx, &caller.center_id, &caller.user_id, plan_id).await?;
    }
    let demand = repository::insert_demand(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        plan_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "auto_scheduling.demand.create",
        "schedule_demand",
        &demand.id,
        serde_json::json!({
            "planId": plan_id,
            "sessionsPerWeek": demand.sessions_per_week,
            "durationMinutes": demand.duration_minutes,
            "priority": demand.priority,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(demand)
}

pub async fn delete_demand(
    pool: &PgPool,
    caller: &Caller,
    demand_id: &str,
) -> Result<(), ApiError> {
    require_manager(caller)?;
    if !valid_uuid(demand_id) {
        return Err(demand_not_found());
    }
    let mut tx = pool.begin().await?;
    let plan_id = repository::demand_plan(&mut tx, &caller.center_id, demand_id)
        .await?
        .ok_or_else(demand_not_found)?;
    let locked = repository::lock_plan(&mut tx, &caller.center_id, &plan_id)
        .await?
        .ok_or_else(plan_not_found)?;
    if locked.status != "draft" && locked.status != "solved" {
        return Err(plan_locked(&locked.status));
    }
    if locked.status == "solved" {
        repository::reset_solve(&mut tx, &caller.center_id, &caller.user_id, &plan_id).await?;
    }
    repository::delete_demand(&mut tx, &caller.center_id, &caller.user_id, demand_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "auto_scheduling.demand.delete",
        "schedule_demand",
        demand_id,
        serde_json::json!({ "planId": plan_id }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn list_placements(
    pool: &PgPool,
    caller: &Caller,
    plan_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PlacementRow>, i64), ApiError> {
    let _plan = get_plan(pool, caller, plan_id).await?;
    repository::list_placements(pool, &caller.center_id, plan_id, limit, offset).await
}

pub async fn list_conflicts(
    pool: &PgPool,
    caller: &Caller,
    plan_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ConflictRow>, i64), ApiError> {
    let _plan = get_plan(pool, caller, plan_id).await?;
    repository::list_conflicts(pool, &caller.center_id, plan_id, limit, offset).await
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> PlanRow {
        PlanRow {
            id: "plan-1".to_string(),
            name: "Week 1".to_string(),
            week_start: "2026-12-21".to_string(),
            status: "draft".to_string(),
            working_days: "1,2,3,4,5,6".to_string(),
            day_start_minute: 420,
            day_end_minute: 1260,
            slot_minutes: 30,
            weight_preferred_day: 40,
            weight_room_fit: 20,
            weight_teacher_balance: 20,
            weight_spread: 20,
            quality_score_bp: None,
            placed_sessions: 0,
            unplaced_sessions: 0,
            demands_total: 0,
            conflicts_total: 0,
            solved_at: None,
            approved_at: None,
            applied_at: None,
            created_by_name: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn demand(id: &str, class: &str, teacher: &str, sessions: i32) -> DemandRow {
        DemandRow {
            id: id.to_string(),
            plan_id: "plan-1".to_string(),
            class_label: class.to_string(),
            subject_label: None,
            teacher_label: teacher.to_string(),
            teacher_id: None,
            sessions_per_week: sessions,
            duration_minutes: 90,
            group_size: 20,
            preferred_days: None,
            preferred_start_minute: None,
            room_type: None,
            priority: 3,
            placed_sessions: 0,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn room(id: &str, code: &str, capacity: i32) -> RoomRow {
        RoomRow {
            id: id.to_string(),
            code: code.to_string(),
            name: format!("Room {code}"),
            capacity,
            room_type: "classroom".to_string(),
        }
    }

    #[test]
    fn days_and_dates_are_validated() {
        assert_eq!(parse_days("6,1,1,3", "workingDays").unwrap(), vec![1, 3, 6]);
        assert!(parse_days("", "workingDays").is_err());
        assert!(parse_days("0,8", "workingDays").is_err());
        assert!(parse_days("mon", "workingDays").is_err());
        assert_eq!(format_days(&[1, 3, 6]), "1,3,6");
        assert!(clean_date("2026-12-21", "weekStart").is_ok());
        assert!(clean_date("2026-02-29", "weekStart").is_err());
        assert!(clean_date("2028-02-29", "weekStart").is_ok());
        assert!(clean_date("21/12/2026", "weekStart").is_err());
    }

    #[test]
    fn solver_places_without_overlap_and_spreads_days() {
        let demands = vec![
            demand("d1", "Kids A", "Teacher One", 3),
            demand("d2", "Kids B", "Teacher One", 2),
        ];
        let rooms = vec![room("r1", "P101", 24), room("r2", "P102", 40)];
        let outcome = solve(&plan(), &demands, &rooms, &[]);
        assert_eq!(outcome.placed_sessions, 5);
        assert_eq!(outcome.unplaced_sessions, 0);
        assert_eq!(outcome.conflicts.len(), 0);
        // Same teacher never overlaps.
        for left in &outcome.placements {
            for right in &outcome.placements {
                if left.demand_id == right.demand_id
                    && left.weekday == right.weekday
                    && left.start_minute == right.start_minute
                {
                    continue;
                }
                let same_teacher = true;
                if same_teacher && left.weekday == right.weekday {
                    assert!(
                        left.end_minute <= right.start_minute
                            || right.end_minute <= left.start_minute
                            || (left.demand_id == right.demand_id
                                && left.start_minute == right.start_minute),
                        "teacher overlap: {left:?} vs {right:?}"
                    );
                }
            }
        }
        // Spread keeps the three sessions of d1 on
        // three different weekdays.
        let d1_days: Vec<i32> = outcome
            .placements
            .iter()
            .filter(|placement| placement.demand_id == "d1")
            .map(|placement| placement.weekday)
            .collect();
        let mut unique = d1_days.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), 3, "{d1_days:?}");
        // Deterministic: solving again is identical.
        let again = solve(&plan(), &demands, &rooms, &[]);
        assert_eq!(outcome.placements, again.placements);
        assert!(outcome.quality_score_bp > 7000);
    }

    #[test]
    fn solver_reports_capacity_and_slot_conflicts() {
        let mut big = demand("d1", "Big Class", "Teacher One", 2);
        big.group_size = 60;
        let rooms = vec![room("r1", "P101", 24)];
        let outcome = solve(&plan(), &[big], &rooms, &[]);
        assert_eq!(outcome.placed_sessions, 0);
        assert_eq!(outcome.unplaced_sessions, 2);
        assert_eq!(outcome.conflicts.len(), 1);
        assert_eq!(outcome.conflicts[0].kind, "no_room_capacity");
        assert_eq!(outcome.quality_score_bp, 0);

        // A one-hour window fits one 90-minute
        // session nowhere, so every session is a
        // slot conflict even with a fitting room.
        let mut narrow = plan();
        narrow.day_end_minute = 480;
        let outcome = solve(
            &narrow,
            &[demand("d2", "Kids A", "Teacher One", 1)],
            &rooms,
            &[],
        );
        assert_eq!(outcome.conflicts[0].kind, "no_slot_available");
    }

    #[test]
    fn solver_respects_teacher_unavailability_and_preferences() {
        let mut linked = demand("d1", "Kids A", "Teacher One", 1);
        linked.teacher_id = Some("teacher-1".to_string());
        linked.preferred_days = Some("2".to_string());
        let unavailable = vec![UnavailableRow {
            teacher_id: "teacher-1".to_string(),
            weekday: 2,
            start_minute: 420,
            end_minute: 1260,
        }];
        let rooms = vec![room("r1", "P101", 24)];
        let outcome = solve(&plan(), &[linked], &rooms, &unavailable);
        assert_eq!(outcome.placed_sessions, 1);
        // Tuesday is fully unavailable, so the
        // preferred day yields to the hard rule.
        assert_ne!(outcome.placements[0].weekday, 2);
    }

    #[test]
    fn quality_score_rewards_placement_and_low_cost() {
        assert_eq!(quality_score_bp(0, 4, 0, 1000), 0);
        assert_eq!(quality_score_bp(4, 4, 0, 1000), 10000);
        let half = quality_score_bp(2, 4, 0, 1000);
        assert_eq!(half, 3500 + 3000);
        let pricey = quality_score_bp(4, 4, 4000, 1000);
        assert_eq!(pricey, 7000);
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
        teacher_id: String,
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
        let slug = format!("auto-scheduling-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Auto Scheduling Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [("manager", "ACADEMIC_MANAGER"), ("teacher", "TEACHER")] {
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
        // One campus with two active rooms.
        let campus_id = insert_id(
            pool,
            "INSERT INTO campuses (center_id, code, name) \
             VALUES ($1::uuid, 'CS1', 'Campus 1') RETURNING id::text",
            &[&center_id],
        )
        .await;
        for (code, capacity) in [("P101", "24"), ("P102", "40")] {
            insert_id(
                pool,
                "INSERT INTO rooms \
                     (center_id, campus_id, code, name, capacity) \
                 VALUES ($1::uuid, $2::uuid, $3, $3, $4::int) \
                 RETURNING id::text",
                &[&center_id, &campus_id, code, capacity],
            )
            .await;
        }
        Fixture {
            center_id,
            manager_id: user_ids[0].clone(),
            teacher_id: user_ids[1].clone(),
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, role: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec![role.to_string()],
        }
    }

    fn plan_input() -> PlanInput {
        PlanInput {
            name: "Week 1".to_string(),
            week_start: "2026-12-21".to_string(),
            working_days: None,
            day_start_minute: None,
            day_end_minute: None,
            slot_minutes: None,
            weight_preferred_day: None,
            weight_room_fit: None,
            weight_teacher_balance: None,
            weight_spread: None,
        }
    }

    fn demand_input(class: &str, teacher: &str, sessions: i32) -> DemandInput {
        DemandInput {
            class_label: class.to_string(),
            subject_label: None,
            teacher_label: teacher.to_string(),
            teacher_id: None,
            sessions_per_week: Some(sessions),
            duration_minutes: Some(90),
            group_size: Some(20),
            preferred_days: None,
            preferred_start_minute: None,
            room_type: None,
            priority: None,
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn plan_solve_approve_apply_lifecycle() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let teacher = caller(&fixture, &fixture.teacher_id, "TEACHER");

        // A teacher is outside the reader matrix.
        let denied = create_plan(&pool, &teacher, plan_input())
            .await
            .expect_err("teacher cannot create a plan");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let plan = create_plan(&pool, &manager, plan_input())
            .await
            .expect("create plan");
        assert_eq!(plan.status, "draft");

        // Solving with no demand is refused.
        let empty = solve_plan(&pool, &manager, &plan.id)
            .await
            .expect_err("no demands yet");
        assert_eq!(empty.code, "SCHEDULE_PLAN_NO_DEMANDS");

        create_demand(
            &pool,
            &manager,
            &plan.id,
            demand_input("Kids A", "Teacher One", 3),
        )
        .await
        .expect("demand A");
        let mut big = demand_input("Big Class", "Teacher Two", 1);
        big.group_size = Some(60);
        create_demand(&pool, &manager, &plan.id, big)
            .await
            .expect("demand big");

        let solved = solve_plan(&pool, &manager, &plan.id)
            .await
            .expect("solve plan");
        assert_eq!(solved.status, "solved");
        assert_eq!(solved.placed_sessions, 3);
        assert_eq!(solved.unplaced_sessions, 1);
        assert!(solved.quality_score_bp.is_some_and(|score| score > 0));

        let (placements, total) = list_placements(&pool, &manager, &plan.id, 20, 0)
            .await
            .expect("list placements");
        assert_eq!(total, 3);
        assert_eq!(placements.len(), 3);
        let (conflicts, total) = list_conflicts(&pool, &manager, &plan.id, 20, 0)
            .await
            .expect("list conflicts");
        assert_eq!(total, 1);
        assert_eq!(conflicts[0].kind, "no_room_capacity");

        // Applying before approval is refused.
        let early = set_plan_status(&pool, &manager, &plan.id, "applied")
            .await
            .expect_err("apply needs approval first");
        assert_eq!(early.code, "SCHEDULE_PLAN_INVALID_TRANSITION");

        let approved = set_plan_status(&pool, &manager, &plan.id, "approved")
            .await
            .expect("approve plan");
        assert!(approved.approved_at.is_some());

        // An approved plan no longer accepts demands.
        let locked = create_demand(
            &pool,
            &manager,
            &plan.id,
            demand_input("Kids C", "Teacher One", 1),
        )
        .await
        .expect_err("approved plan is locked");
        assert_eq!(locked.code, "SCHEDULE_PLAN_LOCKED");

        let applied = set_plan_status(&pool, &manager, &plan.id, "applied")
            .await
            .expect("apply plan");
        assert_eq!(applied.status, "applied");
        assert!(applied.applied_at.is_some());

        let summary = summary(&pool, &manager).await.expect("summary");
        assert_eq!(summary.plans_applied, 1);
        assert_eq!(summary.rooms_active, 2);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn foreign_center_and_resolve_reset() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let foreign = Caller {
            user_id: other.manager_id.clone(),
            center_id: other.center_id.clone(),
            roles: vec!["ACADEMIC_MANAGER".to_string()],
        };

        let plan = create_plan(&pool, &manager, plan_input())
            .await
            .expect("create plan");
        let foreign_plan = get_plan(&pool, &foreign, &plan.id)
            .await
            .expect_err("foreign plan reads as missing");
        assert_eq!(foreign_plan.code, "SCHEDULE_PLAN_NOT_FOUND");

        create_demand(
            &pool,
            &manager,
            &plan.id,
            demand_input("Kids A", "Teacher One", 2),
        )
        .await
        .expect("demand");
        let solved = solve_plan(&pool, &manager, &plan.id).await.expect("solve");
        assert_eq!(solved.placed_sessions, 2);

        // Adding a demand to a solved plan resets
        // it to draft and clears the placements.
        create_demand(
            &pool,
            &manager,
            &plan.id,
            demand_input("Kids B", "Teacher Two", 1),
        )
        .await
        .expect("second demand");
        let reset = get_plan(&pool, &manager, &plan.id).await.expect("plan");
        assert_eq!(reset.status, "draft");
        assert_eq!(reset.placed_sessions, 0);
        let (_placements, total) = list_placements(&pool, &manager, &plan.id, 20, 0)
            .await
            .expect("placements cleared");
        assert_eq!(total, 0);

        // A linked teacher must belong to the center.
        let mut linked = demand_input("Kids C", "Outsider", 1);
        linked.teacher_id = Some(other.teacher_id.clone());
        let refused = create_demand(&pool, &manager, &plan.id, linked)
            .await
            .expect_err("foreign teacher refused");
        assert_eq!(refused.code, "SCHEDULE_TEACHER_NOT_FOUND");
    }
}
