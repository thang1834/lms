//! Service layer for the campus map
//! (feature 76): map points layered on the
//! existing campuses and rooms, routes between
//! points, a deterministic directions lookup
//! over published routes and an external
//! reference link builder. Handlers
//! authenticate and check the permission; this
//! layer re-checks the matrix role from the
//! caller's roles, so a custom role holding a
//! permission alone reaches nothing.
//!
//! Boundary: no paid map API is called, no map
//! tiles are rendered and nobody is tracked in
//! real time. The external link is a plain
//! reference URL built from the stated
//! coordinates or address. The public flag is
//! stored for a future public page; nothing is
//! served publicly by this slice.
//!
//! Assumptions pending the owner's word: the
//! point kinds, the route modes, the
//! draft/published/archived lifecycle, the
//! public flag meaning and the roles.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::campus_map::repository::{
    self, PointFields, PointRow, RouteFields, RouteRow, SummaryRow,
};

pub const POINT_KINDS: [&str; 10] = [
    "entrance",
    "reception",
    "classroom_block",
    "parking",
    "canteen",
    "library",
    "office",
    "sports",
    "medical",
    "other",
];
pub const MAP_STATUSES: [&str; 3] = ["draft", "published", "archived"];
pub const ROUTE_MODES: [&str; 4] = ["walk", "drive", "bus", "bicycle"];

/// Roles that may read the campus map,
/// matching the campuses/rooms read grant.
const READER_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
];
/// Roles that may manage points and routes.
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

fn point_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CAMPUS_MAP_POINT_NOT_FOUND",
        "The requested campus map point does not exist.",
    )
}

fn route_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CAMPUS_ROUTE_NOT_FOUND",
        "The requested campus route does not exist.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "CAMPUS_MAP_INVALID_TRANSITION",
        "The map point or route cannot move to that state from its current state.",
    )
}

fn campus_not_found() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "CAMPUS_MAP_CAMPUS_NOT_FOUND",
        "The linked campus does not exist in this center.",
    )
}

fn room_not_found() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "CAMPUS_MAP_ROOM_NOT_FOUND",
        "The linked room does not exist in this center.",
    )
}

fn room_mismatch() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "CAMPUS_MAP_ROOM_MISMATCH",
        "The linked room belongs to a different campus.",
    )
}

fn code_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "CAMPUS_MAP_CODE_ALREADY_EXISTS",
        "Another map point of this center already uses that code.",
    )
}

fn no_location() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "CAMPUS_MAP_NO_LOCATION",
        "The map point has no external URL, coordinates or address to link to.",
    )
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

/// One map point stated by staff.
pub struct PointInput {
    pub campus_id: String,
    pub room_id: Option<String>,
    pub code: String,
    pub name: String,
    pub kind: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub address: Option<String>,
    pub floor_label: Option<String>,
    pub opens_at: Option<String>,
    pub closes_at: Option<String>,
    pub opening_days: Option<String>,
    pub directions_note: Option<String>,
    pub external_map_url: Option<String>,
    pub is_public: Option<bool>,
    pub sort_order: Option<i32>,
}

/// One route between two map points.
pub struct RouteInput {
    pub from_point_id: String,
    pub to_point_id: String,
    pub title: String,
    pub mode: Option<String>,
    pub distance_meters: Option<i32>,
    pub duration_minutes: Option<i32>,
    pub steps: Option<String>,
}

/// Directions answer for one point pair; the
/// route may be stored in the reverse
/// direction, flagged by `is_reversed`.
#[derive(Debug)]
pub struct Directions {
    pub route: RouteRow,
    pub is_reversed: bool,
    pub from_point: PointRow,
    pub to_point: PointRow,
}

/// External reference link for one point.
pub struct ExternalLink {
    pub point_id: String,
    pub url: String,
    pub source: String,
}

// ---------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------

fn clean_label(value: &str, message: &'static str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if cleaned.is_empty() || cleaned.chars().count() > 200 {
        return Err(ApiError::validation(message));
    }
    Ok(cleaned)
}

fn clean_optional(
    value: Option<String>,
    max: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if cleaned.is_empty() {
                Ok(None)
            } else if cleaned.chars().count() > max {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(cleaned))
            }
        }
    }
}

