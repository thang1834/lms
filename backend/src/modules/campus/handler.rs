//! HTTP handlers for campuses and rooms (phase 2 master data, issue #5).
//!
//! Tenant isolation is the core rule: the caller's `center_id` scopes
//! every read and write, and a record of another center (or a
//! soft-deleted one) answers the same `CAMPUS_NOT_FOUND` /
//! `ROOM_NOT_FOUND` as a record that never existed, so ids cannot be
//! probed across centers. Platform-level accounts hold none of these
//! permissions and are refused even if a grant appears, because campuses
//! and rooms are tenant business data. Deletes are soft; a campus that
//! still has live rooms cannot be deleted (`CAMPUS_HAS_ROOMS`) so rooms
//! never silently lose their campus. Campus creation enforces the
//! service plan's `maxCampuses` cap in the service layer.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::platform::handler::ensure_campus_capacity;

const CAMPUS_STATUSES: [&str; 2] = ["active", "inactive"];
const ROOM_STATUSES: [&str; 3] = ["active", "inactive", "maintenance"];
const ROOM_TYPES: [&str; 7] = [
    "classroom",
    "computer_lab",
    "lab",
    "music",
    "art",
    "meeting",
    "other",
];

/// Deserializes a field that may be absent, explicitly `null`, or a
/// value, so partial updates can clear a nullable column (address,
/// phone) instead of only overwriting it.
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

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCampusesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub search: Option<String>,
    /// `active` or `inactive`.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListRoomsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub search: Option<String>,
    /// `active`, `inactive` or `maintenance`.
    pub status: Option<String>,
    pub campus_id: Option<String>,
    pub room_type: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateCampusRequest {
    /// Short operational code, unique among live campuses of the center;
    /// normalized to uppercase. Immutable after creation.
    pub code: String,
    pub name: String,
    pub address: Option<String>,
    /// Vietnamese phone; separators stripped, `+84` normalized to `0`.
    pub phone: Option<String>,
    /// `active` (default) or `inactive`.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCampusRequest {
    pub name: Option<String>,
    /// Explicit `null` clears the address.
    #[serde(default, deserialize_with = "double_option")]
    pub address: Option<Option<String>>,
    /// Explicit `null` clears the phone.
    #[serde(default, deserialize_with = "double_option")]
    pub phone: Option<Option<String>>,
    pub status: Option<String>,
}

#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Campus {
    pub id: String,
    pub center_id: String,
    pub code: String,
    pub name: String,
    pub address: Option<String>,
    pub phone: Option<String>,
    pub status: String,
    /// Live rooms in this campus; deletion is refused while positive.
    pub room_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

type CampusRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    i64,
    String,
    String,
);

const CAMPUS_SELECT: &str = "SELECT c.id::text, c.center_id::text, c.code, c.name, \
    c.address, c.phone, c.status, \
    (SELECT count(*) FROM rooms r \
     WHERE r.campus_id = c.id AND r.deleted_at IS NULL), \
    c.created_at::text, c.updated_at::text \
    FROM campuses c";

fn to_campus(row: CampusRow) -> Campus {
    Campus {
        id: row.0,
        center_id: row.1,
        code: row.2,
        name: row.3,
        address: row.4,
        phone: row.5,
        status: row.6,
        room_count: row.7,
        created_at: row.8,
        updated_at: row.9,
    }
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateRoomRequest {
    pub campus_id: String,
    /// Short operational code, unique among live rooms of the campus;
    /// normalized to uppercase. Immutable after creation.
    pub code: String,
    pub name: String,
    /// Seats, 1-1000.
    pub capacity: i32,
    /// `classroom` (default), `computer_lab`, `lab`, `music`, `art`,
    /// `meeting` or `other`.
    pub room_type: Option<String>,
    /// `active` (default), `inactive` or `maintenance`.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRoomRequest {
    /// Move the room to another live campus of the same center.
    pub campus_id: Option<String>,
    pub name: Option<String>,
    pub capacity: Option<i32>,
    pub room_type: Option<String>,
    pub status: Option<String>,
}

#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Room {
    pub id: String,
    pub center_id: String,
    pub campus_id: String,
    pub campus_code: String,
    pub campus_name: String,
    pub code: String,
    pub name: String,
    pub capacity: i32,
    pub room_type: String,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

type RoomRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    i32,
    String,
    String,
    String,
    String,
);

