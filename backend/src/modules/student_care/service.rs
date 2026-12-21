//! Service layer for student care services
//! (phase 9, feature 77): validation, the route,
//! passenger, boarding and medical lifecycles,
//! seat capacity, duplicate guards and the
//! transactions that keep each write together
//! with its audit row. Handlers authenticate and
//! check the permission; this layer re-checks the
//! matrix role from the caller's roles, so a
//! custom role holding a permission alone reaches
//! nothing.
//!
//! Assumptions pending the owner's word: route
//! directions pickup/dropoff/round_trip, capacity
//! 1-100 seats (default 16), at most 100
//! passengers on creation, route lifecycle draft
//! -> active <-> suspended -> archived, passenger
//! outcomes only while the route is active and
//! reset to registered for the next run (no
//! per-day trip entity yet), cancelled passengers
//! free their seat, soft-delete only a
//! draft/suspended/archived route, boarding meal
//! types lunch/snack/lunch_and_snack/none with a
//! nap flag, one live boarding record per student
//! per day, boarding lifecycle registered ->
//! present -> completed or registered ->
//! absent/cancelled, soft-delete only a
//! registered/cancelled boarding record, medical
//! record types and severities in the migration,
//! medical lifecycle open -> monitoring/referred
//! -> resolved with resolved terminal and kept as
//! history, students identified by free-text name
//! plus optional code, and the roles in the
//! migration. This slice tracks no vehicle,
//! charges no fee, sends nothing and stores no
//! medical file.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::student_care::repository::{
    self, BoardingFields, BoardingFilter, BoardingRow, MedicalFields, MedicalFilter, MedicalRow,
    PassengerFields, PassengerRow, RouteFields, RouteFilter, RouteRow, SummaryRow,
};

pub const DIRECTIONS: [&str; 3] = ["pickup", "dropoff", "round_trip"];
pub const ROUTE_STATUSES: [&str; 4] = ["draft", "active", "suspended", "archived"];
pub const PASSENGER_STATUSES: [&str; 5] =
    ["registered", "boarded", "dropped", "absent", "cancelled"];
pub const MEAL_TYPES: [&str; 4] = ["lunch", "snack", "lunch_and_snack", "none"];
pub const BOARDING_STATUSES: [&str; 5] =
    ["registered", "present", "absent", "completed", "cancelled"];
pub const MEDICAL_TYPES: [&str; 6] = [
    "health_check",
    "vaccination",
    "medication",
    "illness",
    "injury",
    "other",
];
pub const SEVERITIES: [&str; 4] = ["low", "medium", "high", "critical"];
pub const MEDICAL_STATUSES: [&str; 4] = ["open", "monitoring", "referred", "resolved"];

/// Roles that may read and manage care registers;
/// daily care operations sit with the
/// coordinator's office.
const OPERATOR_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

/// Authenticated caller with matrix roles, built by
/// the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn is_operator(&self) -> bool {
        self.roles
            .iter()
            .any(|role| OPERATOR_ROLES.contains(&role.as_str()))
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

fn route_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "TRANSPORT_ROUTE_NOT_FOUND",
        "The requested transport route does not exist.",
    )
}

fn passenger_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "TRANSPORT_PASSENGER_NOT_FOUND",
        "The requested passenger does not exist on this route.",
    )
}

fn boarding_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "BOARDING_RECORD_NOT_FOUND",
        "The requested boarding record does not exist.",
    )
}

fn medical_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "MEDICAL_RECORD_NOT_FOUND",
        "The requested medical record does not exist.",
    )
}

fn invalid_transition(code: &'static str, message: &'static str, status: &str) -> ApiError {
    let mut error = ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, code, message);
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn route_invalid_transition(status: &str) -> ApiError {
    invalid_transition(
        "TRANSPORT_ROUTE_INVALID_TRANSITION",
        "The transport route is not in a status that allows this action.",
        status,
    )
}

fn boarding_invalid_transition(status: &str) -> ApiError {
    invalid_transition(
        "BOARDING_RECORD_INVALID_TRANSITION",
        "The boarding record is not in a status that allows this action.",
        status,
    )
}

fn medical_invalid_transition(status: &str) -> ApiError {
    invalid_transition(
        "MEDICAL_RECORD_INVALID_TRANSITION",
        "The medical record is not in a status that allows this action.",
        status,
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

/// Whether `action` may run from route `status`:
/// activate a draft or suspended route, suspend an
/// active one, archive a draft or suspended one,
/// delete a route that is not running, add a
/// passenger before archiving, and record a
/// passenger outcome only while active.
pub fn route_transition_allowed(action: &str, status: &str) -> bool {
    match action {
        "activate" => matches!(status, "draft" | "suspended"),
        "suspend" => status == "active",
        "archive" => matches!(status, "draft" | "suspended"),
        "delete" => matches!(status, "draft" | "suspended" | "archived"),
        "add_passenger" => matches!(status, "draft" | "active"),
        "passenger_status" => status == "active",
        _ => false,
    }
}

/// Boarding lifecycle: registered -> present ->
/// completed, or registered -> absent/cancelled.
/// Absent, completed and cancelled are terminal.
pub fn boarding_transition_allowed(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("registered", "present" | "absent" | "cancelled") | ("present", "completed")
    )
}

/// Medical lifecycle: open -> monitoring, referred
/// or resolved; monitoring -> referred or
/// resolved; referred -> monitoring or resolved.
/// Resolved is terminal and kept as history.
pub fn medical_transition_allowed(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("open", "monitoring" | "referred" | "resolved")
            | ("monitoring", "referred" | "resolved")
            | ("referred", "monitoring" | "resolved")
    )
}

/// Whether one more passenger still fits: every
/// non-cancelled passenger keeps a seat.
pub fn seat_available(seats_taken: i64, capacity: i32) -> bool {
    seats_taken < i64::from(capacity)
}