fn clean_choice(
    value: Option<String>,
    allowed: &[&str],
    default: &str,
    message: &'static str,
) -> Result<String, ApiError> {
    match value {
        None => Ok(default.to_string()),
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if allowed.contains(&cleaned.as_str()) {
                Ok(cleaned)
            } else {
                Err(ApiError::validation(message))
            }
        }
    }
}

fn clean_required_choice(
    value: &str,
    allowed: &[&str],
    message: &'static str,
) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if allowed.contains(&cleaned.as_str()) {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(message))
    }
}

fn clean_uuid(value: Option<String>, message: &'static str) -> Result<Option<String>, ApiError> {
    match clean_optional(value, 64, message)? {
        None => Ok(None),
        Some(raw) => {
            if uuid::Uuid::parse_str(&raw).is_ok() {
                Ok(Some(raw))
            } else {
                Err(ApiError::validation(message))
            }
        }
    }
}

fn parse_id(value: &str) -> Result<String, ApiError> {
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation("The id must be a UUID."))
    }
}

/// Point codes are short stable slugs:
/// lowercase letters, digits and dashes.
pub fn clean_code(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_ascii_lowercase();
    let valid = (2..=48).contains(&cleaned.chars().count())
        && cleaned
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
        && !cleaned.starts_with('-')
        && !cleaned.ends_with('-');
    if valid {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "code must be 2-48 lowercase letters, digits or dashes.",
        ))
    }
}

/// Coordinates come as a pair inside the valid
/// latitude/longitude ranges.
pub fn clean_coordinates(
    latitude: Option<f64>,
    longitude: Option<f64>,
) -> Result<(Option<f64>, Option<f64>), ApiError> {
    match (latitude, longitude) {
        (None, None) => Ok((None, None)),
        (Some(lat), Some(lng))
            if lat.is_finite()
                && lng.is_finite()
                && (-90.0..=90.0).contains(&lat)
                && (-180.0..=180.0).contains(&lng) =>
        {
            Ok((Some(lat), Some(lng)))
        }
        _ => Err(ApiError::validation(
            "latitude and longitude must come as a pair within -90..90 and -180..180.",
        )),
    }
}

/// Opening hours come as an HH:MM pair; equal
/// open and close times are rejected, a close
/// before the open reads as overnight.
pub fn clean_opening_hours(
    opens_at: Option<String>,
    closes_at: Option<String>,
) -> Result<(Option<String>, Option<String>), ApiError> {
    let opens = clean_optional(opens_at, 5, "opensAt must be HH:MM.")?;
    let closes = clean_optional(closes_at, 5, "closesAt must be HH:MM.")?;
    match (opens, closes) {
        (None, None) => Ok((None, None)),
        (Some(open), Some(close)) if is_hh_mm(&open) && is_hh_mm(&close) && open != close => {
            Ok((Some(open), Some(close)))
        }
        _ => Err(ApiError::validation(
            "opensAt and closesAt must come as an HH:MM pair with different times.",
        )),
    }
}

fn is_hh_mm(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return false;
    }
    let digits = [bytes[0], bytes[1], bytes[3], bytes[4]];
    if !digits.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let hour = (bytes[0] - b'0') * 10 + (bytes[1] - b'0');
    let minute = (bytes[3] - b'0') * 10 + (bytes[4] - b'0');
    hour <= 23 && minute <= 59
}

/// External map references must be https URLs
/// without embedded credentials.
pub fn clean_external_url(value: Option<String>) -> Result<Option<String>, ApiError> {
    let url = clean_optional(
        value,
        1000,
        "externalMapUrl must be at most 1000 characters.",
    )?;
    match url {
        None => Ok(None),
        Some(raw) => {
            let rest = raw.strip_prefix("https://");
            let valid = rest.is_some_and(|rest| {
                !rest.is_empty()
                    && !rest.contains('@')
                    && !rest.contains(char::is_whitespace)
                    && rest
                        .split(['/', '?', '#'])
                        .next()
                        .is_some_and(|host| host.contains('.'))
            });
            if valid {
                Ok(Some(raw))
            } else {
                Err(ApiError::validation(
                    "externalMapUrl must be an https URL without credentials.",
                ))
            }
        }
    }
}