const ROOM_SELECT: &str = "SELECT r.id::text, r.center_id::text, \
    r.campus_id::text, c.code, c.name, r.code, r.name, r.capacity, \
    r.room_type, r.status, r.created_at::text, r.updated_at::text \
    FROM rooms r JOIN campuses c ON c.id = r.campus_id";

fn to_room(row: RoomRow) -> Room {
    Room {
        id: row.0,
        center_id: row.1,
        campus_id: row.2,
        campus_code: row.3,
        campus_name: row.4,
        code: row.5,
        name: row.6,
        capacity: row.7,
        room_type: row.8,
        status: row.9,
        created_at: row.10,
        updated_at: row.11,
    }
}

/// The caller's tenant scope. A platform-level account is refused with
/// the same `PERMISSION_DENIED` as a missing grant: campuses and rooms
/// belong to a center, and the platform operator has no tenant scope.
fn require_center(caller: &Authorized) -> Result<String, ApiError> {
    caller.center_id().map(str::to_string).ok_or_else(|| {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "PERMISSION_DENIED",
            "You do not have permission to perform this action.",
        )
    })
}

fn campus_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CAMPUS_NOT_FOUND",
        "Campus was not found.",
    )
}

fn room_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "ROOM_NOT_FOUND",
        "Room was not found.",
    )
}

/// Operational codes (campus/room): 1-20 chars of letters, digits,
/// hyphen and underscore, normalized to uppercase so `cs1` and `CS1`
/// cannot become two records.
fn validate_code(raw: &str, field: &'static str) -> Result<String, ApiError> {
    let code = raw.trim().to_uppercase();
    let valid = (1..=20).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if !valid {
        return Err(ApiError::validation(field));
    }
    Ok(code)
}

fn validate_name(raw: &str, field: &'static str) -> Result<String, ApiError> {
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if !(2..=120).contains(&name.chars().count()) || name.chars().any(char::is_control) {
        return Err(ApiError::validation(field));
    }
    Ok(name)
}

fn validate_optional_text(
    raw: Option<&str>,
    max_len: usize,
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > max_len || value.chars().any(char::is_control) {
        return Err(ApiError::validation(field));
    }
    Ok(Some(value))
}

/// Vietnamese contact phone, same normalization as website settings:
/// separators stripped, `+84` becomes `0`; mobiles (10 digits),
/// landlines (`02x`, 11 digits) and `1900`/`1800` hotlines accepted.
fn validate_phone(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    let message = "phone must be a valid Vietnamese phone number.";
    let Some(value) = validate_optional_text(raw, 32, message)? else {
        return Ok(None);
    };
    let compact: String = value
        .chars()
        .filter(|c| !matches!(c, ' ' | '.' | '-' | '(' | ')'))
        .collect();
    let digits = match compact.strip_prefix("+84") {
        Some(rest) => format!("0{rest}"),
        None => compact,
    };
    let valid = digits.bytes().all(|byte| byte.is_ascii_digit())
        && ((digits.len() == 10 && digits.starts_with('0'))
            || (digits.len() == 11 && digits.starts_with("02"))
            || (digits.len() == 8 && (digits.starts_with("1900") || digits.starts_with("1800"))));
    if !valid {
        return Err(ApiError::validation(message));
    }
    Ok(Some(digits))
}

fn validate_status(
    raw: Option<&str>,
    allowed: &[&str],
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.trim().to_lowercase();
    if value.is_empty() {
        return Ok(None);
    }
    if !allowed.contains(&value.as_str()) {
        return Err(ApiError::validation(field));
    }
    Ok(Some(value))
}

fn validate_capacity(value: i32) -> Result<i32, ApiError> {
    if !(1..=1000).contains(&value) {
        return Err(ApiError::validation("capacity must be between 1 and 1000."));
    }
    Ok(value)
}