/// Strict `YYYY-MM-DD` calendar date, leap years
/// included, so the database cast never fails.
pub fn valid_date(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split('-').collect();
    if parts.len() != 3
        || parts[0].len() != 4
        || parts[1].len() != 2
        || parts[2].len() != 2
        || !parts
            .iter()
            .all(|part| part.chars().all(|ch| ch.is_ascii_digit()))
    {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        parts[0].parse::<i32>(),
        parts[1].parse::<u32>(),
        parts[2].parse::<u32>(),
    ) else {
        return false;
    };
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if leap => 29,
        _ => 28,
    };
    day <= days_in_month
}

/// Strict 24-hour `HH:MM` departure time.
pub fn valid_time(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split(':').collect();
    if parts.len() != 2
        || parts.iter().any(|part| part.len() != 2)
        || !parts
            .iter()
            .all(|part| part.chars().all(|ch| ch.is_ascii_digit()))
    {
        return false;
    }
    let (Ok(hour), Ok(minute)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>()) else {
        return false;
    };
    hour < 24 && minute < 60
}

fn clean_required(
    value: &str,
    max_chars: usize,
    message: &'static str,
) -> Result<String, ApiError> {
    let trimmed = value.trim().to_string();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        Err(ApiError::validation(message))
    } else {
        Ok(trimmed)
    }
}

fn clean_optional(
    value: Option<String>,
    max_chars: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.chars().count() > max_chars {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(trimmed))
            }
        }
    }
}

fn clean_choice(
    value: Option<&str>,
    allowed: &[&str],
    default: &str,
    message: &'static str,
) -> Result<String, ApiError> {
    let chosen = value
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or(default)
        .to_string();
    if allowed.contains(&chosen.as_str()) {
        Ok(chosen)
    } else {
        Err(ApiError::validation(message))
    }
}

fn clean_filter<'a>(
    value: Option<&'a str>,
    allowed: &[&str],
    message: &'static str,
) -> Result<Option<&'a str>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) if allowed.contains(&raw) => Ok(Some(raw)),
        Some(_) => Err(ApiError::validation(message)),
    }
}

fn require_operator(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_operator() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

// ---------------------------------------------------------------------
// Transport routes
// ---------------------------------------------------------------------

/// One passenger line of a new route.
pub struct PassengerInput {
    pub student_name: String,
    pub student_code: Option<String>,
    pub pickup_point: String,
    pub guardian_phone: Option<String>,
    pub note: Option<String>,
}

/// Validated route input from the handler DTO.
pub struct RouteInput {
    pub name: String,
    pub direction: Option<String>,
    pub vehicle_plate: Option<String>,
    pub driver_name: Option<String>,
    pub driver_phone: Option<String>,
    pub capacity: Option<i32>,
    pub departure_time: Option<String>,
    pub note: Option<String>,
    pub passengers: Vec<PassengerInput>,
}

#[derive(Debug)]
struct CleanedPassenger {
    student_name: String,
    student_code: Option<String>,
    pickup_point: String,
    guardian_phone: Option<String>,
    note: Option<String>,
}

#[derive(Debug)]
struct CleanedRoute {
    name: String,
    direction: String,
    vehicle_plate: Option<String>,
    driver_name: Option<String>,
    driver_phone: Option<String>,
    capacity: i32,
    departure_time: Option<String>,
    note: Option<String>,
    passengers: Vec<CleanedPassenger>,
}

fn clean_passenger(input: PassengerInput) -> Result<CleanedPassenger, ApiError> {
    Ok(CleanedPassenger {
        student_name: clean_required(
            &input.student_name,
            200,
            "studentName is required and must be at most 200 characters.",
        )?,
        student_code: clean_optional(
            input.student_code,
            100,
            "studentCode must be at most 100 characters.",
        )?,
        pickup_point: clean_required(
            &input.pickup_point,
            300,
            "pickupPoint is required and must be at most 300 characters.",
        )?,
        guardian_phone: clean_optional(
            input.guardian_phone,
            30,
            "guardianPhone must be at most 30 characters.",
        )?,
        note: clean_optional(
            input.note,
            500,
            "passenger note must be at most 500 characters.",
        )?,
    })
}

fn clean_route(input: RouteInput) -> Result<CleanedRoute, ApiError> {
    let capacity = input.capacity.unwrap_or(16);
    if !(1..=100).contains(&capacity) {
        return Err(ApiError::validation("capacity must be between 1 and 100."));
    }
    if input.passengers.len() > 100 {
        return Err(ApiError::validation(
            "passengers must contain at most 100 students.",
        ));
    }
    if input.passengers.len() > usize::try_from(capacity).unwrap_or(100) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "TRANSPORT_ROUTE_FULL",
            "The route roster exceeds the vehicle capacity.",
        ));
    }
    let departure_time = clean_optional(input.departure_time, 5, "departureTime must use HH:MM.")?;
    if let Some(time) = &departure_time {
        if !valid_time(time) {
            return Err(ApiError::validation(
                "departureTime must use HH:MM in 24-hour time.",
            ));
        }
    }
    let mut passengers = Vec::with_capacity(input.passengers.len());
    for passenger in input.passengers {
        let cleaned = clean_passenger(passenger)?;
        if passengers.iter().any(|seen: &CleanedPassenger| {
            seen.student_name
                .eq_ignore_ascii_case(&cleaned.student_name)
                && seen.student_code == cleaned.student_code
        }) {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "TRANSPORT_PASSENGER_ALREADY_REGISTERED",
                "The student already holds a seat on this route.",
            ));
        }
        passengers.push(cleaned);
    }
    Ok(CleanedRoute {
        name: clean_required(
            &input.name,
            200,
            "name is required and must be at most 200 characters.",
        )?,
        direction: clean_choice(
            input.direction.as_deref(),
            &DIRECTIONS,
            "round_trip",
            "direction must be pickup, dropoff or round_trip.",
        )?,
        vehicle_plate: clean_optional(
            input.vehicle_plate,
            30,
            "vehiclePlate must be at most 30 characters.",
        )?,
        driver_name: clean_optional(
            input.driver_name,
            200,
            "driverName must be at most 200 characters.",
        )?,
        driver_phone: clean_optional(
            input.driver_phone,
            30,
            "driverPhone must be at most 30 characters.",
        )?,
        capacity,
        departure_time,
        note: clean_optional(input.note, 1000, "note must be at most 1000 characters.")?,
        passengers,
    })
}

