//! SQL repository for the campus map
//! (feature 76): every query is scoped by the
//! caller's `center_id`, and writes run inside
//! the service transaction together with their
//! audit rows. Campuses and rooms master data
//! are only read to validate links.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

/// One map point of a campus.
#[derive(Debug, Clone)]
pub struct PointRow {
    pub id: String,
    pub campus_id: String,
    pub campus_name: Option<String>,
    pub room_id: Option<String>,
    pub room_name: Option<String>,
    pub code: String,
    pub name: String,
    pub kind: String,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub address: Option<String>,
    pub floor_label: Option<String>,
    pub opens_at: Option<String>,
    pub closes_at: Option<String>,
    pub opening_days: Option<String>,
    pub directions_note: Option<String>,
    pub external_map_url: Option<String>,
    pub is_public: bool,
    pub sort_order: i32,
    pub status: String,
    pub routes_total: i64,
    pub published_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One route between two map points.
#[derive(Debug, Clone)]
pub struct RouteRow {
    pub id: String,
    pub from_point_id: String,
    pub from_point_name: Option<String>,
    pub to_point_id: String,
    pub to_point_name: Option<String>,
    pub title: String,
    pub mode: String,
    pub distance_meters: Option<i32>,
    pub duration_minutes: Option<i32>,
    pub steps: Option<String>,
    pub status: String,
    pub published_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Registry counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub points_total: i64,
    pub points_published: i64,
    pub points_draft: i64,
    pub points_archived: i64,
    pub points_public: i64,
    pub points_with_coordinates: i64,
    pub routes_total: i64,
    pub routes_published: i64,
    pub campuses_with_points: i64,
    pub latest_point_at: Option<String>,
}

const POINT_COLUMNS: &str = "p.id::text AS id, \
    p.campus_id::text AS campus_id, c.name AS campus_name, \
    p.room_id::text AS room_id, r.name AS room_name, \
    p.code, p.name, p.kind, p.latitude, p.longitude, \
    p.address, p.floor_label, p.opens_at, p.closes_at, \
    p.opening_days, p.directions_note, p.external_map_url, \
    p.is_public, p.sort_order, p.status, \
    (SELECT count(*) FROM campus_routes rt \
     WHERE (rt.from_point_id = p.id OR rt.to_point_id = p.id) \
       AND rt.deleted_at IS NULL) AS routes_total, \
    p.published_at::text AS published_at, \
    u.full_name AS created_by_name, \
    p.created_at::text AS created_at, \
    p.updated_at::text AS updated_at";

const POINT_FROM: &str = "FROM campus_map_points p \
    LEFT JOIN campuses c ON c.id = p.campus_id \
    LEFT JOIN rooms r ON r.id = p.room_id \
    LEFT JOIN users u ON u.id = p.created_by";

const ROUTE_COLUMNS: &str = "rt.id::text AS id, \
    rt.from_point_id::text AS from_point_id, \
    fp.name AS from_point_name, \
    rt.to_point_id::text AS to_point_id, \
    tp.name AS to_point_name, \
    rt.title, rt.mode, rt.distance_meters, \
    rt.duration_minutes, rt.steps, rt.status, \
    rt.published_at::text AS published_at, \
    u.full_name AS created_by_name, \
    rt.created_at::text AS created_at, \
    rt.updated_at::text AS updated_at";

const ROUTE_FROM: &str = "FROM campus_routes rt \
    LEFT JOIN campus_map_points fp ON fp.id = rt.from_point_id \
    LEFT JOIN campus_map_points tp ON tp.id = rt.to_point_id \
    LEFT JOIN users u ON u.id = rt.created_by";

fn point_from_row(row: &sqlx::postgres::PgRow) -> Result<PointRow, ApiError> {
    Ok(PointRow {
        id: row.try_get("id")?,
        campus_id: row.try_get("campus_id")?,
        campus_name: row.try_get("campus_name")?,
        room_id: row.try_get("room_id")?,
        room_name: row.try_get("room_name")?,
        code: row.try_get("code")?,
        name: row.try_get("name")?,
        kind: row.try_get("kind")?,
        latitude: row.try_get("latitude")?,
        longitude: row.try_get("longitude")?,
        address: row.try_get("address")?,
        floor_label: row.try_get("floor_label")?,
        opens_at: row.try_get("opens_at")?,
        closes_at: row.try_get("closes_at")?,
        opening_days: row.try_get("opening_days")?,
        directions_note: row.try_get("directions_note")?,
        external_map_url: row.try_get("external_map_url")?,
        is_public: row.try_get("is_public")?,
        sort_order: row.try_get("sort_order")?,
        status: row.try_get("status")?,
        routes_total: row.try_get("routes_total")?,
        published_at: row.try_get("published_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn route_from_row(row: &sqlx::postgres::PgRow) -> Result<RouteRow, ApiError> {
    Ok(RouteRow {
        id: row.try_get("id")?,
        from_point_id: row.try_get("from_point_id")?,
        from_point_name: row.try_get("from_point_name")?,
        to_point_id: row.try_get("to_point_id")?,
        to_point_name: row.try_get("to_point_name")?,
        title: row.try_get("title")?,
        mode: row.try_get("mode")?,
        distance_meters: row.try_get("distance_meters")?,
        duration_minutes: row.try_get("duration_minutes")?,
        steps: row.try_get("steps")?,
        status: row.try_get("status")?,
        published_at: row.try_get("published_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Whether the campus exists live in this
/// center.
pub async fn campus_in_center(
    pool: &PgPool,
    center_id: &str,
    campus_id: &str,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM campuses \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(campus_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

/// The campus a live room of this center
/// belongs to, when the room exists.
pub async fn room_campus(
    pool: &PgPool,
    center_id: &str,
    room_id: &str,
) -> Result<Option<String>, ApiError> {
    let campus_id: Option<String> = sqlx::query_scalar(
        "SELECT campus_id::text FROM rooms \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(room_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    Ok(campus_id)
}

/// Whether another live point of this center
/// already uses the code.
pub async fn code_taken(
    pool: &PgPool,
    center_id: &str,
    code: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM campus_map_points \
         WHERE center_id = $1::uuid AND code = $2 \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR id <> $3::uuid)",
    )
    .bind(center_id)
    .bind(code)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_points(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    campus_id: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PointRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM campus_map_points \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR campus_id = $3::uuid)",
    )
    .bind(center_id)
    .bind(status)
    .bind(campus_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {POINT_COLUMNS} {POINT_FROM} \
         WHERE p.center_id = $1::uuid AND p.deleted_at IS NULL \
           AND ($2::text IS NULL OR p.status = $2) \
           AND ($3::text IS NULL OR p.campus_id = $3::uuid) \
         ORDER BY p.sort_order ASC, p.created_at DESC, p.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(status)
    .bind(campus_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut points = Vec::with_capacity(rows.len());
    for row in &rows {
        points.push(point_from_row(row)?);
    }
    Ok((points, total))
}

pub async fn get_point(
    pool: &PgPool,
    center_id: &str,
    point_id: &str,
) -> Result<Option<PointRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {POINT_COLUMNS} {POINT_FROM} \
         WHERE p.id = $1::uuid AND p.center_id = $2::uuid \
           AND p.deleted_at IS NULL"
    )))
    .bind(point_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(point_from_row).transpose()
}

/// Validated point fields ready to persist.
pub struct PointFields {
    pub campus_id: String,
    pub room_id: Option<String>,
    pub code: String,
    pub name: String,
    pub kind: String,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub address: Option<String>,
    pub floor_label: Option<String>,
    pub opens_at: Option<String>,
    pub closes_at: Option<String>,
    pub opening_days: Option<String>,
    pub directions_note: Option<String>,
    pub external_map_url: Option<String>,
    pub is_public: bool,
    pub sort_order: i32,
}

pub async fn insert_point_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &PointFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO campus_map_points \
             (center_id, campus_id, room_id, code, name, kind, \
              latitude, longitude, address, floor_label, \
              opens_at, closes_at, opening_days, \
              directions_note, external_map_url, is_public, \
              sort_order, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, \
                 $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                 $16, $17, $18::uuid, $18::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.campus_id)
    .bind(&fields.room_id)
    .bind(&fields.code)
    .bind(&fields.name)
    .bind(&fields.kind)
    .bind(fields.latitude)
    .bind(fields.longitude)
    .bind(&fields.address)
    .bind(&fields.floor_label)
    .bind(&fields.opens_at)
    .bind(&fields.closes_at)
    .bind(&fields.opening_days)
    .bind(&fields.directions_note)
    .bind(&fields.external_map_url)
    .bind(fields.is_public)
    .bind(fields.sort_order)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_point_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    point_id: &str,
    fields: &PointFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE campus_map_points SET \
             campus_id = $3::uuid, room_id = $4::uuid, \
             code = $5, name = $6, kind = $7, \
             latitude = $8, longitude = $9, address = $10, \
             floor_label = $11, opens_at = $12, \
             closes_at = $13, opening_days = $14, \
             directions_note = $15, external_map_url = $16, \
             is_public = $17, sort_order = $18, \
             updated_at = now(), updated_by = $19::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(point_id)
    .bind(center_id)
    .bind(&fields.campus_id)
    .bind(&fields.room_id)
    .bind(&fields.code)
    .bind(&fields.name)
    .bind(&fields.kind)
    .bind(fields.latitude)
    .bind(fields.longitude)
    .bind(&fields.address)
    .bind(&fields.floor_label)
    .bind(&fields.opens_at)
    .bind(&fields.closes_at)
    .bind(&fields.opening_days)
    .bind(&fields.directions_note)
    .bind(&fields.external_map_url)
    .bind(fields.is_public)
    .bind(fields.sort_order)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one point row and returns its status.
pub async fn lock_point_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    point_id: &str,
) -> Result<Option<String>, ApiError> {
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM campus_map_points \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(point_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(status)
}

pub async fn set_point_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    point_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE campus_map_points SET status = $3, \
             published_at = CASE WHEN $3 = 'published' \
                 THEN now() ELSE published_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(point_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_point_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    point_id: &str,
) -> Result<(), ApiError> {
    // Routes touching the point retire with it
    // so the directions lookup never resolves to
    // a deleted point.
    sqlx::query(
        "UPDATE campus_routes SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE center_id = $2::uuid AND deleted_at IS NULL \
           AND (from_point_id = $1::uuid \
                OR to_point_id = $1::uuid)",
    )
    .bind(point_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE campus_map_points SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(point_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn list_routes(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RouteRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM campus_routes \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2)",
    )
    .bind(center_id)
    .bind(status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ROUTE_COLUMNS} {ROUTE_FROM} \
         WHERE rt.center_id = $1::uuid AND rt.deleted_at IS NULL \
           AND ($2::text IS NULL OR rt.status = $2) \
         ORDER BY rt.created_at DESC, rt.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut routes = Vec::with_capacity(rows.len());
    for row in &rows {
        routes.push(route_from_row(row)?);
    }
    Ok((routes, total))
}

pub async fn get_route(
    pool: &PgPool,
    center_id: &str,
    route_id: &str,
) -> Result<Option<RouteRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ROUTE_COLUMNS} {ROUTE_FROM} \
         WHERE rt.id = $1::uuid AND rt.center_id = $2::uuid \
           AND rt.deleted_at IS NULL"
    )))
    .bind(route_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(route_from_row).transpose()
}

/// Best published route between two points in
/// either direction: shortest stated duration
/// first (unstated last), then oldest. The
/// boolean flags a route stored in the reverse
/// direction of the request.
pub async fn find_directions(
    pool: &PgPool,
    center_id: &str,
    from_point_id: &str,
    to_point_id: &str,
) -> Result<Option<(RouteRow, bool)>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ROUTE_COLUMNS}, \
            (rt.from_point_id = $3::uuid) AS is_reversed \
         {ROUTE_FROM} \
         WHERE rt.center_id = $1::uuid AND rt.deleted_at IS NULL \
           AND rt.status = 'published' \
           AND ((rt.from_point_id = $2::uuid \
                 AND rt.to_point_id = $3::uuid) \
             OR (rt.from_point_id = $3::uuid \
                 AND rt.to_point_id = $2::uuid)) \
         ORDER BY rt.duration_minutes ASC NULLS LAST, \
                  rt.created_at ASC, rt.id ASC \
         LIMIT 1"
    )))
    .bind(center_id)
    .bind(from_point_id)
    .bind(to_point_id)
    .fetch_optional(pool)
    .await?;
    match row {
        None => Ok(None),
        Some(row) => {
            let is_reversed: bool = row.try_get("is_reversed")?;
            Ok(Some((route_from_row(&row)?, is_reversed)))
        }
    }
}