fn search_pattern(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("%{}%", value.replace('%', "\\%").replace('_', "\\_")))
}

/// Audit row inside the caller's transaction, so the change and its
/// audit record commit or roll back together.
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

async fn load_campus(
    pool: &sqlx::PgPool,
    center_id: &str,
    campus_id: &str,
) -> Result<Campus, ApiError> {
    if uuid::Uuid::parse_str(campus_id).is_err() {
        return Err(campus_not_found());
    }
    let row = sqlx::query_as::<_, CampusRow>(sqlx::AssertSqlSafe(format!(
        "{CAMPUS_SELECT} WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
         AND c.deleted_at IS NULL"
    )))
    .bind(campus_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.map(to_campus).ok_or_else(campus_not_found)
}

async fn load_room(pool: &sqlx::PgPool, center_id: &str, room_id: &str) -> Result<Room, ApiError> {
    if uuid::Uuid::parse_str(room_id).is_err() {
        return Err(room_not_found());
    }
    let row = sqlx::query_as::<_, RoomRow>(sqlx::AssertSqlSafe(format!(
        "{ROOM_SELECT} WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
         AND r.deleted_at IS NULL AND c.deleted_at IS NULL"
    )))
    .bind(room_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.map(to_room).ok_or_else(room_not_found)
}

/// `GET /api/v1/campuses` — live campuses of the caller's center.
#[utoipa::path(
    get,
    path = "/api/v1/campuses",
    tag = "campus",
    description = "List campuses of the caller's center, paginated. Requires permission campuses:read.",
    params(ListCampusesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of campuses with meta", body = Envelope<Vec<Campus>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_campuses(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListCampusesQuery>,
) -> Result<Json<Envelope<Vec<Campus>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "campuses:read").await?;
    let center_id = require_center(&caller)?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let search = search_pattern(query.search.as_deref());
    let status = validate_status(
        query.status.as_deref(),
        &CAMPUS_STATUSES,
        "status must be active or inactive.",
    )?;
    let filter = "WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
         AND ($2::text IS NULL OR c.code ILIKE $2 OR c.name ILIKE $2 \
              OR c.address ILIKE $2) \
         AND ($3::text IS NULL OR c.status = $3)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM campuses c {filter}"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(status.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query_as::<_, CampusRow>(sqlx::AssertSqlSafe(format!(
        "{CAMPUS_SELECT} {filter} ORDER BY c.code LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(status.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.into_iter().map(to_campus).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/campuses` — creates a campus, enforcing the plan cap.
#[utoipa::path(
    post,
    path = "/api/v1/campuses",
    tag = "campus",
    description = "Create a campus in the caller's center; the service plan maxCampuses limit applies. Requires permission campuses:create.",
    request_body = CreateCampusRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created", body = Envelope<Campus>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_campus(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateCampusRequest>,
) -> Result<(StatusCode, Json<Envelope<Campus>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "campuses:create").await?;
    let center_id = require_center(&caller)?;
    let code = validate_code(
        &request.code,
        "code must be 1-20 letters, digits, '-' or '_'.",
    )?;
    let name = validate_name(&request.name, "name must be 2-120 characters.")?;
    let address = validate_optional_text(
        request.address.as_deref(),
        300,
        "address must be at most 300 characters.",
    )?;
    let phone = validate_phone(request.phone.as_deref())?;
    let status = validate_status(
        request.status.as_deref(),
        &CAMPUS_STATUSES,
        "status must be active or inactive.",
    )?
    .unwrap_or_else(|| "active".to_string());
    ensure_campus_capacity(&state.pool, &center_id).await?;

    let mut tx = state.pool.begin().await?;
    let campus_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO campuses (center_id, code, name, address, phone, status) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6) RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&code)
    .bind(&name)
    .bind(address.as_deref())
    .bind(phone.as_deref())
    .bind(&status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "CAMPUS_CODE_ALREADY_EXISTS",
            "Campus code is already in use in this center.",
        ),
        _ => ApiError::from(error),
    })?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "campus.created",
        "campus",
        &campus_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_campus(&state.pool, &center_id, &campus_id).await?),
    ))
}