/// Route list query, already split by the handler.
pub struct RouteListQuery<'a> {
    pub status: Option<&'a str>,
    pub direction: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_routes(
    pool: &PgPool,
    caller: &Caller,
    query: RouteListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RouteRow>, i64), ApiError> {
    require_operator(caller)?;
    let status = clean_filter(
        query.status,
        &ROUTE_STATUSES,
        "status must be draft, active, suspended or archived.",
    )?;
    let direction = clean_filter(
        query.direction,
        &DIRECTIONS,
        "direction must be pickup, dropoff or round_trip.",
    )?;
    let search = query.search.map(str::trim).filter(|raw| !raw.is_empty());
    repository::list_routes(
        pool,
        &caller.center_id,
        &RouteFilter {
            status,
            direction,
            search,
        },
        limit,
        offset,
    )
    .await
}

async fn fetch_route_or_404(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
) -> Result<RouteRow, ApiError> {
    require_operator(caller)?;
    if !valid_uuid(route_id) {
        return Err(route_not_found());
    }
    repository::fetch_route(pool, &caller.center_id, route_id)
        .await?
        .ok_or_else(route_not_found)
}

/// One route with its passenger roster, in pickup
/// order.
pub async fn get_route(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
) -> Result<(RouteRow, Vec<PassengerRow>), ApiError> {
    let route = fetch_route_or_404(pool, caller, route_id).await?;
    let passengers = repository::list_passengers(pool, &caller.center_id, route_id).await?;
    Ok((route, passengers))
}

/// Creates a draft route with its passenger roster.
pub async fn create_route(
    pool: &PgPool,
    caller: &Caller,
    input: RouteInput,
) -> Result<(RouteRow, Vec<PassengerRow>), ApiError> {
    require_operator(caller)?;
    let cleaned = clean_route(input)?;
    let passenger_count = i64::try_from(cleaned.passengers.len()).unwrap_or(100);

    let mut tx = pool.begin().await?;
    let route_id = repository::insert_route(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &RouteFields {
            name: &cleaned.name,
            direction: &cleaned.direction,
            vehicle_plate: cleaned.vehicle_plate.as_deref(),
            driver_name: cleaned.driver_name.as_deref(),
            driver_phone: cleaned.driver_phone.as_deref(),
            capacity: cleaned.capacity,
            departure_time: cleaned.departure_time.as_deref(),
            note: cleaned.note.as_deref(),
        },
    )
    .await?;
    for (index, passenger) in cleaned.passengers.iter().enumerate() {
        repository::insert_passenger(
            &mut tx,
            &caller.center_id,
            &route_id,
            &caller.user_id,
            &PassengerFields {
                sequence: i32::try_from(index + 1).unwrap_or(100),
                student_name: &passenger.student_name,
                student_code: passenger.student_code.as_deref(),
                pickup_point: &passenger.pickup_point,
                guardian_phone: passenger.guardian_phone.as_deref(),
                note: passenger.note.as_deref(),
            },
        )
        .await?;
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "transport.route_created",
        "transport_route",
        &route_id,
        serde_json::json!({
            "direction": cleaned.direction,
            "capacity": cleaned.capacity,
            "passengerCount": passenger_count,
        }),
    )
    .await?;
    tx.commit().await?;
    get_route(pool, caller, &route_id).await
}

/// Locks the route for an operator write; another
/// center's route reads as missing.
async fn lock_route(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    route_id: &str,
) -> Result<repository::LockedRoute, ApiError> {
    if !valid_uuid(route_id) {
        return Err(route_not_found());
    }
    repository::lock_route(tx, &caller.center_id, route_id)
        .await?
        .ok_or_else(route_not_found)
}

/// Shared lifecycle step: activate, suspend or
/// archive.
async fn route_transition(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
    action: &str,
    next_status: &str,
    audit_action: &str,
) -> Result<(RouteRow, Vec<PassengerRow>), ApiError> {
    require_operator(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_route(&mut tx, caller, route_id).await?;
    if !route_transition_allowed(action, &locked.status) {
        return Err(route_invalid_transition(&locked.status));
    }
    repository::set_route_status(
        &mut tx,
        &caller.center_id,
        route_id,
        &caller.user_id,
        next_status,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        audit_action,
        "transport_route",
        route_id,
        serde_json::json!({
            "direction": locked.direction,
            "fromStatus": locked.status,
            "status": next_status,
        }),
    )
    .await?;
    tx.commit().await?;
    get_route(pool, caller, route_id).await
}

pub async fn activate_route(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
) -> Result<(RouteRow, Vec<PassengerRow>), ApiError> {
    route_transition(
        pool,
        caller,
        route_id,
        "activate",
        "active",
        "transport.route_activated",
    )
    .await
}

pub async fn suspend_route(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
) -> Result<(RouteRow, Vec<PassengerRow>), ApiError> {
    route_transition(
        pool,
        caller,
        route_id,
        "suspend",
        "suspended",
        "transport.route_suspended",
    )
    .await
}

pub async fn archive_route(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
) -> Result<(RouteRow, Vec<PassengerRow>), ApiError> {
    route_transition(
        pool,
        caller,
        route_id,
        "archive",
        "archived",
        "transport.route_archived",
    )
    .await
}

/// Adds one passenger to a draft or active route,
/// guarding duplicate seats and vehicle capacity
/// under the route row lock.
pub async fn add_passenger(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
    input: PassengerInput,
) -> Result<(RouteRow, Vec<PassengerRow>), ApiError> {
    require_operator(caller)?;
    let cleaned = clean_passenger(input)?;
    let mut tx = pool.begin().await?;
    let locked = lock_route(&mut tx, caller, route_id).await?;
    if !route_transition_allowed("add_passenger", &locked.status) {
        return Err(route_invalid_transition(&locked.status));
    }
    if repository::passenger_exists(
        &mut tx,
        &caller.center_id,
        route_id,
        &cleaned.student_name,
        cleaned.student_code.as_deref(),
    )
    .await?
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TRANSPORT_PASSENGER_ALREADY_REGISTERED",
            "The student already holds a seat on this route.",
        ));
    }
    let taken = repository::seats_taken(&mut tx, &caller.center_id, route_id).await?;
    if !seat_available(taken, locked.capacity) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "TRANSPORT_ROUTE_FULL",
            "The route roster exceeds the vehicle capacity.",
        ));
    }
    let sequence = repository::next_sequence(&mut tx, &caller.center_id, route_id).await?;
    if sequence > 200 {
        return Err(ApiError::validation(
            "passengers must contain at most 200 roster lines.",
        ));
    }
    repository::insert_passenger(
        &mut tx,
        &caller.center_id,
        route_id,
        &caller.user_id,
        &PassengerFields {
            sequence,
            student_name: &cleaned.student_name,
            student_code: cleaned.student_code.as_deref(),
            pickup_point: &cleaned.pickup_point,
            guardian_phone: cleaned.guardian_phone.as_deref(),
            note: cleaned.note.as_deref(),
        },
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "transport.passenger_added",
        "transport_route",
        route_id,
        serde_json::json!({
            "direction": locked.direction,
            "capacity": locked.capacity,
            "passengerCount": taken + 1,
        }),
    )
    .await?;
    tx.commit().await?;
    get_route(pool, caller, route_id).await
}