/// Validated route fields ready to persist.
pub struct RouteFields {
    pub from_point_id: String,
    pub to_point_id: String,
    pub title: String,
    pub mode: String,
    pub distance_meters: Option<i32>,
    pub duration_minutes: Option<i32>,
    pub steps: Option<String>,
}

pub async fn insert_route_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &RouteFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO campus_routes \
             (center_id, from_point_id, to_point_id, title, \
              mode, distance_meters, duration_minutes, steps, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, $7, \
                 $8, $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.from_point_id)
    .bind(&fields.to_point_id)
    .bind(&fields.title)
    .bind(&fields.mode)
    .bind(fields.distance_meters)
    .bind(fields.duration_minutes)
    .bind(&fields.steps)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_route_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    route_id: &str,
    fields: &RouteFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE campus_routes SET \
             from_point_id = $3::uuid, to_point_id = $4::uuid, \
             title = $5, mode = $6, distance_meters = $7, \
             duration_minutes = $8, steps = $9, \
             updated_at = now(), updated_by = $10::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(route_id)
    .bind(center_id)
    .bind(&fields.from_point_id)
    .bind(&fields.to_point_id)
    .bind(&fields.title)
    .bind(&fields.mode)
    .bind(fields.distance_meters)
    .bind(fields.duration_minutes)
    .bind(&fields.steps)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one route row and returns its status.