/// Percent-encodes a query value for the
/// external reference link (RFC 3986
/// unreserved characters pass through).
pub fn encode_query(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(char::from(byte));
            }
            _ => {
                use std::fmt::Write as _;
                let _ = write!(encoded, "%{byte:02X}");
            }
        }
    }
    encoded
}

/// Builds the external reference link for one
/// point: the stated URL wins, then the
/// coordinates, then the address as a search
/// query. This only formats a URL; no map
/// service is called.
pub fn external_link(point: &PointRow) -> Result<(String, &'static str), ApiError> {
    if let Some(url) = &point.external_map_url {
        return Ok((url.clone(), "stated_url"));
    }
    if let (Some(latitude), Some(longitude)) = (point.latitude, point.longitude) {
        return Ok((
            format!("https://www.google.com/maps/search/?api=1&query={latitude:.6},{longitude:.6}"),
            "coordinates",
        ));
    }
    if let Some(address) = &point.address {
        return Ok((
            format!(
                "https://www.google.com/maps/search/?api=1&query={}",
                encode_query(address)
            ),
            "address",
        ));
    }
    Err(no_location())
}

async fn validate_point_fields(
    pool: &PgPool,
    caller: &Caller,
    input: PointInput,
    except_id: Option<&str>,
) -> Result<PointFields, ApiError> {
    let campus_id =
        parse_id(&input.campus_id).map_err(|_| ApiError::validation("campusId must be a UUID."))?;
    let room_id = clean_uuid(input.room_id, "roomId must be a UUID.")?;
    let (latitude, longitude) = clean_coordinates(input.latitude, input.longitude)?;
    let (opens_at, closes_at) = clean_opening_hours(input.opens_at, input.closes_at)?;
    let fields = PointFields {
        campus_id,
        room_id,
        code: clean_code(&input.code)?,
        name: clean_label(&input.name, "name must be 1-200 characters.")?,
        kind: clean_choice(
            input.kind,
            &POINT_KINDS,
            "other",
            "kind is not a known map point kind.",
        )?,
        latitude,
        longitude,
        address: clean_optional(
            input.address,
            500,
            "address must be at most 500 characters.",
        )?,
        floor_label: clean_optional(
            input.floor_label,
            64,
            "floorLabel must be at most 64 characters.",
        )?,
        opens_at,
        closes_at,
        opening_days: clean_optional(
            input.opening_days,
            160,
            "openingDays must be at most 160 characters.",
        )?,
        directions_note: clean_optional(
            input.directions_note,
            2000,
            "directionsNote must be at most 2000 characters.",
        )?,
        external_map_url: clean_external_url(input.external_map_url)?,
        is_public: input.is_public.unwrap_or(false),
        sort_order: match input.sort_order {
            None => 0,
            Some(value) if (0..=100_000).contains(&value) => value,
            Some(_) => {
                return Err(ApiError::validation(
                    "sortOrder must be between 0 and 100000.",
                ))
            }
        },
    };
    if !repository::campus_in_center(pool, &caller.center_id, &fields.campus_id).await? {
        return Err(campus_not_found());
    }
    if let Some(room_id) = &fields.room_id {
        match repository::room_campus(pool, &caller.center_id, room_id).await? {
            None => return Err(room_not_found()),
            Some(room_campus) if room_campus != fields.campus_id => {
                return Err(room_mismatch());
            }
            Some(_) => {}
        }
    }
    if repository::code_taken(pool, &caller.center_id, &fields.code, except_id).await? {
        return Err(code_already_exists());
    }
    Ok(fields)
}