/// Records one passenger outcome while its route
/// is active.
pub async fn set_passenger_status(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
    passenger_id: &str,
    status: &str,
) -> Result<(RouteRow, Vec<PassengerRow>), ApiError> {
    require_operator(caller)?;
    if !PASSENGER_STATUSES.contains(&status) {
        return Err(ApiError::validation(
            "status must be registered, boarded, dropped, absent or cancelled.",
        ));
    }
    if !valid_uuid(passenger_id) {
        return Err(passenger_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = lock_route(&mut tx, caller, route_id).await?;
    if !route_transition_allowed("passenger_status", &locked.status) {
        return Err(route_invalid_transition(&locked.status));
    }
    let updated = repository::set_passenger_status(
        &mut tx,
        &caller.center_id,
        route_id,
        passenger_id,
        &caller.user_id,
        status,
    )
    .await?;
    if !updated {
        return Err(passenger_not_found());
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "transport.passenger_status_recorded",
        "transport_route",
        route_id,
        serde_json::json!({
            "direction": locked.direction,
            "passengerStatus": status,
        }),
    )
    .await?;
    tx.commit().await?;
    get_route(pool, caller, route_id).await
}

/// Only a route that is not running may be
/// removed, together with its roster.
pub async fn delete_route(pool: &PgPool, caller: &Caller, route_id: &str) -> Result<(), ApiError> {
    require_operator(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_route(&mut tx, caller, route_id).await?;
    if !route_transition_allowed("delete", &locked.status) {
        return Err(route_invalid_transition(&locked.status));
    }
    repository::soft_delete_route(&mut tx, &caller.center_id, route_id, &caller.user_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "transport.route_deleted",
        "transport_route",
        route_id,
        serde_json::json!({
            "direction": locked.direction,
            "status": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Boarding records
// ---------------------------------------------------------------------

/// Validated boarding input from the handler DTO.
pub struct BoardingInput {
    pub student_name: String,
    pub student_code: Option<String>,
    pub service_date: String,
    pub meal_type: Option<String>,
    pub nap: Option<bool>,
    pub dietary_note: Option<String>,
    pub note: Option<String>,
}

struct CleanedBoarding {
    student_name: String,
    student_code: Option<String>,
    service_date: String,
    meal_type: String,
    nap: bool,
    dietary_note: Option<String>,
    note: Option<String>,
}

fn clean_boarding(input: BoardingInput) -> Result<CleanedBoarding, ApiError> {
    let service_date = input.service_date.trim().to_string();
    if !valid_date(&service_date) {
        return Err(ApiError::validation(
            "serviceDate must be a valid YYYY-MM-DD date.",
        ));
    }
    Ok(CleanedBoarding {
        student_name: clean_required(
            &input.student_name,
            200,
            "studentName is required and must be at most 200 characters.",
        )?,
        student_code: clean_optional(
            input.student_code,
            100,
            "studentCode must be at most 100 characters.",
        )?,
        service_date,
        meal_type: clean_choice(
            input.meal_type.as_deref(),
            &MEAL_TYPES,
            "lunch",
            "mealType must be lunch, snack, lunch_and_snack or none.",
        )?,
        nap: input.nap.unwrap_or(true),
        dietary_note: clean_optional(
            input.dietary_note,
            500,
            "dietaryNote must be at most 500 characters.",
        )?,
        note: clean_optional(input.note, 500, "note must be at most 500 characters.")?,
    })
}

/// Boarding list query, already split by the
/// handler.
pub struct BoardingListQuery<'a> {
    pub status: Option<&'a str>,
    pub service_date: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_boarding(
    pool: &PgPool,
    caller: &Caller,
    query: BoardingListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<BoardingRow>, i64), ApiError> {
    require_operator(caller)?;
    let status = clean_filter(
        query.status,
        &BOARDING_STATUSES,
        "status must be registered, present, absent, completed or cancelled.",
    )?;
    let service_date = match query.service_date {
        None => None,
        Some(raw) if valid_date(raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "serviceDate must be a valid YYYY-MM-DD date.",
            ));
        }
    };
    let search = query.search.map(str::trim).filter(|raw| !raw.is_empty());
    repository::list_boarding(
        pool,
        &caller.center_id,
        &BoardingFilter {
            status,
            service_date,
            search,
        },
        limit,
        offset,
    )
    .await
}

async fn fetch_boarding_or_404(
    pool: &PgPool,
    caller: &Caller,
    record_id: &str,
) -> Result<BoardingRow, ApiError> {
    require_operator(caller)?;
    if !valid_uuid(record_id) {
        return Err(boarding_not_found());
    }
    repository::fetch_boarding(pool, &caller.center_id, record_id)
        .await?
        .ok_or_else(boarding_not_found)
}

/// Creates one boarding record, guarding the
/// one-live-record-per-student-per-day rule.
pub async fn create_boarding(
    pool: &PgPool,
    caller: &Caller,
    input: BoardingInput,
) -> Result<BoardingRow, ApiError> {
    require_operator(caller)?;
    let cleaned = clean_boarding(input)?;
    let fields = BoardingFields {
        student_name: &cleaned.student_name,
        student_code: cleaned.student_code.as_deref(),
        service_date: &cleaned.service_date,
        meal_type: &cleaned.meal_type,
        nap: cleaned.nap,
        dietary_note: cleaned.dietary_note.as_deref(),
        note: cleaned.note.as_deref(),
    };
    let mut tx = pool.begin().await?;
    if repository::boarding_exists(&mut tx, &caller.center_id, &fields).await? {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "BOARDING_RECORD_ALREADY_EXISTS",
            "The student already has a boarding record that day.",
        ));
    }
    let record_id =
        repository::insert_boarding(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "boarding.record_created",
        "boarding_record",
        &record_id,
        serde_json::json!({
            "mealType": cleaned.meal_type,
            "nap": cleaned.nap,
            "serviceDate": cleaned.service_date,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_boarding_or_404(pool, caller, &record_id).await
}

/// Moves one boarding record along its lifecycle.
pub async fn set_boarding_status(
    pool: &PgPool,
    caller: &Caller,
    record_id: &str,
    status: &str,
) -> Result<BoardingRow, ApiError> {
    require_operator(caller)?;
    if !BOARDING_STATUSES.contains(&status) {
        return Err(ApiError::validation(
            "status must be registered, present, absent, completed or cancelled.",
        ));
    }
    if !valid_uuid(record_id) {
        return Err(boarding_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_boarding(&mut tx, &caller.center_id, record_id)
        .await?
        .ok_or_else(boarding_not_found)?;
    if !boarding_transition_allowed(&locked.status, status) {
        return Err(boarding_invalid_transition(&locked.status));
    }
    repository::set_boarding_status(
        &mut tx,
        &caller.center_id,
        record_id,
        &caller.user_id,
        status,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "boarding.record_status_recorded",
        "boarding_record",
        record_id,
        serde_json::json!({
            "mealType": locked.meal_type,
            "fromStatus": locked.status,
            "status": status,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_boarding_or_404(pool, caller, record_id).await
}

/// Only a registered or cancelled boarding record
/// may be removed; attended days stay as history.
pub async fn delete_boarding(
    pool: &PgPool,
    caller: &Caller,
    record_id: &str,
) -> Result<BoardingRow, ApiError> {
    let existing = fetch_boarding_or_404(pool, caller, record_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_boarding(&mut tx, &caller.center_id, record_id)
        .await?
        .ok_or_else(boarding_not_found)?;
    if !matches!(locked.status.as_str(), "registered" | "cancelled") {
        return Err(boarding_invalid_transition(&locked.status));
    }
    repository::soft_delete_boarding(&mut tx, &caller.center_id, record_id, &caller.user_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "boarding.record_deleted",
        "boarding_record",
        record_id,
        serde_json::json!({
            "mealType": locked.meal_type,
            "status": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(existing)
}

// ---------------------------------------------------------------------
// Medical records
// ---------------------------------------------------------------------

/// Validated medical input from the handler DTO.
pub struct MedicalInput {
    pub student_name: String,
    pub student_code: Option<String>,
    pub record_type: String,
    pub severity: Option<String>,
    pub occurred_on: String,
    pub summary: String,
    pub action_taken: Option<String>,
    pub guardian_notified: Option<bool>,
    pub follow_up_date: Option<String>,
}

struct CleanedMedical {
    student_name: String,
    student_code: Option<String>,
    record_type: String,
    severity: String,
    occurred_on: String,
    summary: String,
    action_taken: Option<String>,
    guardian_notified: bool,
    follow_up_date: Option<String>,
}

fn clean_medical(input: MedicalInput) -> Result<CleanedMedical, ApiError> {
    let record_type = input.record_type.trim().to_string();
    if !MEDICAL_TYPES.contains(&record_type.as_str()) {
        return Err(ApiError::validation(
            "recordType must be health_check, vaccination, medication, illness, injury or other.",
        ));
    }
    let occurred_on = input.occurred_on.trim().to_string();
    if !valid_date(&occurred_on) {
        return Err(ApiError::validation(
            "occurredOn must be a valid YYYY-MM-DD date.",
        ));
    }
    let follow_up_date = clean_optional(
        input.follow_up_date,
        10,
        "followUpDate must be a valid YYYY-MM-DD date.",
    )?;
    if let Some(date) = &follow_up_date {
        if !valid_date(date) || date.as_str() < occurred_on.as_str() {
            return Err(ApiError::validation(
                "followUpDate must be a valid YYYY-MM-DD date on or after occurredOn.",
            ));
        }
    }
    Ok(CleanedMedical {
        student_name: clean_required(
            &input.student_name,
            200,
            "studentName is required and must be at most 200 characters.",
        )?,
        student_code: clean_optional(
            input.student_code,
            100,
            "studentCode must be at most 100 characters.",
        )?,
        record_type,
        severity: clean_choice(
            input.severity.as_deref(),
            &SEVERITIES,
            "low",
            "severity must be low, medium, high or critical.",
        )?,
        occurred_on,
        summary: clean_required(
            &input.summary,
            2000,
            "summary is required and must be at most 2000 characters.",
        )?,
        action_taken: clean_optional(
            input.action_taken,
            2000,
            "actionTaken must be at most 2000 characters.",
        )?,
        guardian_notified: input.guardian_notified.unwrap_or(false),
        follow_up_date,
    })
}

/// Medical list query, already split by the
/// handler.
pub struct MedicalListQuery<'a> {
    pub status: Option<&'a str>,
    pub record_type: Option<&'a str>,
    pub severity: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_medical(
    pool: &PgPool,
    caller: &Caller,
    query: MedicalListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MedicalRow>, i64), ApiError> {
    require_operator(caller)?;
    let status = clean_filter(
        query.status,
        &MEDICAL_STATUSES,
        "status must be open, monitoring, referred or resolved.",
    )?;
    let record_type = clean_filter(
        query.record_type,
        &MEDICAL_TYPES,
        "recordType must be health_check, vaccination, medication, illness, injury or other.",
    )?;
    let severity = clean_filter(
        query.severity,
        &SEVERITIES,
        "severity must be low, medium, high or critical.",
    )?;
    let search = query.search.map(str::trim).filter(|raw| !raw.is_empty());
    repository::list_medical(
        pool,
        &caller.center_id,
        &MedicalFilter {
            status,
            record_type,
            severity,
            search,
        },
        limit,
        offset,
    )
    .await
}

async fn fetch_medical_or_404(
    pool: &PgPool,
    caller: &Caller,
    record_id: &str,
) -> Result<MedicalRow, ApiError> {
    require_operator(caller)?;
    if !valid_uuid(record_id) {
        return Err(medical_not_found());
    }
    repository::fetch_medical(pool, &caller.center_id, record_id)
        .await?
        .ok_or_else(medical_not_found)
}

/// Creates one open medical record.
pub async fn create_medical(
    pool: &PgPool,
    caller: &Caller,
    input: MedicalInput,
) -> Result<MedicalRow, ApiError> {
    require_operator(caller)?;
    let cleaned = clean_medical(input)?;
    let mut tx = pool.begin().await?;
    let record_id = repository::insert_medical(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &MedicalFields {
            student_name: &cleaned.student_name,
            student_code: cleaned.student_code.as_deref(),
            record_type: &cleaned.record_type,
            severity: &cleaned.severity,
            occurred_on: &cleaned.occurred_on,
            summary: &cleaned.summary,
            action_taken: cleaned.action_taken.as_deref(),
            guardian_notified: cleaned.guardian_notified,
            follow_up_date: cleaned.follow_up_date.as_deref(),
        },
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "medical.record_created",
        "medical_record",
        &record_id,
        serde_json::json!({
            "recordType": cleaned.record_type,
            "severity": cleaned.severity,
            "guardianNotified": cleaned.guardian_notified,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_medical_or_404(pool, caller, &record_id).await
}

/// Moves one medical record along its lifecycle;
/// resolved is terminal and kept as history.
pub async fn set_medical_status(
    pool: &PgPool,
    caller: &Caller,
    record_id: &str,
    status: &str,
) -> Result<MedicalRow, ApiError> {
    require_operator(caller)?;
    if !MEDICAL_STATUSES.contains(&status) {
        return Err(ApiError::validation(
            "status must be open, monitoring, referred or resolved.",
        ));
    }
    if !valid_uuid(record_id) {
        return Err(medical_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_medical(&mut tx, &caller.center_id, record_id)
        .await?
        .ok_or_else(medical_not_found)?;
    if !medical_transition_allowed(&locked.status, status) {
        return Err(medical_invalid_transition(&locked.status));
    }
    repository::set_medical_status(
        &mut tx,
        &caller.center_id,
        record_id,
        &caller.user_id,
        status,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "medical.record_status_recorded",
        "medical_record",
        record_id,
        serde_json::json!({
            "recordType": locked.record_type,
            "severity": locked.severity,
            "fromStatus": locked.status,
            "status": status,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_medical_or_404(pool, caller, record_id).await
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_operator(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passenger(name: &str) -> PassengerInput {
        PassengerInput {
            student_name: name.to_string(),
            student_code: None,
            pickup_point: "Gate 1".to_string(),
            guardian_phone: None,
            note: None,
        }
    }

    fn route_input(passengers: Vec<PassengerInput>) -> RouteInput {
        RouteInput {
            name: "Route A".to_string(),
            direction: None,
            vehicle_plate: None,
            driver_name: None,
            driver_phone: None,
            capacity: Some(2),
            departure_time: Some("06:30".to_string()),
            note: None,
            passengers,
        }
    }

    #[test]
    fn lifecycle_rules_hold() {
        assert!(route_transition_allowed("activate", "draft"));
        assert!(route_transition_allowed("activate", "suspended"));
        assert!(!route_transition_allowed("activate", "active"));
        assert!(route_transition_allowed("suspend", "active"));
        assert!(!route_transition_allowed("suspend", "draft"));
        assert!(route_transition_allowed("archive", "suspended"));
        assert!(!route_transition_allowed("archive", "active"));
        assert!(route_transition_allowed("delete", "archived"));
        assert!(!route_transition_allowed("delete", "active"));
        assert!(route_transition_allowed("add_passenger", "draft"));
        assert!(!route_transition_allowed("add_passenger", "archived"));
        assert!(route_transition_allowed("passenger_status", "active"));
        assert!(!route_transition_allowed("passenger_status", "draft"));

        assert!(boarding_transition_allowed("registered", "present"));
        assert!(boarding_transition_allowed("present", "completed"));
        assert!(boarding_transition_allowed("registered", "absent"));
        assert!(!boarding_transition_allowed("present", "absent"));
        assert!(!boarding_transition_allowed("completed", "present"));
        assert!(!boarding_transition_allowed("absent", "present"));

        assert!(medical_transition_allowed("open", "monitoring"));
        assert!(medical_transition_allowed("monitoring", "referred"));
        assert!(medical_transition_allowed("referred", "resolved"));
        assert!(!medical_transition_allowed("resolved", "open"));
        assert!(!medical_transition_allowed("monitoring", "open"));

        assert!(seat_available(1, 2));
        assert!(!seat_available(2, 2));
    }

    #[test]
    fn date_and_time_rules_hold() {
        assert!(valid_date("2026-12-21"));
        assert!(valid_date("2024-02-29"));
        assert!(!valid_date("2026-02-29"));
        assert!(!valid_date("2026-13-01"));
        assert!(!valid_date("21/12/2026"));
        assert!(valid_time("06:30"));
        assert!(valid_time("23:59"));
        assert!(!valid_time("24:00"));
        assert!(!valid_time("6:30"));
    }

    #[test]
    fn route_validation_rules_hold() {
        let cleaned = clean_route(route_input(vec![passenger("An"), passenger("Binh")]))
            .expect("defaults apply");
        assert_eq!(cleaned.direction, "round_trip");
        assert_eq!(cleaned.capacity, 2);
        assert_eq!(cleaned.passengers.len(), 2);

        // Three passengers over a two-seat vehicle.
        let full = clean_route(route_input(vec![
            passenger("An"),
            passenger("Binh"),
            passenger("Chi"),
        ]))
        .expect_err("roster over capacity");
        assert_eq!(full.code, "TRANSPORT_ROUTE_FULL");

        let duplicate = clean_route(route_input(vec![passenger("An"), passenger("an")]))
            .expect_err("duplicate student");
        assert_eq!(duplicate.code, "TRANSPORT_PASSENGER_ALREADY_REGISTERED");

        let mut bad_time = route_input(vec![]);
        bad_time.departure_time = Some("25:00".to_string());
        assert!(clean_route(bad_time).is_err());
    }

    #[test]
    fn boarding_and_medical_validation_rules_hold() {
        let boarding = clean_boarding(BoardingInput {
            student_name: "An".to_string(),
            student_code: None,
            service_date: "2026-12-21".to_string(),
            meal_type: None,
            nap: None,
            dietary_note: None,
            note: None,
        })
        .expect("boarding defaults");
        assert_eq!(boarding.meal_type, "lunch");
        assert!(boarding.nap);

        let bad_date = clean_boarding(BoardingInput {
            student_name: "An".to_string(),
            student_code: None,
            service_date: "2026-02-30".to_string(),
            meal_type: None,
            nap: None,
            dietary_note: None,
            note: None,
        });
        assert!(bad_date.is_err());

        let medical = clean_medical(MedicalInput {
            student_name: "An".to_string(),
            student_code: None,
            record_type: "illness".to_string(),
            severity: None,
            occurred_on: "2026-12-21".to_string(),
            summary: "Fever".to_string(),
            action_taken: None,
            guardian_notified: None,
            follow_up_date: Some("2026-12-20".to_string()),
        });
        assert!(medical.is_err(), "follow-up before occurrence");
    }
}

/// Database-backed scenario tests. They are ignored
/// in the plain unit run and executed by the CI
/// `Integration (real PostgreSQL)` job against its
/// ephemeral database (`DATABASE_URL`), where startup
/// has already applied every migration. Each test
/// seeds its own center so tests stay parallel-safe.
#[cfg(test)]
mod integration_tests {
    use super::*;

    #[expect(
        clippy::struct_field_names,
        reason = "every fixture field is the id of the seeded row it names"
    )]
    struct Fixture {
        center_id: String,
        coordinator_id: String,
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
        let slug = format!("care-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Care Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [("coordinator", "CLASS_COORDINATOR"), ("teacher", "TEACHER")] {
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
        Fixture {
            center_id,
            coordinator_id: user_ids[0].clone(),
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

    fn passenger(name: &str) -> PassengerInput {
        PassengerInput {
            student_name: name.to_string(),
            student_code: None,
            pickup_point: "Gate 1".to_string(),
            guardian_phone: None,
            note: None,
        }
    }

    fn route_input() -> RouteInput {
        RouteInput {
            name: "Morning route A".to_string(),
            direction: Some("pickup".to_string()),
            vehicle_plate: Some("51B-12345".to_string()),
            driver_name: Some("Driver One".to_string()),
            driver_phone: None,
            capacity: Some(2),
            departure_time: Some("06:30".to_string()),
            note: None,
            passengers: vec![passenger("Student One"), passenger("Student Two")],
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn route_lifecycle_capacity_and_outcomes() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");
        let teacher = caller(&fixture, &fixture.teacher_id, "TEACHER");

        // A teacher is outside the operator matrix.
        let denied = create_route(&pool, &teacher, route_input())
            .await
            .expect_err("teacher cannot create a route");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let (route, passengers) = create_route(&pool, &coordinator, route_input())
            .await
            .expect("coordinator creates route");
        assert_eq!(route.status, "draft");
        assert_eq!(route.passenger_count, 2);
        assert_eq!(passengers.len(), 2);

        // Outcomes wait for activation, and a full
        // vehicle takes no third passenger.
        let early =
            set_passenger_status(&pool, &coordinator, &route.id, &passengers[0].id, "boarded")
                .await
                .expect_err("draft route takes no outcome");
        assert_eq!(early.code, "TRANSPORT_ROUTE_INVALID_TRANSITION");
        let full = add_passenger(&pool, &coordinator, &route.id, passenger("Student Three"))
            .await
            .expect_err("two seats, two passengers");
        assert_eq!(full.code, "TRANSPORT_ROUTE_FULL");

        let (active, _) = activate_route(&pool, &coordinator, &route.id)
            .await
            .expect("activate route");
        assert_eq!(active.status, "active");
        assert!(active.activated_at.is_some());
        let locked_delete = delete_route(&pool, &coordinator, &route.id)
            .await
            .expect_err("active route cannot be deleted");
        assert_eq!(locked_delete.code, "TRANSPORT_ROUTE_INVALID_TRANSITION");

        let (_, passengers) =
            set_passenger_status(&pool, &coordinator, &route.id, &passengers[0].id, "boarded")
                .await
                .expect("record boarding");
        assert_eq!(passengers[0].status, "boarded");
        assert!(passengers[0].boarded_at.is_some());
        let (_, passengers) =
            set_passenger_status(&pool, &coordinator, &route.id, &passengers[0].id, "dropped")
                .await
                .expect("record alighting");
        assert_eq!(passengers[0].status, "dropped");
        assert!(passengers[0].dropped_at.is_some());

        // Cancelling frees the seat for a new student.
        let (_, passengers) = set_passenger_status(
            &pool,
            &coordinator,
            &route.id,
            &passengers[1].id,
            "cancelled",
        )
        .await
        .expect("cancel passenger");
        assert_eq!(passengers[1].status, "cancelled");
        let (route, passengers) =
            add_passenger(&pool, &coordinator, &route.id, passenger("Student Three"))
                .await
                .expect("seat freed by cancellation");
        assert_eq!(route.passenger_count, 2);
        assert_eq!(passengers.len(), 3);
        let duplicate = add_passenger(&pool, &coordinator, &route.id, passenger("student three"))
            .await
            .expect_err("same student twice");
        assert_eq!(duplicate.code, "TRANSPORT_PASSENGER_ALREADY_REGISTERED");

        let (suspended, _) = suspend_route(&pool, &coordinator, &route.id)
            .await
            .expect("suspend route");
        assert_eq!(suspended.status, "suspended");
        let (archived, _) = archive_route(&pool, &coordinator, &route.id)
            .await
            .expect("archive route");
        assert_eq!(archived.status, "archived");
        assert!(archived.archived_at.is_some());

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.routes_total, 1);
        assert_eq!(summary.passengers_total, 2);

        delete_route(&pool, &coordinator, &route.id)
            .await
            .expect("delete archived route");
        let gone = get_route(&pool, &coordinator, &route.id)
            .await
            .expect_err("deleted route reads as missing");
        assert_eq!(gone.code, "TRANSPORT_ROUTE_NOT_FOUND");
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn boarding_and_medical_lifecycles_and_foreign_center() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other_center = seed(&pool).await;
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        let boarding = create_boarding(
            &pool,
            &coordinator,
            BoardingInput {
                student_name: "Student One".to_string(),
                student_code: Some("ST-1".to_string()),
                service_date: "2026-12-21".to_string(),
                meal_type: Some("lunch_and_snack".to_string()),
                nap: Some(true),
                dietary_note: Some("No peanuts".to_string()),
                note: None,
            },
        )
        .await
        .expect("create boarding record");
        assert_eq!(boarding.status, "registered");

        let duplicate = create_boarding(
            &pool,
            &coordinator,
            BoardingInput {
                student_name: "student one".to_string(),
                student_code: Some("ST-1".to_string()),
                service_date: "2026-12-21".to_string(),
                meal_type: None,
                nap: None,
                dietary_note: None,
                note: None,
            },
        )
        .await
        .expect_err("one live record per student per day");
        assert_eq!(duplicate.code, "BOARDING_RECORD_ALREADY_EXISTS");

        let early_complete = set_boarding_status(&pool, &coordinator, &boarding.id, "completed")
            .await
            .expect_err("must check in first");
        assert_eq!(early_complete.code, "BOARDING_RECORD_INVALID_TRANSITION");
        let present = set_boarding_status(&pool, &coordinator, &boarding.id, "present")
            .await
            .expect("check in");
        assert!(present.checked_in_at.is_some());
        let locked_delete = delete_boarding(&pool, &coordinator, &boarding.id)
            .await
            .expect_err("attended day stays as history");
        assert_eq!(locked_delete.code, "BOARDING_RECORD_INVALID_TRANSITION");
        let completed = set_boarding_status(&pool, &coordinator, &boarding.id, "completed")
            .await
            .expect("check out");
        assert_eq!(completed.status, "completed");
        assert!(completed.checked_out_at.is_some());

        let medical = create_medical(
            &pool,
            &coordinator,
            MedicalInput {
                student_name: "Student One".to_string(),
                student_code: Some("ST-1".to_string()),
                record_type: "illness".to_string(),
                severity: Some("high".to_string()),
                occurred_on: "2026-12-21".to_string(),
                summary: "Fever at noon".to_string(),
                action_taken: Some("Rested in the medical room".to_string()),
                guardian_notified: Some(true),
                follow_up_date: Some("2026-12-22".to_string()),
            },
        )
        .await
        .expect("create medical record");
        assert_eq!(medical.status, "open");
        let monitoring = set_medical_status(&pool, &coordinator, &medical.id, "monitoring")
            .await
            .expect("monitor");
        assert_eq!(monitoring.status, "monitoring");
        let resolved = set_medical_status(&pool, &coordinator, &medical.id, "resolved")
            .await
            .expect("resolve");
        assert_eq!(resolved.status, "resolved");
        assert!(resolved.resolved_at.is_some());
        let reopened = set_medical_status(&pool, &coordinator, &medical.id, "open")
            .await
            .expect_err("resolved is terminal");
        assert_eq!(reopened.code, "MEDICAL_RECORD_INVALID_TRANSITION");

        let (records, total) = list_medical(
            &pool,
            &coordinator,
            MedicalListQuery {
                status: Some("resolved"),
                record_type: Some("illness"),
                severity: Some("high"),
                search: Some("Student"),
            },
            20,
            0,
        )
        .await
        .expect("list medical records");
        assert_eq!(total, 1);
        assert_eq!(records[0].id, medical.id);

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.medical_open, 0);
        assert_eq!(summary.medical_severe_open, 0);

        let foreign = Caller {
            user_id: other_center.coordinator_id.clone(),
            center_id: other_center.center_id.clone(),
            roles: vec!["CLASS_COORDINATOR".to_string()],
        };
        let (foreign_records, foreign_total) = list_boarding(
            &pool,
            &foreign,
            BoardingListQuery {
                status: None,
                service_date: None,
                search: None,
            },
            20,
            0,
        )
        .await
        .expect("foreign center lists its own records");
        assert_eq!(foreign_total, 0);
        assert!(foreign_records.is_empty());
        let hidden = set_medical_status(&pool, &foreign, &medical.id, "monitoring")
            .await
            .expect_err("foreign record must read as missing");
        assert_eq!(hidden.code, "MEDICAL_RECORD_NOT_FOUND");
    }
}