pub async fn lock_route_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    route_id: &str,
) -> Result<Option<String>, ApiError> {
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM campus_routes \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(route_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(status)
}

pub async fn set_route_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    route_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE campus_routes SET status = $3, \
             published_at = CASE WHEN $3 = 'published' \
                 THEN now() ELSE published_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(route_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_route_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    route_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE campus_routes SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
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

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM campus_map_points \
            WHERE center_id = $1::uuid AND deleted_at IS NULL) \
               AS points_total, \
           (SELECT count(*) FROM campus_map_points \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'published') AS points_published, \
           (SELECT count(*) FROM campus_map_points \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'draft') AS points_draft, \
           (SELECT count(*) FROM campus_map_points \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'archived') AS points_archived, \
           (SELECT count(*) FROM campus_map_points \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND is_public) AS points_public, \
           (SELECT count(*) FROM campus_map_points \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND latitude IS NOT NULL) \
               AS points_with_coordinates, \
           (SELECT count(*) FROM campus_routes \
            WHERE center_id = $1::uuid AND deleted_at IS NULL) \
               AS routes_total, \
           (SELECT count(*) FROM campus_routes \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'published') AS routes_published, \
           (SELECT count(DISTINCT campus_id) \
            FROM campus_map_points \
            WHERE center_id = $1::uuid AND deleted_at IS NULL) \
               AS campuses_with_points, \
           (SELECT max(created_at)::text FROM campus_map_points \
            WHERE center_id = $1::uuid AND deleted_at IS NULL) \
               AS latest_point_at",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        points_total: row.try_get("points_total")?,
        points_published: row.try_get("points_published")?,
        points_draft: row.try_get("points_draft")?,
        points_archived: row.try_get("points_archived")?,
        points_public: row.try_get("points_public")?,
        points_with_coordinates: row.try_get("points_with_coordinates")?,
        routes_total: row.try_get("routes_total")?,
        routes_published: row.try_get("routes_published")?,
        campuses_with_points: row.try_get("campuses_with_points")?,
        latest_point_at: row.try_get("latest_point_at")?,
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
