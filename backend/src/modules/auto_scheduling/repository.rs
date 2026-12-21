//! SQL repository for automatic schedule
//! planning (feature 64): every query is scoped
//! by the caller's `center_id`, and writes run
//! inside the service transaction together with
//! their audit rows. Rooms and teacher
//! unavailability are read from the existing
//! campus/room and availability tables of the
//! same center; real `class_sessions` are never
//! read or written by this slice.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// One schedule plan of a center, with the
/// counts the list view shows.
#[derive(Debug, Clone)]
pub struct PlanRow {
    pub id: String,
    pub name: String,
    pub week_start: String,
    pub status: String,
    pub working_days: String,
    pub day_start_minute: i32,
    pub day_end_minute: i32,
    pub slot_minutes: i32,
    pub weight_preferred_day: i32,
    pub weight_room_fit: i32,
    pub weight_teacher_balance: i32,
    pub weight_spread: i32,
    pub quality_score_bp: Option<i32>,
    pub placed_sessions: i32,
    pub unplaced_sessions: i32,
    pub demands_total: i64,
    pub conflicts_total: i64,
    pub solved_at: Option<String>,
    pub approved_at: Option<String>,
    pub applied_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One demand of a plan: a class needs a number
/// of weekly sessions with a teacher.
#[derive(Debug, Clone)]
pub struct DemandRow {
    pub id: String,
    pub plan_id: String,
    pub class_label: String,
    pub subject_label: Option<String>,
    pub teacher_label: String,
    pub teacher_id: Option<String>,
    pub sessions_per_week: i32,
    pub duration_minutes: i32,
    pub group_size: i32,
    pub preferred_days: Option<String>,
    pub preferred_start_minute: Option<i32>,
    pub room_type: Option<String>,
    pub priority: i32,
    pub placed_sessions: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// One placed session of a solved plan.
#[derive(Debug)]
pub struct PlacementRow {
    pub id: String,
    pub plan_id: String,
    pub demand_id: String,
    pub class_label: String,
    pub teacher_label: String,
    pub weekday: i32,
    pub start_minute: i32,
    pub end_minute: i32,
    pub room_id: Option<String>,
    pub room_label: String,
    pub room_capacity: i32,
    pub cost: i32,
    pub created_at: String,
}

/// One group of sessions the solver could not
/// place, with the reason kind.
#[derive(Debug)]
pub struct ConflictRow {
    pub id: String,
    pub plan_id: String,
    pub demand_id: Option<String>,
    pub class_label: Option<String>,
    pub teacher_label: Option<String>,
    pub kind: String,
    pub missing_sessions: i32,
    pub created_at: String,
}

/// Registry counts for the summary cards,
/// scoped to the caller's center.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub plans_total: i64,
    pub plans_draft: i64,
    pub plans_solved: i64,
    pub plans_approved: i64,
    pub plans_applied: i64,
    pub plans_archived: i64,
    pub demands_total: i64,
    pub placements_total: i64,
    pub conflicts_total: i64,
    pub rooms_active: i64,
    pub latest_plan_at: Option<String>,
}

/// The fields plan transitions check under a
/// row lock.
pub struct LockedPlan {
    pub status: String,
    pub placed_sessions: i32,
    pub unplaced_sessions: i32,
}

/// One active room the solver may place into.
#[derive(Debug, Clone)]
pub struct RoomRow {
    pub id: String,
    pub code: String,
    pub name: String,
    pub capacity: i32,
    pub room_type: String,
}

/// One declared unavailable slot of a teacher.
#[derive(Debug, Clone)]
pub struct UnavailableRow {
    pub teacher_id: String,
    pub weekday: i32,
    pub start_minute: i32,
    pub end_minute: i32,
}

pub struct PlanFields {
    pub name: String,
    pub week_start: String,
    pub working_days: String,
    pub day_start_minute: i32,
    pub day_end_minute: i32,
    pub slot_minutes: i32,
    pub weight_preferred_day: i32,
    pub weight_room_fit: i32,
    pub weight_teacher_balance: i32,
    pub weight_spread: i32,
}

pub struct DemandFields {
    pub class_label: String,
    pub subject_label: Option<String>,
    pub teacher_label: String,
    pub teacher_id: Option<String>,
    pub sessions_per_week: i32,
    pub duration_minutes: i32,
    pub group_size: i32,
    pub preferred_days: Option<String>,
    pub preferred_start_minute: Option<i32>,
    pub room_type: Option<String>,
    pub priority: i32,
}

pub struct PlacementFields {
    pub demand_id: String,
    pub weekday: i32,
    pub start_minute: i32,
    pub end_minute: i32,
    pub room_id: String,
    pub room_label: String,
    pub room_capacity: i32,
    pub cost: i32,
}

pub struct ConflictFields {
    pub demand_id: String,
    pub kind: String,
    pub missing_sessions: i32,
}

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

// The SELECT prefixes below are compile-time
// constants; list/fetch queries interpolate only
// those constants and bind every value, which is
// what the `AssertSqlSafe` wraps at the call sites
// attest.
const PLAN_SELECT: &str = "SELECT p.id::text AS id, p.name, \
        p.week_start::text AS week_start, p.status, \
        p.working_days, p.day_start_minute, \
        p.day_end_minute, p.slot_minutes, \
        p.weight_preferred_day, p.weight_room_fit, \
        p.weight_teacher_balance, p.weight_spread, \
        p.quality_score_bp, p.placed_sessions, \
        p.unplaced_sessions, \
        (SELECT count(*) FROM schedule_demands d \
          WHERE d.plan_id = p.id \
            AND d.deleted_at IS NULL) AS demands_total, \
        (SELECT count(*) FROM schedule_conflicts c \
          WHERE c.plan_id = p.id \
            AND c.deleted_at IS NULL) AS conflicts_total, \
        p.solved_at::text AS solved_at, \
        p.approved_at::text AS approved_at, \
        p.applied_at::text AS applied_at, \
        u.full_name AS created_by_name, \
        p.created_at::text AS created_at, \
        p.updated_at::text AS updated_at \
     FROM schedule_plans p \
     LEFT JOIN users u ON u.id = p.created_by ";

fn plan_from_row(row: &sqlx::postgres::PgRow) -> Result<PlanRow, ApiError> {
    Ok(PlanRow {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        week_start: row.try_get("week_start")?,
        status: row.try_get("status")?,
        working_days: row.try_get("working_days")?,
        day_start_minute: row.try_get("day_start_minute")?,
        day_end_minute: row.try_get("day_end_minute")?,
        slot_minutes: row.try_get("slot_minutes")?,
        weight_preferred_day: row.try_get("weight_preferred_day")?,
        weight_room_fit: row.try_get("weight_room_fit")?,
        weight_teacher_balance: row.try_get("weight_teacher_balance")?,
        weight_spread: row.try_get("weight_spread")?,
        quality_score_bp: row.try_get("quality_score_bp")?,
        placed_sessions: row.try_get("placed_sessions")?,
        unplaced_sessions: row.try_get("unplaced_sessions")?,
        demands_total: row.try_get("demands_total")?,
        conflicts_total: row.try_get("conflicts_total")?,
        solved_at: row.try_get("solved_at")?,
        approved_at: row.try_get("approved_at")?,
        applied_at: row.try_get("applied_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const DEMAND_SELECT: &str = "SELECT d.id::text AS id, \
        d.plan_id::text AS plan_id, d.class_label, \
        d.subject_label, d.teacher_label, \
        d.teacher_id::text AS teacher_id, \
        d.sessions_per_week, d.duration_minutes, \
        d.group_size, d.preferred_days, \
        d.preferred_start_minute, d.room_type, \
        d.priority, \
        (SELECT count(*) FROM schedule_placements pl \
          WHERE pl.demand_id = d.id \
            AND pl.deleted_at IS NULL) AS placed_sessions, \
        d.created_at::text AS created_at, \
        d.updated_at::text AS updated_at \
     FROM schedule_demands d ";

fn demand_from_row(row: &sqlx::postgres::PgRow) -> Result<DemandRow, ApiError> {
    Ok(DemandRow {
        id: row.try_get("id")?,
        plan_id: row.try_get("plan_id")?,
        class_label: row.try_get("class_label")?,
        subject_label: row.try_get("subject_label")?,
        teacher_label: row.try_get("teacher_label")?,
        teacher_id: row.try_get("teacher_id")?,
        sessions_per_week: row.try_get("sessions_per_week")?,
        duration_minutes: row.try_get("duration_minutes")?,
        group_size: row.try_get("group_size")?,
        preferred_days: row.try_get("preferred_days")?,
        preferred_start_minute: row.try_get("preferred_start_minute")?,
        room_type: row.try_get("room_type")?,
        priority: row.try_get("priority")?,
        placed_sessions: row.try_get("placed_sessions")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub async fn list_plans(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PlanRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM schedule_plans \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2)",
    )
    .bind(center_id)
    .bind(status)
    .fetch_one(pool)
    .await?;
    let sql = format!(
        "{PLAN_SELECT} WHERE p.center_id = $1::uuid \
           AND p.deleted_at IS NULL \
           AND ($2::text IS NULL OR p.status = $2) \
         ORDER BY p.created_at DESC, p.id DESC \
         LIMIT $3 OFFSET $4"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(center_id)
        .bind(status)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await?;
    let plans = rows.iter().map(plan_from_row).collect::<Result<_, _>>()?;
    Ok((plans, total))
}

pub async fn fetch_plan(
    pool: &PgPool,
    center_id: &str,
    plan_id: &str,
) -> Result<Option<PlanRow>, ApiError> {
    let sql = format!(
        "{PLAN_SELECT} WHERE p.center_id = $1::uuid \
           AND p.id = $2::uuid AND p.deleted_at IS NULL"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(center_id)
        .bind(plan_id)
        .fetch_optional(pool)
        .await?;
    row.as_ref().map(plan_from_row).transpose()
}

async fn fetch_plan_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    plan_id: &str,
) -> Result<Option<PlanRow>, ApiError> {
    let sql = format!(
        "{PLAN_SELECT} WHERE p.center_id = $1::uuid \
           AND p.id = $2::uuid AND p.deleted_at IS NULL"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(center_id)
        .bind(plan_id)
        .fetch_optional(&mut **tx)
        .await?;
    row.as_ref().map(plan_from_row).transpose()
}

pub async fn lock_plan(
    tx: &mut Tx<'_>,
    center_id: &str,
    plan_id: &str,
) -> Result<Option<LockedPlan>, ApiError> {
    let row = sqlx::query(
        "SELECT status, placed_sessions, unplaced_sessions \
         FROM schedule_plans \
         WHERE center_id = $1::uuid AND id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(center_id)
    .bind(plan_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok(LockedPlan {
            status: row.try_get("status")?,
            placed_sessions: row.try_get("placed_sessions")?,
            unplaced_sessions: row.try_get("unplaced_sessions")?,
        })
    })
    .transpose()
}

pub async fn insert_plan(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &PlanFields,
) -> Result<PlanRow, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO schedule_plans \
             (center_id, name, week_start, working_days, \
              day_start_minute, day_end_minute, slot_minutes, \
              weight_preferred_day, weight_room_fit, \
              weight_teacher_balance, weight_spread, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3::date, $4, $5, $6, $7, \
                 $8, $9, $10, $11, $12::uuid, $12::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.name)
    .bind(&fields.week_start)
    .bind(&fields.working_days)
    .bind(fields.day_start_minute)
    .bind(fields.day_end_minute)
    .bind(fields.slot_minutes)
    .bind(fields.weight_preferred_day)
    .bind(fields.weight_room_fit)
    .bind(fields.weight_teacher_balance)
    .bind(fields.weight_spread)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    fetch_plan_tx(tx, center_id, &id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn update_plan(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    plan_id: &str,
    fields: &PlanFields,
) -> Result<PlanRow, ApiError> {
    sqlx::query(
        "UPDATE schedule_plans SET name = $3, \
             week_start = $4::date, working_days = $5, \
             day_start_minute = $6, day_end_minute = $7, \
             slot_minutes = $8, weight_preferred_day = $9, \
             weight_room_fit = $10, \
             weight_teacher_balance = $11, \
             weight_spread = $12, updated_at = now(), \
             updated_by = $13::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(plan_id)
    .bind(&fields.name)
    .bind(&fields.week_start)
    .bind(&fields.working_days)
    .bind(fields.day_start_minute)
    .bind(fields.day_end_minute)
    .bind(fields.slot_minutes)
    .bind(fields.weight_preferred_day)
    .bind(fields.weight_room_fit)
    .bind(fields.weight_teacher_balance)
    .bind(fields.weight_spread)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    fetch_plan_tx(tx, center_id, plan_id)
        .await?
        .ok_or_else(ApiError::internal)
}

/// Moves a plan to a lifecycle target and stamps
/// the matching moment column.
pub async fn set_plan_status(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    plan_id: &str,
    status: &str,
) -> Result<PlanRow, ApiError> {
    sqlx::query(
        "UPDATE schedule_plans SET status = $3, \
             approved_at = CASE WHEN $3 = 'approved' \
                 THEN now() ELSE approved_at END, \
             applied_at = CASE WHEN $3 = 'applied' \
                 THEN now() ELSE applied_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(plan_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    fetch_plan_tx(tx, center_id, plan_id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn delete_plan(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    plan_id: &str,
) -> Result<PlanRow, ApiError> {
    let plan = fetch_plan_tx(tx, center_id, plan_id)
        .await?
        .ok_or_else(ApiError::internal)?;
    sqlx::query(
        "UPDATE schedule_plans SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(plan_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(plan)
}

/// Clears a previous solve: placements and
/// conflicts are soft-deleted and the plan goes
/// back to draft with no score.
pub async fn reset_solve(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    plan_id: &str,
) -> Result<(), ApiError> {
    for table in ["schedule_placements", "schedule_conflicts"] {
        let sql = format!(
            "UPDATE {table} SET deleted_at = now(), \
                 deleted_by = $3::uuid, updated_at = now(), \
                 updated_by = $3::uuid \
             WHERE center_id = $1::uuid AND plan_id = $2::uuid \
               AND deleted_at IS NULL"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(center_id)
            .bind(plan_id)
            .bind(user_id)
            .execute(&mut **tx)
            .await?;
    }
    sqlx::query(
        "UPDATE schedule_plans SET status = 'draft', \
             quality_score_bp = NULL, placed_sessions = 0, \
             unplaced_sessions = 0, solved_at = NULL, \
             approved_at = NULL, applied_at = NULL, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(plan_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn list_demands(
    pool: &PgPool,
    center_id: &str,
    plan_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<DemandRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM schedule_demands \
         WHERE center_id = $1::uuid AND plan_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(plan_id)
    .fetch_one(pool)
    .await?;
    let sql = format!(
        "{DEMAND_SELECT} WHERE d.center_id = $1::uuid \
           AND d.plan_id = $2::uuid AND d.deleted_at IS NULL \
         ORDER BY d.priority DESC, d.created_at, d.id \
         LIMIT $3 OFFSET $4"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(center_id)
        .bind(plan_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await?;
    let demands = rows.iter().map(demand_from_row).collect::<Result<_, _>>()?;
    Ok((demands, total))
}

/// Every live demand of a plan in solver order:
/// priority first, then the heavier weekly load,
/// then creation order, so a solve is fully
/// deterministic for the same inputs.
pub async fn demands_for_solve(
    tx: &mut Tx<'_>,
    center_id: &str,
    plan_id: &str,
) -> Result<Vec<DemandRow>, ApiError> {
    let sql = format!(
        "{DEMAND_SELECT} WHERE d.center_id = $1::uuid \
           AND d.plan_id = $2::uuid AND d.deleted_at IS NULL \
         ORDER BY d.priority DESC, d.sessions_per_week DESC, \
                  d.created_at, d.id"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(center_id)
        .bind(plan_id)
        .fetch_all(&mut **tx)
        .await?;
    rows.iter().map(demand_from_row).collect()
}

pub async fn insert_demand(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    plan_id: &str,
    fields: &DemandFields,
) -> Result<DemandRow, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO schedule_demands \
             (center_id, plan_id, class_label, subject_label, \
              teacher_label, teacher_id, sessions_per_week, \
              duration_minutes, group_size, preferred_days, \
              preferred_start_minute, room_type, priority, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::uuid, \
                 $7, $8, $9, $10, $11, $12, $13, \
                 $14::uuid, $14::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(plan_id)
    .bind(&fields.class_label)
    .bind(&fields.subject_label)
    .bind(&fields.teacher_label)
    .bind(&fields.teacher_id)
    .bind(fields.sessions_per_week)
    .bind(fields.duration_minutes)
    .bind(fields.group_size)
    .bind(&fields.preferred_days)
    .bind(fields.preferred_start_minute)
    .bind(&fields.room_type)
    .bind(fields.priority)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    let sql = format!(
        "{DEMAND_SELECT} WHERE d.center_id = $1::uuid \
           AND d.id = $2::uuid AND d.deleted_at IS NULL"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(center_id)
        .bind(&id)
        .fetch_one(&mut **tx)
        .await?;
    demand_from_row(&row)
}

/// The plan a demand belongs to, for the delete
/// guard; `None` when the demand is missing or
/// belongs to another center.
pub async fn demand_plan(
    tx: &mut Tx<'_>,
    center_id: &str,
    demand_id: &str,
) -> Result<Option<String>, ApiError> {
    let plan_id: Option<String> = sqlx::query_scalar(
        "SELECT plan_id::text FROM schedule_demands \
         WHERE center_id = $1::uuid AND id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(demand_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(plan_id)
}

pub async fn delete_demand(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    demand_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE schedule_demands SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(demand_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// True when the id is an active TEACHER or TA
/// account of this center.
pub async fn teacher_in_center(
    pool: &PgPool,
    center_id: &str,
    teacher_id: &str,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id \
         WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
           AND u.status = 'active' \
           AND r.code IN ('TEACHER', 'TA') LIMIT 1",
    )
    .bind(teacher_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn active_rooms(tx: &mut Tx<'_>, center_id: &str) -> Result<Vec<RoomRow>, ApiError> {
    let rows = sqlx::query(
        "SELECT id::text AS id, code, name, capacity, room_type \
         FROM rooms \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND status = 'active' \
         ORDER BY capacity, code, id",
    )
    .bind(center_id)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(RoomRow {
                id: row.try_get("id")?,
                code: row.try_get("code")?,
                name: row.try_get("name")?,
                capacity: row.try_get("capacity")?,
                room_type: row.try_get("room_type")?,
            })
        })
        .collect()
}

pub async fn unavailable_slots(
    tx: &mut Tx<'_>,
    center_id: &str,
    teacher_ids: &[String],
) -> Result<Vec<UnavailableRow>, ApiError> {
    if teacher_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(
        "SELECT teacher_id::text AS teacher_id, weekday, \
                start_minute, end_minute \
         FROM teacher_availability_slots \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND kind = 'unavailable' \
           AND teacher_id = ANY($2::uuid[])",
    )
    .bind(center_id)
    .bind(teacher_ids)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(UnavailableRow {
                teacher_id: row.try_get("teacher_id")?,
                weekday: i32::from(row.try_get::<i16, _>("weekday")?),
                start_minute: i32::from(row.try_get::<i16, _>("start_minute")?),
                end_minute: i32::from(row.try_get::<i16, _>("end_minute")?),
            })
        })
        .collect()
}

pub async fn insert_placement(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    plan_id: &str,
    fields: &PlacementFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO schedule_placements \
             (center_id, plan_id, demand_id, weekday, \
              start_minute, end_minute, room_id, room_label, \
              room_capacity, cost, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, \
                 $7::uuid, $8, $9, $10, $11::uuid, $11::uuid)",
    )
    .bind(center_id)
    .bind(plan_id)
    .bind(&fields.demand_id)
    .bind(fields.weekday)
    .bind(fields.start_minute)
    .bind(fields.end_minute)
    .bind(&fields.room_id)
    .bind(&fields.room_label)
    .bind(fields.room_capacity)
    .bind(fields.cost)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn insert_conflict(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    plan_id: &str,
    fields: &ConflictFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO schedule_conflicts \
             (center_id, plan_id, demand_id, kind, \
              missing_sessions, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, \
                 $6::uuid, $6::uuid)",
    )
    .bind(center_id)
    .bind(plan_id)
    .bind(&fields.demand_id)
    .bind(&fields.kind)
    .bind(fields.missing_sessions)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Stamps a finished solve on the plan.
pub async fn stamp_solved(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    plan_id: &str,
    quality_score_bp: i32,
    placed_sessions: i32,
    unplaced_sessions: i32,
) -> Result<PlanRow, ApiError> {
    sqlx::query(
        "UPDATE schedule_plans SET status = 'solved', \
             quality_score_bp = $3, placed_sessions = $4, \
             unplaced_sessions = $5, solved_at = now(), \
             approved_at = NULL, applied_at = NULL, \
             updated_at = now(), updated_by = $6::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(plan_id)
    .bind(quality_score_bp)
    .bind(placed_sessions)
    .bind(unplaced_sessions)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    fetch_plan_tx(tx, center_id, plan_id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn list_placements(
    pool: &PgPool,
    center_id: &str,
    plan_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PlacementRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM schedule_placements \
         WHERE center_id = $1::uuid AND plan_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(plan_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(
        "SELECT pl.id::text AS id, pl.plan_id::text AS plan_id, \
                pl.demand_id::text AS demand_id, \
                d.class_label, d.teacher_label, pl.weekday, \
                pl.start_minute, pl.end_minute, \
                pl.room_id::text AS room_id, pl.room_label, \
                pl.room_capacity, pl.cost, \
                pl.created_at::text AS created_at \
         FROM schedule_placements pl \
         JOIN schedule_demands d ON d.id = pl.demand_id \
         WHERE pl.center_id = $1::uuid \
           AND pl.plan_id = $2::uuid \
           AND pl.deleted_at IS NULL \
         ORDER BY pl.weekday, pl.start_minute, pl.room_label, pl.id \
         LIMIT $3 OFFSET $4",
    )
    .bind(center_id)
    .bind(plan_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let placements = rows
        .iter()
        .map(|row| {
            Ok(PlacementRow {
                id: row.try_get("id")?,
                plan_id: row.try_get("plan_id")?,
                demand_id: row.try_get("demand_id")?,
                class_label: row.try_get("class_label")?,
                teacher_label: row.try_get("teacher_label")?,
                weekday: row.try_get("weekday")?,
                start_minute: row.try_get("start_minute")?,
                end_minute: row.try_get("end_minute")?,
                room_id: row.try_get("room_id")?,
                room_label: row.try_get("room_label")?,
                room_capacity: row.try_get("room_capacity")?,
                cost: row.try_get("cost")?,
                created_at: row.try_get("created_at")?,
            })
        })
        .collect::<Result<_, ApiError>>()?;
    Ok((placements, total))
}

pub async fn list_conflicts(
    pool: &PgPool,
    center_id: &str,
    plan_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ConflictRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM schedule_conflicts \
         WHERE center_id = $1::uuid AND plan_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(plan_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(
        "SELECT c.id::text AS id, c.plan_id::text AS plan_id, \
                c.demand_id::text AS demand_id, \
                d.class_label, d.teacher_label, c.kind, \
                c.missing_sessions, \
                c.created_at::text AS created_at \
         FROM schedule_conflicts c \
         LEFT JOIN schedule_demands d ON d.id = c.demand_id \
         WHERE c.center_id = $1::uuid \
           AND c.plan_id = $2::uuid \
           AND c.deleted_at IS NULL \
         ORDER BY c.created_at, c.id LIMIT $3 OFFSET $4",
    )
    .bind(center_id)
    .bind(plan_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let conflicts = rows
        .iter()
        .map(|row| {
            Ok(ConflictRow {
                id: row.try_get("id")?,
                plan_id: row.try_get("plan_id")?,
                demand_id: row.try_get("demand_id")?,
                class_label: row.try_get("class_label")?,
                teacher_label: row.try_get("teacher_label")?,
                kind: row.try_get("kind")?,
                missing_sessions: row.try_get("missing_sessions")?,
                created_at: row.try_get("created_at")?,
            })
        })
        .collect::<Result<_, ApiError>>()?;
    Ok((conflicts, total))
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM schedule_plans \
             WHERE center_id = $1::uuid \
               AND deleted_at IS NULL) AS plans_total, \
           (SELECT count(*) FROM schedule_plans \
             WHERE center_id = $1::uuid \
               AND deleted_at IS NULL \
               AND status = 'draft') AS plans_draft, \
           (SELECT count(*) FROM schedule_plans \
             WHERE center_id = $1::uuid \
               AND deleted_at IS NULL \
               AND status = 'solved') AS plans_solved, \
           (SELECT count(*) FROM schedule_plans \
             WHERE center_id = $1::uuid \
               AND deleted_at IS NULL \
               AND status = 'approved') AS plans_approved, \
           (SELECT count(*) FROM schedule_plans \
             WHERE center_id = $1::uuid \
               AND deleted_at IS NULL \
               AND status = 'applied') AS plans_applied, \
           (SELECT count(*) FROM schedule_plans \
             WHERE center_id = $1::uuid \
               AND deleted_at IS NULL \
               AND status = 'archived') AS plans_archived, \
           (SELECT count(*) FROM schedule_demands \
             WHERE center_id = $1::uuid \
               AND deleted_at IS NULL) AS demands_total, \
           (SELECT count(*) FROM schedule_placements \
             WHERE center_id = $1::uuid \
               AND deleted_at IS NULL) AS placements_total, \
           (SELECT count(*) FROM schedule_conflicts \
             WHERE center_id = $1::uuid \
               AND deleted_at IS NULL) AS conflicts_total, \
           (SELECT count(*) FROM rooms \
             WHERE center_id = $1::uuid \
               AND deleted_at IS NULL \
               AND status = 'active') AS rooms_active, \
           (SELECT max(created_at)::text FROM schedule_plans \
             WHERE center_id = $1::uuid \
               AND deleted_at IS NULL) AS latest_plan_at",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        plans_total: row.try_get("plans_total")?,
        plans_draft: row.try_get("plans_draft")?,
        plans_solved: row.try_get("plans_solved")?,
        plans_approved: row.try_get("plans_approved")?,
        plans_applied: row.try_get("plans_applied")?,
        plans_archived: row.try_get("plans_archived")?,
        demands_total: row.try_get("demands_total")?,
        placements_total: row.try_get("placements_total")?,
        conflicts_total: row.try_get("conflicts_total")?,
        rooms_active: row.try_get("rooms_active")?,
        latest_plan_at: row.try_get("latest_plan_at")?,
    })
}

pub async fn audit_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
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
    .bind(user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}