/// `GET /api/v1/campuses/{id}` — one live campus of the caller's center.
#[utoipa::path(
    get,
    path = "/api/v1/campuses/{id}",
    tag = "campus",
    description = "Get one campus of the caller's center; another center's campus answers CAMPUS_NOT_FOUND. Requires permission campuses:read.",
    params(("id" = String, Path, description = "Campus id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<Campus>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_campus(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(campus_id): Path<String>,
) -> Result<Json<Envelope<Campus>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "campuses:read").await?;
    let center_id = require_center(&caller)?;
    Ok(Envelope::ok(
        load_campus(&state.pool, &center_id, &campus_id).await?,
    ))
}

/// `PUT /api/v1/campuses/{id}` — partial update; the code is immutable.
#[utoipa::path(
    put,
    path = "/api/v1/campuses/{id}",
    tag = "campus",
    description = "Update a campus (partial; null clears address/phone; code is immutable). Requires permission campuses:update.",
    params(("id" = String, Path, description = "Campus id (UUID)")),
    request_body = UpdateCampusRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<Campus>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_campus(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(campus_id): Path<String>,
    Json(request): Json<UpdateCampusRequest>,
) -> Result<Json<Envelope<Campus>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "campuses:update").await?;
    let center_id = require_center(&caller)?;
    let current = load_campus(&state.pool, &center_id, &campus_id).await?;
    let name = match &request.name {
        Some(raw) => validate_name(raw, "name must be 2-120 characters.")?,
        None => current.name.clone(),
    };
    let address = match &request.address {
        Some(value) => validate_optional_text(
            value.as_deref(),
            300,
            "address must be at most 300 characters.",
        )?,
        None => current.address.clone(),
    };
    let phone = match &request.phone {
        Some(value) => validate_phone(value.as_deref())?,
        None => current.phone.clone(),
    };
    let status = validate_status(
        request.status.as_deref(),
        &CAMPUS_STATUSES,
        "status must be active or inactive.",
    )?
    .unwrap_or_else(|| current.status.clone());

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE campuses SET name = $3, address = $4, phone = $5, \
             status = $6, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&campus_id)
    .bind(&center_id)
    .bind(&name)
    .bind(address.as_deref())
    .bind(phone.as_deref())
    .bind(&status)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "campus.updated",
        "campus",
        &campus_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_campus(&state.pool, &center_id, &campus_id).await?,
    ))
}