async fn validate_route_fields(
    pool: &PgPool,
    caller: &Caller,
    input: RouteInput,
) -> Result<RouteFields, ApiError> {
    let from_point_id = parse_id(&input.from_point_id)
        .map_err(|_| ApiError::validation("fromPointId must be a UUID."))?;
    let to_point_id = parse_id(&input.to_point_id)
        .map_err(|_| ApiError::validation("toPointId must be a UUID."))?;
    if from_point_id == to_point_id {
        return Err(ApiError::validation(
            "fromPointId and toPointId must differ.",
        ));
    }
    let fields = RouteFields {
        from_point_id,
        to_point_id,
        title: clean_label(&input.title, "title must be 1-200 characters.")?,
        mode: clean_choice(
            input.mode,
            &ROUTE_MODES,
            "walk",
            "mode must be walk, drive, bus or bicycle.",
        )?,
        distance_meters: match input.distance_meters {
            None => None,
            Some(value) if (1..=1_000_000).contains(&value) => Some(value),
            Some(_) => {
                return Err(ApiError::validation(
                    "distanceMeters must be between 1 and 1000000.",
                ))
            }
        },
        duration_minutes: match input.duration_minutes {
            None => None,
            Some(value) if (1..=1440).contains(&value) => Some(value),
            Some(_) => {
                return Err(ApiError::validation(
                    "durationMinutes must be between 1 and 1440.",
                ))
            }
        },
        steps: clean_optional(input.steps, 5000, "steps must be at most 5000 characters.")?,
    };
    for point_id in [&fields.from_point_id, &fields.to_point_id] {
        if repository::get_point(pool, &caller.center_id, point_id)
            .await?
            .is_none()
        {
            return Err(point_not_found());
        }
    }
    Ok(fields)
}

// ---------------------------------------------------------------------
// Points
// ---------------------------------------------------------------------

pub async fn list_points(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    campus_id: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PointRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &MAP_STATUSES,
            "status must be draft, published or archived.",
        )?;
    }
    let campus_id = match campus_id {
        None => None,
        Some(raw) => {
            Some(parse_id(raw).map_err(|_| ApiError::validation("campusId must be a UUID."))?)
        }
    };
    repository::list_points(
        pool,
        &caller.center_id,
        status,
        campus_id.as_deref(),
        limit,
        offset,
    )
    .await
}

pub async fn get_point(
    pool: &PgPool,
    caller: &Caller,
    point_id: &str,
) -> Result<PointRow, ApiError> {
    require_reader(caller)?;
    let point_id = parse_id(point_id).map_err(|_| point_not_found())?;
    repository::get_point(pool, &caller.center_id, &point_id)
        .await?
        .ok_or_else(point_not_found)
}

pub async fn create_point(
    pool: &PgPool,
    caller: &Caller,
    input: PointInput,
) -> Result<PointRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_point_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let point_id =
        repository::insert_point_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "campus_map.point_created",
        "campus_map_point",
        &point_id,
        serde_json::json!({
            "kind": fields.kind,
            "isPublic": fields.is_public,
            "hasCoordinates": fields.latitude.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_point(pool, caller, &point_id).await
}

pub async fn update_point(
    pool: &PgPool,
    caller: &Caller,
    point_id: &str,
    input: PointInput,
) -> Result<PointRow, ApiError> {
    require_manager(caller)?;
    let point_id = parse_id(point_id).map_err(|_| point_not_found())?;
    if repository::get_point(pool, &caller.center_id, &point_id)
        .await?
        .is_none()
    {
        return Err(point_not_found());
    }
    let fields = validate_point_fields(pool, caller, input, Some(&point_id)).await?;
    let mut tx = pool.begin().await?;
    repository::update_point_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &point_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "campus_map.point_updated",
        "campus_map_point",
        &point_id,
        serde_json::json!({
            "kind": fields.kind,
            "isPublic": fields.is_public,
            "hasCoordinates": fields.latitude.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_point(pool, caller, &point_id).await
}

/// Moves one point draft -> published ->
/// archived -> draft.
pub async fn set_point_status(
    pool: &PgPool,
    caller: &Caller,
    point_id: &str,
    target: &str,
) -> Result<PointRow, ApiError> {
    require_manager(caller)?;
    let point_id = parse_id(point_id).map_err(|_| point_not_found())?;
    let mut tx = pool.begin().await?;
    let current = repository::lock_point_tx(&mut tx, &caller.center_id, &point_id)
        .await?
        .ok_or_else(point_not_found)?;
    let allowed = matches!(
        (current.as_str(), target),
        ("draft", "published") | ("published", "archived") | ("archived", "draft")
    );
    if !allowed {
        return Err(invalid_transition());
    }
    repository::set_point_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &point_id,
        target,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "campus_map.point_status_changed",
        "campus_map_point",
        &point_id,
        serde_json::json!({ "from": current, "to": target }),
    )
    .await?;
    tx.commit().await?;
    get_point(pool, caller, &point_id).await
}

/// Soft-deletes one draft or archived point
/// together with its routes; a published point
/// must be archived first.
pub async fn delete_point(
    pool: &PgPool,
    caller: &Caller,
    point_id: &str,
) -> Result<PointRow, ApiError> {
    require_manager(caller)?;
    let point_id = parse_id(point_id).map_err(|_| point_not_found())?;
    let point = get_point(pool, caller, &point_id).await?;
    let mut tx = pool.begin().await?;
    let current = repository::lock_point_tx(&mut tx, &caller.center_id, &point_id)
        .await?
        .ok_or_else(point_not_found)?;
    if current == "published" {
        return Err(invalid_transition());
    }
    repository::delete_point_tx(&mut tx, &caller.center_id, &caller.user_id, &point_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "campus_map.point_deleted",
        "campus_map_point",
        &point_id,
        serde_json::json!({ "kind": point.kind, "status": current }),
    )
    .await?;
    tx.commit().await?;
    Ok(point)
}

pub async fn get_external_link(
    pool: &PgPool,
    caller: &Caller,
    point_id: &str,
) -> Result<ExternalLink, ApiError> {
    let point = get_point(pool, caller, point_id).await?;
    let (url, source) = external_link(&point)?;
    Ok(ExternalLink {
        point_id: point.id,
        url,
        source: source.to_string(),
    })
}

// ---------------------------------------------------------------------
// Routes and directions
// ---------------------------------------------------------------------

pub async fn list_routes(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RouteRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &MAP_STATUSES,
            "status must be draft, published or archived.",
        )?;
    }
    repository::list_routes(pool, &caller.center_id, status, limit, offset).await
}

