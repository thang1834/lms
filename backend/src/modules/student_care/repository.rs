//! SQL repository for student care services
//! (phase 9, feature 77): every query is scoped
//! by the caller's `center_id`, route rows carry
//! their passenger counts, and writes run inside
//! the service transaction together with their
//! audit rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// One school-bus route with passenger counts.
#[derive(Debug)]
pub struct RouteRow {
    pub id: String,
    pub name: String,
    pub direction: String,
    pub vehicle_plate: Option<String>,
    pub driver_name: Option<String>,
    pub driver_phone: Option<String>,
    pub capacity: i32,
    pub departure_time: Option<String>,
    pub status: String,
    pub note: Option<String>,
    pub passenger_count: i64,
    pub boarded_count: i64,
    pub dropped_count: i64,
    pub absent_count: i64,
    pub created_by_name: Option<String>,
    pub activated_at: Option<String>,
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One passenger line of a route roster.
#[derive(Debug)]
pub struct PassengerRow {
    pub id: String,
    pub sequence: i32,
    pub student_name: String,
    pub student_code: Option<String>,
    pub pickup_point: String,
    pub guardian_phone: Option<String>,
    pub status: String,
    pub note: Option<String>,
    pub boarded_at: Option<String>,
    pub dropped_at: Option<String>,
}

/// One boarding (meal and nap) record.
#[derive(Debug)]
pub struct BoardingRow {
    pub id: String,
    pub student_name: String,
    pub student_code: Option<String>,
    pub service_date: String,
    pub meal_type: String,
    pub nap: bool,
    pub dietary_note: Option<String>,
    pub status: String,
    pub note: Option<String>,
    pub checked_in_at: Option<String>,
    pub checked_out_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One student medical record.
#[derive(Debug)]
pub struct MedicalRow {
    pub id: String,
    pub student_name: String,
    pub student_code: Option<String>,
    pub record_type: String,
    pub severity: String,
    pub occurred_on: String,
    pub summary: String,
    pub action_taken: Option<String>,
    pub guardian_notified: bool,
    pub follow_up_date: Option<String>,
    pub status: String,
    pub resolved_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Care counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub routes_total: i64,
    pub routes_active: i64,
    pub routes_suspended: i64,
    pub passengers_total: i64,
    pub passengers_boarded: i64,
    pub boarding_today: i64,
    pub boarding_present: i64,
    pub medical_open: i64,
    pub medical_monitoring: i64,
    pub medical_referred: i64,
    pub medical_severe_open: i64,
    pub latest_record_at: Option<String>,
}

const ROUTE_COLUMNS: &str = "r.id::text AS id, r.name, \
     r.direction, r.vehicle_plate, r.driver_name, \
     r.driver_phone, r.capacity, r.departure_time, \
     r.status, r.note, \
     (SELECT count(*) FROM transport_passengers p \
      WHERE p.route_id = r.id \
        AND p.status <> 'cancelled' \
        AND p.deleted_at IS NULL) AS passenger_count, \
     (SELECT count(*) FROM transport_passengers p \
      WHERE p.route_id = r.id AND p.status = 'boarded' \
        AND p.deleted_at IS NULL) AS boarded_count, \
     (SELECT count(*) FROM transport_passengers p \
      WHERE p.route_id = r.id AND p.status = 'dropped' \
        AND p.deleted_at IS NULL) AS dropped_count, \
     (SELECT count(*) FROM transport_passengers p \
      WHERE p.route_id = r.id AND p.status = 'absent' \
        AND p.deleted_at IS NULL) AS absent_count, \
     creator.full_name AS created_by_name, \
     r.activated_at::text AS activated_at, \
     r.archived_at::text AS archived_at, \
     r.created_at::text AS created_at, \
     r.updated_at::text AS updated_at";

const ROUTE_FROM: &str = "FROM transport_routes r \
     LEFT JOIN users creator ON creator.id = r.created_by";

fn route_from_row(row: &sqlx::postgres::PgRow) -> Result<RouteRow, ApiError> {
    Ok(RouteRow {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        direction: row.try_get("direction")?,
        vehicle_plate: row.try_get("vehicle_plate")?,
        driver_name: row.try_get("driver_name")?,
        driver_phone: row.try_get("driver_phone")?,
        capacity: row.try_get("capacity")?,
        departure_time: row.try_get("departure_time")?,
        status: row.try_get("status")?,
        note: row.try_get("note")?,
        passenger_count: row.try_get("passenger_count")?,
        boarded_count: row.try_get("boarded_count")?,
        dropped_count: row.try_get("dropped_count")?,
        absent_count: row.try_get("absent_count")?,
        created_by_name: row.try_get("created_by_name")?,
        activated_at: row.try_get("activated_at")?,
        archived_at: row.try_get("archived_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn passenger_from_row(row: &sqlx::postgres::PgRow) -> Result<PassengerRow, ApiError> {
    Ok(PassengerRow {
        id: row.try_get("id")?,
        sequence: row.try_get("sequence")?,
        student_name: row.try_get("student_name")?,
        student_code: row.try_get("student_code")?,
        pickup_point: row.try_get("pickup_point")?,
        guardian_phone: row.try_get("guardian_phone")?,
        status: row.try_get("status")?,
        note: row.try_get("note")?,
        boarded_at: row.try_get("boarded_at")?,
        dropped_at: row.try_get("dropped_at")?,
    })
}

const BOARDING_COLUMNS: &str = "b.id::text AS id, b.student_name, \
     b.student_code, b.service_date::text AS service_date, \
     b.meal_type, b.nap, b.dietary_note, b.status, b.note, \
     b.checked_in_at::text AS checked_in_at, \
     b.checked_out_at::text AS checked_out_at, \
     creator.full_name AS created_by_name, \
     b.created_at::text AS created_at, \
     b.updated_at::text AS updated_at";

const BOARDING_FROM: &str = "FROM boarding_records b \
     LEFT JOIN users creator ON creator.id = b.created_by";

fn boarding_from_row(row: &sqlx::postgres::PgRow) -> Result<BoardingRow, ApiError> {
    Ok(BoardingRow {
        id: row.try_get("id")?,
        student_name: row.try_get("student_name")?,
        student_code: row.try_get("student_code")?,
        service_date: row.try_get("service_date")?,
        meal_type: row.try_get("meal_type")?,
        nap: row.try_get("nap")?,
        dietary_note: row.try_get("dietary_note")?,
        status: row.try_get("status")?,
        note: row.try_get("note")?,
        checked_in_at: row.try_get("checked_in_at")?,
        checked_out_at: row.try_get("checked_out_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const MEDICAL_COLUMNS: &str = "m.id::text AS id, m.student_name, \
     m.student_code, m.record_type, m.severity, \
     m.occurred_on::text AS occurred_on, m.summary, \
     m.action_taken, m.guardian_notified, \
     m.follow_up_date::text AS follow_up_date, m.status, \
     m.resolved_at::text AS resolved_at, \
     creator.full_name AS created_by_name, \
     m.created_at::text AS created_at, \
     m.updated_at::text AS updated_at";

const MEDICAL_FROM: &str = "FROM medical_records m \
     LEFT JOIN users creator ON creator.id = m.created_by";

fn medical_from_row(row: &sqlx::postgres::PgRow) -> Result<MedicalRow, ApiError> {
    Ok(MedicalRow {
        id: row.try_get("id")?,
        student_name: row.try_get("student_name")?,
        student_code: row.try_get("student_code")?,
        record_type: row.try_get("record_type")?,
        severity: row.try_get("severity")?,
        occurred_on: row.try_get("occurred_on")?,
        summary: row.try_get("summary")?,
        action_taken: row.try_get("action_taken")?,
        guardian_notified: row.try_get("guardian_notified")?,
        follow_up_date: row.try_get("follow_up_date")?,
        status: row.try_get("status")?,
        resolved_at: row.try_get("resolved_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

// ---------------------------------------------------------------------
// Transport routes
// ---------------------------------------------------------------------

/// Route list filters, already validated.
pub struct RouteFilter<'a> {
    pub status: Option<&'a str>,
    pub direction: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_routes(
    pool: &PgPool,
    center_id: &str,
    filter: &RouteFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RouteRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM transport_routes \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR direction = $3) \
           AND ($4::text IS NULL \
                OR name ILIKE '%' || $4 || '%')",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.direction)
    .bind(filter.search)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ROUTE_COLUMNS} {ROUTE_FROM} \
         WHERE r.center_id = $1::uuid \
           AND r.deleted_at IS NULL \
           AND ($2::text IS NULL OR r.status = $2) \
           AND ($3::text IS NULL \
                OR r.direction = $3) \
           AND ($4::text IS NULL \
                OR r.name ILIKE '%' || $4 || '%') \
         ORDER BY CASE r.status \
                  WHEN 'active' THEN 0 \
                  WHEN 'draft' THEN 1 \
                  WHEN 'suspended' THEN 2 ELSE 3 END, \
                  r.departure_time NULLS LAST, \
                  r.created_at DESC, r.id \
         LIMIT $5 OFFSET $6"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.direction)
    .bind(filter.search)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let routes = rows.iter().map(route_from_row).collect::<Result<_, _>>()?;
    Ok((routes, total))
}

pub async fn fetch_route(
    pool: &PgPool,
    center_id: &str,
    route_id: &str,
) -> Result<Option<RouteRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ROUTE_COLUMNS} {ROUTE_FROM} \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL"
    )))
    .bind(route_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(route_from_row).transpose()
}

pub async fn list_passengers(
    pool: &PgPool,
    center_id: &str,
    route_id: &str,
) -> Result<Vec<PassengerRow>, ApiError> {
    let rows = sqlx::query(
        "SELECT id::text AS id, sequence, \
                student_name, student_code, \
                pickup_point, guardian_phone, \
                status, note, \
                boarded_at::text AS boarded_at, \
                dropped_at::text AS dropped_at \
         FROM transport_passengers \
         WHERE center_id = $1::uuid \
           AND route_id = $2::uuid \
           AND deleted_at IS NULL \
         ORDER BY sequence",
    )
    .bind(center_id)
    .bind(route_id)
    .fetch_all(pool)
    .await?;
    rows.iter().map(passenger_from_row).collect()
}

/// Validated route fields, ready to bind.
pub struct RouteFields<'a> {
    pub name: &'a str,
    pub direction: &'a str,
    pub vehicle_plate: Option<&'a str>,
    pub driver_name: Option<&'a str>,
    pub driver_phone: Option<&'a str>,
    pub capacity: i32,
    pub departure_time: Option<&'a str>,
    pub note: Option<&'a str>,
}

pub async fn insert_route(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &RouteFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO transport_routes \
             (center_id, name, direction, \
              vehicle_plate, driver_name, \
              driver_phone, capacity, \
              departure_time, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, \
                 $8, $9, $10::uuid, $10::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.name)
    .bind(fields.direction)
    .bind(fields.vehicle_plate)
    .bind(fields.driver_name)
    .bind(fields.driver_phone)
    .bind(fields.capacity)
    .bind(fields.departure_time)
    .bind(fields.note)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// One passenger to store on a route roster.
pub struct PassengerFields<'a> {
    pub sequence: i32,
    pub student_name: &'a str,
    pub student_code: Option<&'a str>,
    pub pickup_point: &'a str,
    pub guardian_phone: Option<&'a str>,
    pub note: Option<&'a str>,
}

pub async fn insert_passenger(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    route_id: &str,
    user_id: &str,
    fields: &PassengerFields<'_>,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO transport_passengers \
             (center_id, route_id, sequence, \
              student_name, student_code, \
              pickup_point, guardian_phone, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7, $8, $9::uuid, $9::uuid)",
    )
    .bind(center_id)
    .bind(route_id)
    .bind(fields.sequence)
    .bind(fields.student_name)
    .bind(fields.student_code)
    .bind(fields.pickup_point)
    .bind(fields.guardian_phone)
    .bind(fields.note)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Route facts the service needs under the row lock.
pub struct LockedRoute {
    pub status: String,
    pub direction: String,
    pub capacity: i32,
}

pub async fn lock_route(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    route_id: &str,
) -> Result<Option<LockedRoute>, ApiError> {
    let row = sqlx::query(
        "SELECT status, direction, capacity \
         FROM transport_routes \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(route_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedRoute {
            status: row.try_get("status")?,
            direction: row.try_get("direction")?,
            capacity: row.try_get("capacity")?,
        })),
        None => Ok(None),
    }
}

/// Seats taken on a route: every live passenger
/// except a cancelled one keeps a seat.
pub async fn seats_taken(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    route_id: &str,
) -> Result<i64, ApiError> {
    let taken: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM transport_passengers \
         WHERE route_id = $1::uuid \
           AND center_id = $2::uuid \
           AND status <> 'cancelled' \
           AND deleted_at IS NULL",
    )
    .bind(route_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(taken)
}

/// Next free roster sequence of a route.
pub async fn next_sequence(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    route_id: &str,
) -> Result<i32, ApiError> {
    let next: i32 = sqlx::query_scalar(
        "SELECT coalesce(max(sequence), 0) + 1 \
         FROM transport_passengers \
         WHERE route_id = $1::uuid \
           AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(route_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(next)
}

/// Whether the same student already holds a live,
/// non-cancelled seat on the route.
pub async fn passenger_exists(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    route_id: &str,
    student_name: &str,
    student_code: Option<&str>,
) -> Result<bool, ApiError> {
    let found: bool = sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM transport_passengers \
             WHERE route_id = $1::uuid \
               AND center_id = $2::uuid \
               AND lower(student_name) = lower($3) \
               AND coalesce(student_code, '') \
                   = coalesce($4, '') \
               AND status <> 'cancelled' \
               AND deleted_at IS NULL)",
    )
    .bind(route_id)
    .bind(center_id)
    .bind(student_name)
    .bind(student_code)
    .fetch_one(&mut **tx)
    .await?;
    Ok(found)
}

/// Moves a route to `status`, stamping the
/// lifecycle timestamp that belongs to it.
pub async fn set_route_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    route_id: &str,
    user_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE transport_routes \
         SET status = $4, \
             activated_at = CASE WHEN $4 = 'active' \
                                 THEN now() \
                                 ELSE activated_at END, \
             archived_at = CASE WHEN $4 = 'archived' \
                                THEN now() \
                                ELSE archived_at END, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(route_id)
    .bind(center_id)
    .bind(user_id)
    .bind(status)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Records one passenger outcome inside its route;
/// returns whether the passenger exists there.
pub async fn set_passenger_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    route_id: &str,
    passenger_id: &str,
    user_id: &str,
    status: &str,
) -> Result<bool, ApiError> {
    let result = sqlx::query(
        "UPDATE transport_passengers \
         SET status = $5, \
             boarded_at = CASE WHEN $5 = 'boarded' \
                               THEN now() \
                               WHEN $5 = 'registered' \
                               THEN NULL \
                               ELSE boarded_at END, \
             dropped_at = CASE WHEN $5 = 'dropped' \
                               THEN now() \
                               WHEN $5 = 'registered' \
                               THEN NULL \
                               ELSE dropped_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $3::uuid AND route_id = $1::uuid \
           AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(route_id)
    .bind(center_id)
    .bind(passenger_id)
    .bind(user_id)
    .bind(status)
    .execute(&mut **tx)
    .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn soft_delete_route(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    route_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE transport_passengers \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE route_id = $1::uuid \
           AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(route_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE transport_routes \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(route_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Boarding records
// ---------------------------------------------------------------------

/// Boarding list filters, already validated.
pub struct BoardingFilter<'a> {
    pub status: Option<&'a str>,
    pub service_date: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_boarding(
    pool: &PgPool,
    center_id: &str,
    filter: &BoardingFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<BoardingRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM boarding_records \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::date IS NULL \
                OR service_date = $3::date) \
           AND ($4::text IS NULL \
                OR student_name ILIKE '%' || $4 || '%')",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.service_date)
    .bind(filter.search)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {BOARDING_COLUMNS} {BOARDING_FROM} \
         WHERE b.center_id = $1::uuid \
           AND b.deleted_at IS NULL \
           AND ($2::text IS NULL OR b.status = $2) \
           AND ($3::date IS NULL \
                OR b.service_date = $3::date) \
           AND ($4::text IS NULL \
                OR b.student_name \
                   ILIKE '%' || $4 || '%') \
         ORDER BY b.service_date DESC, \
                  CASE b.status \
                  WHEN 'present' THEN 0 \
                  WHEN 'registered' THEN 1 ELSE 2 END, \
                  b.student_name, b.id \
         LIMIT $5 OFFSET $6"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.service_date)
    .bind(filter.search)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let records = rows
        .iter()
        .map(boarding_from_row)
        .collect::<Result<_, _>>()?;
    Ok((records, total))
}

pub async fn fetch_boarding(
    pool: &PgPool,
    center_id: &str,
    record_id: &str,
) -> Result<Option<BoardingRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {BOARDING_COLUMNS} {BOARDING_FROM} \
         WHERE b.id = $1::uuid AND b.center_id = $2::uuid \
           AND b.deleted_at IS NULL"
    )))
    .bind(record_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(boarding_from_row).transpose()
}

/// Validated boarding fields, ready to bind.
pub struct BoardingFields<'a> {
    pub student_name: &'a str,
    pub student_code: Option<&'a str>,
    pub service_date: &'a str,
    pub meal_type: &'a str,
    pub nap: bool,
    pub dietary_note: Option<&'a str>,
    pub note: Option<&'a str>,
}

/// Whether the student already has a live,
/// non-cancelled boarding record that day.
pub async fn boarding_exists(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    fields: &BoardingFields<'_>,
) -> Result<bool, ApiError> {
    let found: bool = sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM boarding_records \
             WHERE center_id = $1::uuid \
               AND service_date = $2::date \
               AND lower(student_name) = lower($3) \
               AND coalesce(student_code, '') \
                   = coalesce($4, '') \
               AND status <> 'cancelled' \
               AND deleted_at IS NULL)",
    )
    .bind(center_id)
    .bind(fields.service_date)
    .bind(fields.student_name)
    .bind(fields.student_code)
    .fetch_one(&mut **tx)
    .await?;
    Ok(found)
}