/// `DELETE /api/v1/campuses/{id}` — soft delete, refused while live
/// rooms remain so rooms never lose their campus silently.
#[utoipa::path(
    delete,
    path = "/api/v1/campuses/{id}",
    tag = "campus",
    description = "Soft-delete a campus; refused with CAMPUS_HAS_ROOMS while live rooms remain. Requires permission campuses:delete.",
    params(("id" = String, Path, description = "Campus id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_campus(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(campus_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "campuses:delete").await?;
    let center_id = require_center(&caller)?;
    let current = load_campus(&state.pool, &center_id, &campus_id).await?;
    if current.room_count > 0 {
        let mut error = ApiError::new(
            StatusCode::CONFLICT,
            "CAMPUS_HAS_ROOMS",
            "Campus still has rooms; delete or move them first.",
        );
        error.details = Some(serde_json::json!({ "roomCount": current.room_count }));
        return Err(error);
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE campuses SET deleted_at = now(), updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&campus_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "campus.deleted",
        "campus",
        &campus_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/rooms` — live rooms of the caller's center.
#[utoipa::path(
    get,
    path = "/api/v1/rooms",
    tag = "campus",
    description = "List rooms of the caller's center, paginated, filterable by campus/status/type. Requires permission rooms:read.",
    params(ListRoomsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of rooms with meta", body = Envelope<Vec<Room>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_rooms(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListRoomsQuery>,
) -> Result<Json<Envelope<Vec<Room>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "rooms:read").await?;
    let center_id = require_center(&caller)?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let search = search_pattern(query.search.as_deref());
    let status = validate_status(
        query.status.as_deref(),
        &ROOM_STATUSES,
        "status must be active, inactive or maintenance.",
    )?;
    let room_type = validate_status(
        query.room_type.as_deref(),
        &ROOM_TYPES,
        "roomType is not a supported room type.",
    )?;
    // An unknown or foreign campus filter simply matches nothing; the
    // list never reveals whether that campus exists elsewhere.
    let campus_id = query
        .campus_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && uuid::Uuid::parse_str(value).is_ok())
        .map(str::to_string);
    let campus_filter_invalid = query
        .campus_id
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty() && campus_id.is_none());
    if campus_filter_invalid {
        return Ok(Envelope::paged(Vec::new(), page_meta(page, per_page, 0)));
    }
    let filter = "WHERE r.center_id = $1::uuid AND r.deleted_at IS NULL \
         AND c.deleted_at IS NULL \
         AND ($2::text IS NULL OR r.code ILIKE $2 OR r.name ILIKE $2) \
         AND ($3::text IS NULL OR r.status = $3) \
         AND ($4::uuid IS NULL OR r.campus_id = $4::uuid) \
         AND ($5::text IS NULL OR r.room_type = $5)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM rooms r JOIN campuses c ON c.id = r.campus_id {filter}"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(status.as_deref())
    .bind(campus_id.as_deref())
    .bind(room_type.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query_as::<_, RoomRow>(sqlx::AssertSqlSafe(format!(
        "{ROOM_SELECT} {filter} ORDER BY c.code, r.code LIMIT $6 OFFSET $7"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(status.as_deref())
    .bind(campus_id.as_deref())
    .bind(room_type.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.into_iter().map(to_room).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/rooms` — creates a room in a live campus of the center.
#[utoipa::path(
    post,
    path = "/api/v1/rooms",
    tag = "campus",
    description = "Create a room in a campus of the caller's center. Requires permission rooms:create.",
    request_body = CreateRoomRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created", body = Envelope<Room>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_room(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateRoomRequest>,
) -> Result<(StatusCode, Json<Envelope<Room>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "rooms:create").await?;
    let center_id = require_center(&caller)?;
    let campus = load_campus(&state.pool, &center_id, &request.campus_id).await?;
    let code = validate_code(
        &request.code,
        "code must be 1-20 letters, digits, '-' or '_'.",
    )?;
    let name = validate_name(&request.name, "name must be 2-120 characters.")?;
    let capacity = validate_capacity(request.capacity)?;
    let room_type = validate_status(
        request.room_type.as_deref(),
        &ROOM_TYPES,
        "roomType is not a supported room type.",
    )?
    .unwrap_or_else(|| "classroom".to_string());
    let status = validate_status(
        request.status.as_deref(),
        &ROOM_STATUSES,
        "status must be active, inactive or maintenance.",
    )?
    .unwrap_or_else(|| "active".to_string());

    let mut tx = state.pool.begin().await?;
    let room_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO rooms \
             (center_id, campus_id, code, name, capacity, room_type, status) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7) RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&campus.id)
    .bind(&code)
    .bind(&name)
    .bind(capacity)
    .bind(&room_type)
    .bind(&status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "ROOM_CODE_ALREADY_EXISTS",
            "Room code is already in use in this campus.",
        ),
        _ => ApiError::from(error),
    })?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "room.created",
        "room",
        &room_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_room(&state.pool, &center_id, &room_id).await?),
    ))
}

/// `GET /api/v1/rooms/{id}` — one live room of the caller's center.
#[utoipa::path(
    get,
    path = "/api/v1/rooms/{id}",
    tag = "campus",
    description = "Get one room of the caller's center; another center's room answers ROOM_NOT_FOUND. Requires permission rooms:read.",
    params(("id" = String, Path, description = "Room id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<Room>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_room(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
) -> Result<Json<Envelope<Room>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "rooms:read").await?;
    let center_id = require_center(&caller)?;
    Ok(Envelope::ok(
        load_room(&state.pool, &center_id, &room_id).await?,
    ))
}