pub async fn get_route(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
) -> Result<RouteRow, ApiError> {
    require_reader(caller)?;
    let route_id = parse_id(route_id).map_err(|_| route_not_found())?;
    repository::get_route(pool, &caller.center_id, &route_id)
        .await?
        .ok_or_else(route_not_found)
}

pub async fn create_route(
    pool: &PgPool,
    caller: &Caller,
    input: RouteInput,
) -> Result<RouteRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_route_fields(pool, caller, input).await?;
    let mut tx = pool.begin().await?;
    let route_id =
        repository::insert_route_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "campus_map.route_created",
        "campus_route",
        &route_id,
        serde_json::json!({
            "mode": fields.mode,
            "distanceMeters": fields.distance_meters,
            "durationMinutes": fields.duration_minutes,
        }),
    )
    .await?;
    tx.commit().await?;
    get_route(pool, caller, &route_id).await
}

pub async fn update_route(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
    input: RouteInput,
) -> Result<RouteRow, ApiError> {
    require_manager(caller)?;
    let route_id = parse_id(route_id).map_err(|_| route_not_found())?;
    if repository::get_route(pool, &caller.center_id, &route_id)
        .await?
        .is_none()
    {
        return Err(route_not_found());
    }
    let fields = validate_route_fields(pool, caller, input).await?;
    let mut tx = pool.begin().await?;
    repository::update_route_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &route_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "campus_map.route_updated",
        "campus_route",
        &route_id,
        serde_json::json!({
            "mode": fields.mode,
            "distanceMeters": fields.distance_meters,
            "durationMinutes": fields.duration_minutes,
        }),
    )
    .await?;
    tx.commit().await?;
    get_route(pool, caller, &route_id).await
}

/// Moves one route draft -> published ->
/// archived -> draft.
pub async fn set_route_status(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
    target: &str,
) -> Result<RouteRow, ApiError> {
    require_manager(caller)?;
    let route_id = parse_id(route_id).map_err(|_| route_not_found())?;
    let mut tx = pool.begin().await?;
    let current = repository::lock_route_tx(&mut tx, &caller.center_id, &route_id)
        .await?
        .ok_or_else(route_not_found)?;
    let allowed = matches!(
        (current.as_str(), target),
        ("draft", "published") | ("published", "archived") | ("archived", "draft")
    );
    if !allowed {
        return Err(invalid_transition());
    }
    repository::set_route_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &route_id,
        target,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "campus_map.route_status_changed",
        "campus_route",
        &route_id,
        serde_json::json!({ "from": current, "to": target }),
    )
    .await?;
    tx.commit().await?;
    get_route(pool, caller, &route_id).await
}