pub async fn insert_boarding(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &BoardingFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO boarding_records \
             (center_id, student_name, student_code, \
              service_date, meal_type, nap, \
              dietary_note, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4::date, $5, $6, \
                 $7, $8, $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.student_name)
    .bind(fields.student_code)
    .bind(fields.service_date)
    .bind(fields.meal_type)
    .bind(fields.nap)
    .bind(fields.dietary_note)
    .bind(fields.note)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Boarding facts the service needs under the lock.
pub struct LockedBoarding {
    pub status: String,
    pub meal_type: String,
}

pub async fn lock_boarding(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    record_id: &str,
) -> Result<Option<LockedBoarding>, ApiError> {
    let row = sqlx::query(
        "SELECT status, meal_type \
         FROM boarding_records \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(record_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedBoarding {
            status: row.try_get("status")?,
            meal_type: row.try_get("meal_type")?,
        })),
        None => Ok(None),
    }
}

pub async fn set_boarding_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    record_id: &str,
    user_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE boarding_records \
         SET status = $4, \
             checked_in_at = CASE WHEN $4 = 'present' \
                                  THEN now() \
                                  ELSE checked_in_at END, \
             checked_out_at = CASE \
                 WHEN $4 = 'completed' THEN now() \
                 ELSE checked_out_at END, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(record_id)
    .bind(center_id)
    .bind(user_id)
    .bind(status)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn soft_delete_boarding(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    record_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE boarding_records \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(record_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Medical records
// ---------------------------------------------------------------------

/// Medical list filters, already validated.
pub struct MedicalFilter<'a> {
    pub status: Option<&'a str>,
    pub record_type: Option<&'a str>,
    pub severity: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_medical(
    pool: &PgPool,
    center_id: &str,
    filter: &MedicalFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MedicalRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM medical_records \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL \
                OR record_type = $3) \
           AND ($4::text IS NULL OR severity = $4) \
           AND ($5::text IS NULL \
                OR student_name ILIKE '%' || $5 || '%')",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.record_type)
    .bind(filter.severity)
    .bind(filter.search)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {MEDICAL_COLUMNS} {MEDICAL_FROM} \
         WHERE m.center_id = $1::uuid \
           AND m.deleted_at IS NULL \
           AND ($2::text IS NULL OR m.status = $2) \
           AND ($3::text IS NULL \
                OR m.record_type = $3) \
           AND ($4::text IS NULL \
                OR m.severity = $4) \
           AND ($5::text IS NULL \
                OR m.student_name \
                   ILIKE '%' || $5 || '%') \
         ORDER BY CASE m.status \
                  WHEN 'open' THEN 0 \
                  WHEN 'referred' THEN 1 \
                  WHEN 'monitoring' THEN 2 ELSE 3 END, \
                  CASE m.severity \
                  WHEN 'critical' THEN 0 \
                  WHEN 'high' THEN 1 \
                  WHEN 'medium' THEN 2 ELSE 3 END, \
                  m.occurred_on DESC, m.id \
         LIMIT $6 OFFSET $7"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.record_type)
    .bind(filter.severity)
    .bind(filter.search)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let records = rows
        .iter()
        .map(medical_from_row)
        .collect::<Result<_, _>>()?;
    Ok((records, total))
}

pub async fn fetch_medical(
    pool: &PgPool,
    center_id: &str,
    record_id: &str,
) -> Result<Option<MedicalRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {MEDICAL_COLUMNS} {MEDICAL_FROM} \
         WHERE m.id = $1::uuid AND m.center_id = $2::uuid \
           AND m.deleted_at IS NULL"
    )))
    .bind(record_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(medical_from_row).transpose()
}