/// `PUT /api/v1/rooms/{id}` — partial update, including moving campus.
#[utoipa::path(
    put,
    path = "/api/v1/rooms/{id}",
    tag = "campus",
    description = "Update a room (partial; may move to another campus of the same center; code is immutable). Requires permission rooms:update.",
    params(("id" = String, Path, description = "Room id (UUID)")),
    request_body = UpdateRoomRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<Room>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_room(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    Json(request): Json<UpdateRoomRequest>,
) -> Result<Json<Envelope<Room>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "rooms:update").await?;
    let center_id = require_center(&caller)?;
    let current = load_room(&state.pool, &center_id, &room_id).await?;
    let campus_id = match &request.campus_id {
        Some(raw) => load_campus(&state.pool, &center_id, raw).await?.id,
        None => current.campus_id.clone(),
    };
    let name = match &request.name {
        Some(raw) => validate_name(raw, "name must be 2-120 characters.")?,
        None => current.name.clone(),
    };
    let capacity = validate_capacity(request.capacity.unwrap_or(current.capacity))?;
    let room_type = validate_status(
        request.room_type.as_deref(),
        &ROOM_TYPES,
        "roomType is not a supported room type.",
    )?
    .unwrap_or_else(|| current.room_type.clone());
    let status = validate_status(
        request.status.as_deref(),
        &ROOM_STATUSES,
        "status must be active, inactive or maintenance.",
    )?
    .unwrap_or_else(|| current.status.clone());

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE rooms SET campus_id = $3::uuid, name = $4, capacity = $5, \
             room_type = $6, status = $7, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&room_id)
    .bind(&center_id)
    .bind(&campus_id)
    .bind(&name)
    .bind(capacity)
    .bind(&room_type)
    .bind(&status)
    .execute(&mut *tx)
    .await
    .map_err(|error| match &error {
        // Moving into a campus that already uses this room code.
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "ROOM_CODE_ALREADY_EXISTS",
            "Room code is already in use in this campus.",
        ),
        _ => ApiError::from(error),
    })?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "room.updated",
        "room",
        &room_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_room(&state.pool, &center_id, &room_id).await?,
    ))
}

/// `DELETE /api/v1/rooms/{id}` — soft delete.
#[utoipa::path(
    delete,
    path = "/api/v1/rooms/{id}",
    tag = "campus",
    description = "Soft-delete a room. Requires permission rooms:delete.",
    params(("id" = String, Path, description = "Room id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_room(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "rooms:delete").await?;
    let center_id = require_center(&caller)?;
    load_room(&state.pool, &center_id, &room_id).await?;
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE rooms SET deleted_at = now(), updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&room_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "room.deleted",
        "room",
        &room_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_normalize_to_uppercase_and_reject_bad_shapes() {
        assert_eq!(validate_code(" cs1 ", "code").unwrap(), "CS1");
        assert_eq!(validate_code("p-101_a", "code").unwrap(), "P-101_A");
        assert!(validate_code("", "code").is_err());
        assert!(validate_code("cơ sở 1", "code").is_err());
        assert!(validate_code(&"A".repeat(21), "code").is_err());
    }

    #[test]
    fn phones_normalize_vietnamese_forms() {
        assert_eq!(
            validate_phone(Some("+84 912 345 678")).unwrap().as_deref(),
            Some("0912345678")
        );
        assert_eq!(
            validate_phone(Some("024.1234.5678")).unwrap().as_deref(),
            Some("02412345678")
        );
        assert_eq!(validate_phone(Some("  ")).unwrap(), None);
        assert_eq!(validate_phone(None).unwrap(), None);
        assert!(validate_phone(Some("12345")).is_err());
        assert!(validate_phone(Some("09123456789")).is_err());
    }

    #[test]
    fn statuses_and_capacity_are_allowlisted() {
        assert_eq!(
            validate_status(Some(" Active "), &CAMPUS_STATUSES, "status")
                .unwrap()
                .as_deref(),
            Some("active")
        );
        assert!(validate_status(Some("maintenance"), &CAMPUS_STATUSES, "status").is_err());
        assert!(validate_status(Some("gym"), &ROOM_TYPES, "roomType").is_err());
        assert!(validate_capacity(0).is_err());
        assert!(validate_capacity(1001).is_err());
        assert_eq!(validate_capacity(40).unwrap(), 40);
    }
}