/// Soft-deletes one draft or archived route; a
/// published route must be archived first.
pub async fn delete_route(
    pool: &PgPool,
    caller: &Caller,
    route_id: &str,
) -> Result<RouteRow, ApiError> {
    require_manager(caller)?;
    let route_id = parse_id(route_id).map_err(|_| route_not_found())?;
    let route = get_route(pool, caller, &route_id).await?;
    let mut tx = pool.begin().await?;
    let current = repository::lock_route_tx(&mut tx, &caller.center_id, &route_id)
        .await?
        .ok_or_else(route_not_found)?;
    if current == "published" {
        return Err(invalid_transition());
    }
    repository::delete_route_tx(&mut tx, &caller.center_id, &caller.user_id, &route_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "campus_map.route_deleted",
        "campus_route",
        &route_id,
        serde_json::json!({ "mode": route.mode, "status": current }),
    )
    .await?;
    tx.commit().await?;
    Ok(route)
}

/// Directions between two points of the center:
/// the best published route in either
/// direction, or `CAMPUS_ROUTE_NOT_FOUND` when
/// none is published yet.
pub async fn directions(
    pool: &PgPool,
    caller: &Caller,
    from_point_id: &str,
    to_point_id: &str,
) -> Result<Directions, ApiError> {
    require_reader(caller)?;
    let from_point = get_point(pool, caller, from_point_id).await?;
    let to_point = get_point(pool, caller, to_point_id).await?;
    if from_point.id == to_point.id {
        return Err(ApiError::validation(
            "fromPointId and toPointId must differ.",
        ));
    }
    let (route, is_reversed) =
        repository::find_directions(pool, &caller.center_id, &from_point.id, &to_point.id)
            .await?
            .ok_or_else(route_not_found)?;
    Ok(Directions {
        route,
        is_reversed,
        from_point,
        to_point,
    })
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point() -> PointRow {
        PointRow {
            id: "00000000-0000-0000-0000-000000000001".to_string(),
            campus_id: "00000000-0000-0000-0000-000000000002".to_string(),
            campus_name: None,
            room_id: None,
            room_name: None,
            code: "main-gate".to_string(),
            name: "Main gate".to_string(),
            kind: "entrance".to_string(),
            latitude: None,
            longitude: None,
            address: None,
            floor_label: None,
            opens_at: None,
            closes_at: None,
            opening_days: None,
            directions_note: None,
            external_map_url: None,
            is_public: false,
            sort_order: 0,
            status: "draft".to_string(),
            routes_total: 0,
            published_at: None,
            created_by_name: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn code_coordinates_and_hours_validation() {
        assert_eq!(clean_code(" Main-Gate ").unwrap(), "main-gate");
        assert!(clean_code("-gate").is_err());
        assert!(clean_code("cổng chính").is_err());
        assert_eq!(
            clean_coordinates(Some(21.03), Some(105.85)).unwrap(),
            (Some(21.03), Some(105.85))
        );
        assert!(clean_coordinates(Some(21.03), None).is_err());
        assert!(clean_coordinates(Some(91.0), Some(0.0)).is_err());
        assert!(clean_coordinates(Some(f64::NAN), Some(0.0)).is_err());
        assert_eq!(
            clean_opening_hours(Some("07:00".to_string()), Some("21:30".to_string())).unwrap(),
            (Some("07:00".to_string()), Some("21:30".to_string()))
        );
        // Overnight is allowed, equal times and
        // half pairs are not.
        assert!(clean_opening_hours(Some("22:00".to_string()), Some("06:00".to_string())).is_ok());
        assert!(clean_opening_hours(Some("07:00".to_string()), Some("07:00".to_string())).is_err());
        assert!(clean_opening_hours(Some("07:00".to_string()), None).is_err());
        assert!(clean_opening_hours(Some("24:00".to_string()), Some("23:00".to_string())).is_err());
    }

    #[test]
    fn external_url_must_be_https_without_credentials() {
        assert_eq!(
            clean_external_url(Some("https://maps.example.com/place".to_string()))
                .unwrap()
                .as_deref(),
            Some("https://maps.example.com/place")
        );
        assert!(clean_external_url(Some("http://maps.example.com".to_string())).is_err());
        assert!(
            clean_external_url(Some("https://user:pass@maps.example.com".to_string())).is_err()
        );
        assert!(clean_external_url(Some("https://localhost/place".to_string())).is_err());
        assert_eq!(clean_external_url(Some("  ".to_string())).unwrap(), None);
    }

    #[test]
    fn external_link_prefers_url_then_coordinates_then_address() {
        let mut row = point();
        assert_eq!(
            external_link(&row).expect_err("no location").code,
            "CAMPUS_MAP_NO_LOCATION"
        );
        row.address = Some("Số 1 Đường Láng, Hà Nội".to_string());
        let (url, source) = external_link(&row).unwrap();
        assert_eq!(source, "address");
        assert!(url.starts_with("https://www.google.com/maps/search/?api=1&query="));
        assert!(url.contains("%20"));
        assert!(!url.contains(' '));
        row.latitude = Some(21.0285);
        row.longitude = Some(105.8542);
        let (url, source) = external_link(&row).unwrap();
        assert_eq!(source, "coordinates");
        assert!(url.ends_with("query=21.028500,105.854200"));
        row.external_map_url = Some("https://maps.example.com/main-gate".to_string());
        let (url, source) = external_link(&row).unwrap();
        assert_eq!(source, "stated_url");
        assert_eq!(url, "https://maps.example.com/main-gate");
        // Deterministic.
        assert_eq!(external_link(&row).unwrap().0, url);
    }

    #[test]
    fn encode_query_escapes_reserved_characters() {
        assert_eq!(encode_query("a b&c=d"), "a%20b%26c%3Dd");
        assert_eq!(encode_query("gate-1_2.3~x"), "gate-1_2.3~x");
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
        campus_id: String,
        other_campus_id: String,
        room_id: String,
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
        let slug = format!("campus-map-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Campus Map Test', $1) RETURNING id::text",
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
        let campus_id = insert_id(
            pool,
            "INSERT INTO campuses (center_id, code, name) \
             VALUES ($1::uuid, 'main', 'Main campus') \
             RETURNING id::text",
            &[&center_id],
        )
        .await;
        let other_campus_id = insert_id(
            pool,
            "INSERT INTO campuses (center_id, code, name) \
             VALUES ($1::uuid, 'branch', 'Branch campus') \
             RETURNING id::text",
            &[&center_id],
        )
        .await;
        let room_id = insert_id(
            pool,
            "INSERT INTO rooms \
                 (center_id, campus_id, code, name, capacity) \
             VALUES ($1::uuid, $2::uuid, 'r101', 'Room 101', 30) \
             RETURNING id::text",
            &[&center_id, &campus_id],
        )
        .await;
        Fixture {
            center_id,
            manager_id: user_ids[0].clone(),
            teacher_id: user_ids[1].clone(),
            campus_id,
            other_campus_id,
            room_id,
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, role: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec![role.to_string()],
        }
    }

    fn point_input(fixture: &Fixture, code: &str, name: &str) -> PointInput {
        PointInput {
            campus_id: fixture.campus_id.clone(),
            room_id: None,
            code: code.to_string(),
            name: name.to_string(),
            kind: Some("entrance".to_string()),
            latitude: Some(21.0285),
            longitude: Some(105.8542),
            address: Some("1 Example Street".to_string()),
            floor_label: None,
            opens_at: Some("06:30".to_string()),
            closes_at: Some("21:30".to_string()),
            opening_days: Some("Mon-Sat".to_string()),
            directions_note: Some("Enter from the main road.".to_string()),
            external_map_url: None,
            is_public: Some(true),
            sort_order: None,
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn point_route_lifecycle_and_directions() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let teacher = caller(&fixture, &fixture.teacher_id, "TEACHER");

        // Teachers read the map but never manage.
        let denied = create_point(&pool, &teacher, point_input(&fixture, "gate", "Main gate"))
            .await
            .expect_err("teacher cannot manage points");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let gate = create_point(
            &pool,
            &manager,
            point_input(&fixture, "main-gate", "Main gate"),
        )
        .await
        .expect("create gate");
        assert_eq!(gate.status, "draft");
        let duplicate = create_point(
            &pool,
            &manager,
            point_input(&fixture, "main-gate", "Other gate"),
        )
        .await
        .expect_err("duplicate code rejected");
        assert_eq!(duplicate.code, "CAMPUS_MAP_CODE_ALREADY_EXISTS");

        // A room of another campus is rejected.
        let mut mismatched = point_input(&fixture, "room-101", "Room 101");
        mismatched.campus_id = fixture.other_campus_id.clone();
        mismatched.room_id = Some(fixture.room_id.clone());
        let mismatch = create_point(&pool, &manager, mismatched)
            .await
            .expect_err("room campus mismatch rejected");
        assert_eq!(mismatch.code, "CAMPUS_MAP_ROOM_MISMATCH");

        let mut library_input = point_input(&fixture, "library", "Library");
        library_input.kind = Some("library".to_string());
        library_input.room_id = Some(fixture.room_id.clone());
        let library = create_point(&pool, &manager, library_input)
            .await
            .expect("create library");

        let route = create_route(
            &pool,
            &manager,
            RouteInput {
                from_point_id: gate.id.clone(),
                to_point_id: library.id.clone(),
                title: "Gate to library".to_string(),
                mode: Some("walk".to_string()),
                distance_meters: Some(180),
                duration_minutes: Some(3),
                steps: Some("Enter the gate.\nTurn left.\nLibrary is ahead.".to_string()),
            },
        )
        .await
        .expect("create route");

        // Draft routes do not answer directions.
        let missing = directions(&pool, &teacher, &gate.id, &library.id)
            .await
            .expect_err("draft route hidden from directions");
        assert_eq!(missing.code, "CAMPUS_ROUTE_NOT_FOUND");

        let route = set_route_status(&pool, &manager, &route.id, "published")
            .await
            .expect("publish route");
        assert!(route.published_at.is_some());
        let found = directions(&pool, &teacher, &library.id, &gate.id)
            .await
            .expect("reverse directions");
        assert!(found.is_reversed);
        assert_eq!(found.route.id, route.id);

        // Published points must be archived
        // before deletion.
        let gate = set_point_status(&pool, &manager, &gate.id, "published")
            .await
            .expect("publish gate");
        let blocked = delete_point(&pool, &manager, &gate.id)
            .await
            .expect_err("published point cannot be deleted");
        assert_eq!(blocked.code, "CAMPUS_MAP_INVALID_TRANSITION");
        let gate = set_point_status(&pool, &manager, &gate.id, "archived")
            .await
            .expect("archive gate");
        let invalid = set_point_status(&pool, &manager, &gate.id, "published")
            .await
            .expect_err("archived restores to draft only");
        assert_eq!(invalid.code, "CAMPUS_MAP_INVALID_TRANSITION");

        let link = get_external_link(&pool, &teacher, &gate.id)
            .await
            .expect("external link");
        assert_eq!(link.source, "coordinates");

        let summary = summary(&pool, &manager).await.expect("summary");
        assert_eq!(summary.points_total, 2);
        assert_eq!(summary.points_archived, 1);
        assert_eq!(summary.routes_published, 1);
        assert_eq!(summary.campuses_with_points, 1);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn other_center_is_isolated() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let other_manager = caller(&other, &other.manager_id, "ACADEMIC_MANAGER");

        let point = create_point(
            &pool,
            &manager,
            point_input(&fixture, "main-gate", "Main gate"),
        )
        .await
        .expect("create point");

        let hidden = get_point(&pool, &other_manager, &point.id)
            .await
            .expect_err("other center cannot see the point");
        assert_eq!(hidden.code, "CAMPUS_MAP_POINT_NOT_FOUND");

        // Linking a campus of another center is
        // rejected.
        let mut foreign = point_input(&other, "foreign-gate", "Foreign gate");
        foreign.campus_id = fixture.campus_id.clone();
        let rejected = create_point(&pool, &other_manager, foreign)
            .await
            .expect_err("foreign campus rejected");
        assert_eq!(rejected.code, "CAMPUS_MAP_CAMPUS_NOT_FOUND");
    }
}