/// Validated medical fields, ready to bind.
pub struct MedicalFields<'a> {
    pub student_name: &'a str,
    pub student_code: Option<&'a str>,
    pub record_type: &'a str,
    pub severity: &'a str,
    pub occurred_on: &'a str,
    pub summary: &'a str,
    pub action_taken: Option<&'a str>,
    pub guardian_notified: bool,
    pub follow_up_date: Option<&'a str>,
}

pub async fn insert_medical(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &MedicalFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO medical_records \
             (center_id, student_name, student_code, \
              record_type, severity, occurred_on, \
              summary, action_taken, \
              guardian_notified, follow_up_date, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6::date, \
                 $7, $8, $9, $10::date, \
                 $11::uuid, $11::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.student_name)
    .bind(fields.student_code)
    .bind(fields.record_type)
    .bind(fields.severity)
    .bind(fields.occurred_on)
    .bind(fields.summary)
    .bind(fields.action_taken)
    .bind(fields.guardian_notified)
    .bind(fields.follow_up_date)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Medical facts the service needs under the lock.
pub struct LockedMedical {
    pub status: String,
    pub record_type: String,
    pub severity: String,
}

pub async fn lock_medical(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    record_id: &str,
) -> Result<Option<LockedMedical>, ApiError> {
    let row = sqlx::query(
        "SELECT status, record_type, severity \
         FROM medical_records \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(record_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedMedical {
            status: row.try_get("status")?,
            record_type: row.try_get("record_type")?,
            severity: row.try_get("severity")?,
        })),
        None => Ok(None),
    }
}

pub async fn set_medical_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    record_id: &str,
    user_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE medical_records \
         SET status = $4, \
             resolved_at = CASE WHEN $4 = 'resolved' \
                                THEN now() \
                                ELSE resolved_at END, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(record_id)
    .bind(center_id)
    .bind(user_id)
    .bind(status)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Summary and audit
// ---------------------------------------------------------------------

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM transport_routes \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS routes_total, \
           (SELECT count(*) FROM transport_routes \
            WHERE center_id = $1::uuid \
              AND status = 'active' \
              AND deleted_at IS NULL) AS routes_active, \
           (SELECT count(*) FROM transport_routes \
            WHERE center_id = $1::uuid \
              AND status = 'suspended' \
              AND deleted_at IS NULL) \
               AS routes_suspended, \
           (SELECT count(*) FROM transport_passengers \
            WHERE center_id = $1::uuid \
              AND status <> 'cancelled' \
              AND deleted_at IS NULL) \
               AS passengers_total, \
           (SELECT count(*) FROM transport_passengers \
            WHERE center_id = $1::uuid \
              AND status = 'boarded' \
              AND deleted_at IS NULL) \
               AS passengers_boarded, \
           (SELECT count(*) FROM boarding_records \
            WHERE center_id = $1::uuid \
              AND service_date = \
                  (now() AT TIME ZONE \
                      'Asia/Ho_Chi_Minh')::date \
              AND status <> 'cancelled' \
              AND deleted_at IS NULL) \
               AS boarding_today, \
           (SELECT count(*) FROM boarding_records \
            WHERE center_id = $1::uuid \
              AND service_date = \
                  (now() AT TIME ZONE \
                      'Asia/Ho_Chi_Minh')::date \
              AND status = 'present' \
              AND deleted_at IS NULL) \
               AS boarding_present, \
           (SELECT count(*) FROM medical_records \
            WHERE center_id = $1::uuid \
              AND status = 'open' \
              AND deleted_at IS NULL) AS medical_open, \
           (SELECT count(*) FROM medical_records \
            WHERE center_id = $1::uuid \
              AND status = 'monitoring' \
              AND deleted_at IS NULL) \
               AS medical_monitoring, \
           (SELECT count(*) FROM medical_records \
            WHERE center_id = $1::uuid \
              AND status = 'referred' \
              AND deleted_at IS NULL) \
               AS medical_referred, \
           (SELECT count(*) FROM medical_records \
            WHERE center_id = $1::uuid \
              AND status <> 'resolved' \
              AND severity IN ('high', 'critical') \
              AND deleted_at IS NULL) \
               AS medical_severe_open, \
           (SELECT max(created_at)::text FROM ( \
                SELECT created_at FROM transport_routes \
                WHERE center_id = $1::uuid \
                  AND deleted_at IS NULL \
                UNION ALL \
                SELECT created_at FROM boarding_records \
                WHERE center_id = $1::uuid \
                  AND deleted_at IS NULL \
                UNION ALL \
                SELECT created_at FROM medical_records \
                WHERE center_id = $1::uuid \
                  AND deleted_at IS NULL) latest) \
               AS latest_record_at",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        routes_total: row.try_get("routes_total")?,
        routes_active: row.try_get("routes_active")?,
        routes_suspended: row.try_get("routes_suspended")?,
        passengers_total: row.try_get("passengers_total")?,
        passengers_boarded: row.try_get("passengers_boarded")?,
        boarding_today: row.try_get("boarding_today")?,
        boarding_present: row.try_get("boarding_present")?,
        medical_open: row.try_get("medical_open")?,
        medical_monitoring: row.try_get("medical_monitoring")?,
        medical_referred: row.try_get("medical_referred")?,
        medical_severe_open: row.try_get("medical_severe_open")?,
        latest_record_at: row.try_get("latest_record_at")?,
    })
}

/// Audit one write inside its transaction. Metadata
/// is direction/type/severity/status/counts only --
/// never names, phone numbers, dietary notes or
/// medical text.
pub async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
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
