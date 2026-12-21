//! HTTP handlers for the campus map
//! (feature 76): managers state map points on
//! the existing campuses and rooms and routes
//! between points; staff read points, routes,
//! the directions lookup and the external
//! reference link. The service layer owns
//! validation and lifecycles; these handlers
//! authenticate, check the permission plus a
//! matrix role and center scope, and map DTOs.
//!
//! RBAC: `campus_map:read` for `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER`, `CLASS_COORDINATOR`,
//! `TEACHER` and `TA`; `campus_map:manage` for
//! `SUPER_ADMIN` and `ACADEMIC_MANAGER`. No
//! paid map API is called and nobody is
//! tracked in this slice. Audit rows carry
//! kinds, statuses and counts only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::campus_map::repository::{PointRow, RouteRow, SummaryRow};
use crate::modules::campus_map::service::{self, Caller, PointInput, RouteInput};

/// Roles that may read the campus map; the
/// service narrows management writes to
/// `SUPER_ADMIN` and `ACADEMIC_MANAGER`.
const READER_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One map point of a campus.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CampusMapPoint {
    pub id: String,
    pub campus_id: String,
    pub campus_name: Option<String>,
    pub room_id: Option<String>,
    pub room_name: Option<String>,
    pub code: String,
    pub name: String,
    /// `entrance`, `reception`,
    /// `classroom_block`, `parking`, `canteen`,
    /// `library`, `office`, `sports`, `medical`
    /// or `other`.
    pub kind: String,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub address: Option<String>,
    pub floor_label: Option<String>,
    /// `HH:MM` opening time, paired with
    /// `closesAt`.
    pub opens_at: Option<String>,
    pub closes_at: Option<String>,
    pub opening_days: Option<String>,
    pub directions_note: Option<String>,
    pub external_map_url: Option<String>,
    /// Stored for a future public page; nothing
    /// is served publicly yet.
    pub is_public: bool,
    pub sort_order: i32,
    /// `draft`, `published` or `archived`.
    pub status: String,
    pub routes_total: i64,
    pub published_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<PointRow> for CampusMapPoint {
    fn from(row: PointRow) -> Self {
        Self {
            id: row.id,
            campus_id: row.campus_id,
            campus_name: row.campus_name,
            room_id: row.room_id,
            room_name: row.room_name,
            code: row.code,
            name: row.name,
            kind: row.kind,
            latitude: row.latitude,
            longitude: row.longitude,
            address: row.address,
            floor_label: row.floor_label,
            opens_at: row.opens_at,
            closes_at: row.closes_at,
            opening_days: row.opening_days,
            directions_note: row.directions_note,
            external_map_url: row.external_map_url,
            is_public: row.is_public,
            sort_order: row.sort_order,
            status: row.status,
            routes_total: row.routes_total,
            published_at: row.published_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one map point.
/// Coordinates and opening hours each come as
/// a pair; the external map URL must be https
/// without credentials.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CampusMapPointRequest {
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

impl From<CampusMapPointRequest> for PointInput {
    fn from(request: CampusMapPointRequest) -> Self {
        Self {
            campus_id: request.campus_id,
            room_id: request.room_id,
            code: request.code,
            name: request.name,
            kind: request.kind,
            latitude: request.latitude,
            longitude: request.longitude,
            address: request.address,
            floor_label: request.floor_label,
            opens_at: request.opens_at,
            closes_at: request.closes_at,
            opening_days: request.opening_days,
            directions_note: request.directions_note,
            external_map_url: request.external_map_url,
            is_public: request.is_public,
            sort_order: request.sort_order,
        }
    }
}

/// One route between two map points.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CampusRoute {
    pub id: String,
    pub from_point_id: String,
    pub from_point_name: Option<String>,
    pub to_point_id: String,
    pub to_point_name: Option<String>,
    pub title: String,
    /// `walk`, `drive`, `bus` or `bicycle`.
    pub mode: String,
    pub distance_meters: Option<i32>,
    pub duration_minutes: Option<i32>,
    /// Step-by-step directions, one step per
    /// line.
    pub steps: Option<String>,
    /// `draft`, `published` or `archived`.
    pub status: String,
    pub published_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<RouteRow> for CampusRoute {
    fn from(row: RouteRow) -> Self {
        Self {
            id: row.id,
            from_point_id: row.from_point_id,
            from_point_name: row.from_point_name,
            to_point_id: row.to_point_id,
            to_point_name: row.to_point_name,
            title: row.title,
            mode: row.mode,
            distance_meters: row.distance_meters,
            duration_minutes: row.duration_minutes,
            steps: row.steps,
            status: row.status,
            published_at: row.published_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one route between two
/// points of the center.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CampusRouteRequest {
    pub from_point_id: String,
    pub to_point_id: String,
    pub title: String,
    pub mode: Option<String>,
    pub distance_meters: Option<i32>,
    pub duration_minutes: Option<i32>,
    pub steps: Option<String>,
}

impl From<CampusRouteRequest> for RouteInput {
    fn from(request: CampusRouteRequest) -> Self {
        Self {
            from_point_id: request.from_point_id,
            to_point_id: request.to_point_id,
            title: request.title,
            mode: request.mode,
            distance_meters: request.distance_meters,
            duration_minutes: request.duration_minutes,
            steps: request.steps,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct PointListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub campus_id: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct RouteListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct DirectionsQuery {
    pub from_point_id: String,
    pub to_point_id: String,
}

/// Directions answer for one point pair.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CampusDirections {
    pub route: CampusRoute,
    /// True when the stored route runs opposite
    /// to the requested direction; steps read
    /// as stored.
    pub is_reversed: bool,
    pub from_point: CampusMapPoint,
    pub to_point: CampusMapPoint,
}

/// External reference link for one point.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMapLink {
    pub point_id: String,
    pub url: String,
    /// `stated_url`, `coordinates` or
    /// `address`.
    pub source: String,
}

/// Registry counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CampusMapSummary {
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

impl From<SummaryRow> for CampusMapSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            points_total: row.points_total,
            points_published: row.points_published,
            points_draft: row.points_draft,
            points_archived: row.points_archived,
            points_public: row.points_public,
            points_with_coordinates: row.points_with_coordinates,
            routes_total: row.routes_total,
            routes_published: row.routes_published,
            campuses_with_points: row.campuses_with_points,
            latest_point_at: row.latest_point_at,
        }
    }
}

// ---------------------------------------------------------------------
// Authorization
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

/// Permission plus matrix role plus center scope:
/// the permission alone (custom role) reaches
/// nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<Caller, ApiError> {
    let authorized: Authorized = rbac::require_permission(state, headers, permission).await?;
    let center_id = authorized
        .center_id()
        .map(str::to_string)
        .ok_or_else(permission_denied)?;
    let roles = sqlx::query_scalar::<_, String>(
        "SELECT r.code FROM user_roles ur \
         JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1::uuid",
    )
    .bind(authorized.user_id())
    .fetch_all(&state.pool)
    .await?;
    if !roles
        .iter()
        .any(|role| READER_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        user_id: authorized.user_id().to_string(),
        center_id,
        roles,
    })
}

// ---------------------------------------------------------------------
// Points
// ---------------------------------------------------------------------

/// `GET /api/v1/campus-map/points`.
#[utoipa::path(
    get,
    path = "/api/v1/campus-map/points",
    tag = "campus-map",
    description = "List campus map points by sort order, optionally filtered by status and campus. Requires permission campus_map:read.",
    params(PointListQuery),
    responses((status = 200, description = "Map point page", body = Envelope<Vec<CampusMapPoint>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_points(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<PointListQuery>,
) -> Result<Json<Envelope<Vec<CampusMapPoint>>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (points, total) = service::list_points(
        &state.pool,
        &caller,
        query.status.as_deref(),
        query.campus_id.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        points.into_iter().map(CampusMapPoint::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/campus-map/points`.
#[utoipa::path(
    post,
    path = "/api/v1/campus-map/points",
    tag = "campus-map",
    description = "Create one draft map point on a campus of the center, optionally linked to a room of the same campus. A taken code answers 409 CAMPUS_MAP_CODE_ALREADY_EXISTS. Requires permission campus_map:manage.",
    request_body = CampusMapPointRequest,
    responses((status = 201, description = "Created map point", body = Envelope<CampusMapPoint>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_point(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CampusMapPointRequest>,
) -> Result<(StatusCode, Json<Envelope<CampusMapPoint>>), ApiError> {
    let caller = authorize(&state, &headers, "campus_map:manage").await?;
    let point = service::create_point(&state.pool, &caller, PointInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(CampusMapPoint::from(point)),
    ))
}

/// `GET /api/v1/campus-map/points/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/campus-map/points/{id}",
    tag = "campus-map",
    description = "Get one map point; another center point answers CAMPUS_MAP_POINT_NOT_FOUND. Requires permission campus_map:read.",
    params(("id" = String, Path, description = "Map point id")),
    responses((status = 200, description = "Map point", body = Envelope<CampusMapPoint>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_point(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(point_id): Path<String>,
) -> Result<Json<Envelope<CampusMapPoint>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:read").await?;
    let point = service::get_point(&state.pool, &caller, &point_id).await?;
    Ok(Envelope::ok(CampusMapPoint::from(point)))
}

/// `PUT /api/v1/campus-map/points/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/campus-map/points/{id}",
    tag = "campus-map",
    description = "Replace one map point. Requires permission campus_map:manage.",
    params(("id" = String, Path, description = "Map point id")),
    request_body = CampusMapPointRequest,
    responses((status = 200, description = "Updated map point", body = Envelope<CampusMapPoint>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_point(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(point_id): Path<String>,
    Json(request): Json<CampusMapPointRequest>,
) -> Result<Json<Envelope<CampusMapPoint>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:manage").await?;
    let point =
        service::update_point(&state.pool, &caller, &point_id, PointInput::from(request)).await?;
    Ok(Envelope::ok(CampusMapPoint::from(point)))
}

/// `POST /api/v1/campus-map/points/{id}/publish`.
#[utoipa::path(
    post,
    path = "/api/v1/campus-map/points/{id}/publish",
    tag = "campus-map",
    description = "Publish one draft map point. Other states answer 422 CAMPUS_MAP_INVALID_TRANSITION. Requires permission campus_map:manage.",
    params(("id" = String, Path, description = "Map point id")),
    responses((status = 200, description = "Updated map point", body = Envelope<CampusMapPoint>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn publish_point(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(point_id): Path<String>,
) -> Result<Json<Envelope<CampusMapPoint>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:manage").await?;
    let point = service::set_point_status(&state.pool, &caller, &point_id, "published").await?;
    Ok(Envelope::ok(CampusMapPoint::from(point)))
}

/// `POST /api/v1/campus-map/points/{id}/archive`.
#[utoipa::path(
    post,
    path = "/api/v1/campus-map/points/{id}/archive",
    tag = "campus-map",
    description = "Archive one published map point. Other states answer 422 CAMPUS_MAP_INVALID_TRANSITION. Requires permission campus_map:manage.",
    params(("id" = String, Path, description = "Map point id")),
    responses((status = 200, description = "Updated map point", body = Envelope<CampusMapPoint>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn archive_point(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(point_id): Path<String>,
) -> Result<Json<Envelope<CampusMapPoint>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:manage").await?;
    let point = service::set_point_status(&state.pool, &caller, &point_id, "archived").await?;
    Ok(Envelope::ok(CampusMapPoint::from(point)))
}

/// `POST /api/v1/campus-map/points/{id}/restore`.
#[utoipa::path(
    post,
    path = "/api/v1/campus-map/points/{id}/restore",
    tag = "campus-map",
    description = "Restore one archived map point to draft. Other states answer 422 CAMPUS_MAP_INVALID_TRANSITION. Requires permission campus_map:manage.",
    params(("id" = String, Path, description = "Map point id")),
    responses((status = 200, description = "Updated map point", body = Envelope<CampusMapPoint>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn restore_point(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(point_id): Path<String>,
) -> Result<Json<Envelope<CampusMapPoint>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:manage").await?;
    let point = service::set_point_status(&state.pool, &caller, &point_id, "draft").await?;
    Ok(Envelope::ok(CampusMapPoint::from(point)))
}

/// `DELETE /api/v1/campus-map/points/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/campus-map/points/{id}",
    tag = "campus-map",
    description = "Soft-delete one draft or archived map point together with its routes; a published point must be archived first. Requires permission campus_map:manage.",
    params(("id" = String, Path, description = "Map point id")),
    responses((status = 200, description = "Deleted map point", body = Envelope<CampusMapPoint>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_point(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(point_id): Path<String>,
) -> Result<Json<Envelope<CampusMapPoint>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:manage").await?;
    let point = service::delete_point(&state.pool, &caller, &point_id).await?;
    Ok(Envelope::ok(CampusMapPoint::from(point)))
}

/// `GET /api/v1/campus-map/points/{id}/external-link`.
#[utoipa::path(
    get,
    path = "/api/v1/campus-map/points/{id}/external-link",
    tag = "campus-map",
    description = "External reference link for one point: the stated URL, else a search link from the coordinates, else from the address. No map service is called. A point without any location answers 422 CAMPUS_MAP_NO_LOCATION. Requires permission campus_map:read.",
    params(("id" = String, Path, description = "Map point id")),
    responses((status = 200, description = "External map link", body = Envelope<ExternalMapLink>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn external_link(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(point_id): Path<String>,
) -> Result<Json<Envelope<ExternalMapLink>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:read").await?;
    let link = service::get_external_link(&state.pool, &caller, &point_id).await?;
    Ok(Envelope::ok(ExternalMapLink {
        point_id: link.point_id,
        url: link.url,
        source: link.source,
    }))
}

// ---------------------------------------------------------------------
// Routes and directions
// ---------------------------------------------------------------------

/// `GET /api/v1/campus-map/routes`.
#[utoipa::path(
    get,
    path = "/api/v1/campus-map/routes",
    tag = "campus-map",
    description = "List campus routes, newest first, optionally filtered by status. Requires permission campus_map:read.",
    params(RouteListQuery),
    responses((status = 200, description = "Route page", body = Envelope<Vec<CampusRoute>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_routes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<RouteListQuery>,
) -> Result<Json<Envelope<Vec<CampusRoute>>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (routes, total) = service::list_routes(
        &state.pool,
        &caller,
        query.status.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        routes.into_iter().map(CampusRoute::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/campus-map/routes`.
#[utoipa::path(
    post,
    path = "/api/v1/campus-map/routes",
    tag = "campus-map",
    description = "Create one draft route between two points of the center. Requires permission campus_map:manage.",
    request_body = CampusRouteRequest,
    responses((status = 201, description = "Created route", body = Envelope<CampusRoute>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CampusRouteRequest>,
) -> Result<(StatusCode, Json<Envelope<CampusRoute>>), ApiError> {
    let caller = authorize(&state, &headers, "campus_map:manage").await?;
    let route = service::create_route(&state.pool, &caller, RouteInput::from(request)).await?;
    Ok((StatusCode::CREATED, Envelope::ok(CampusRoute::from(route))))
}

/// `GET /api/v1/campus-map/routes/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/campus-map/routes/{id}",
    tag = "campus-map",
    description = "Get one route; another center route answers CAMPUS_ROUTE_NOT_FOUND. Requires permission campus_map:read.",
    params(("id" = String, Path, description = "Route id")),
    responses((status = 200, description = "Route", body = Envelope<CampusRoute>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
) -> Result<Json<Envelope<CampusRoute>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:read").await?;
    let route = service::get_route(&state.pool, &caller, &route_id).await?;
    Ok(Envelope::ok(CampusRoute::from(route)))
}

/// `PUT /api/v1/campus-map/routes/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/campus-map/routes/{id}",
    tag = "campus-map",
    description = "Replace one route. Requires permission campus_map:manage.",
    params(("id" = String, Path, description = "Route id")),
    request_body = CampusRouteRequest,
    responses((status = 200, description = "Updated route", body = Envelope<CampusRoute>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
    Json(request): Json<CampusRouteRequest>,
) -> Result<Json<Envelope<CampusRoute>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:manage").await?;
    let route =
        service::update_route(&state.pool, &caller, &route_id, RouteInput::from(request)).await?;
    Ok(Envelope::ok(CampusRoute::from(route)))
}

/// `POST /api/v1/campus-map/routes/{id}/publish`.
#[utoipa::path(
    post,
    path = "/api/v1/campus-map/routes/{id}/publish",
    tag = "campus-map",
    description = "Publish one draft route so it answers the directions lookup. Other states answer 422 CAMPUS_MAP_INVALID_TRANSITION. Requires permission campus_map:manage.",
    params(("id" = String, Path, description = "Route id")),
    responses((status = 200, description = "Updated route", body = Envelope<CampusRoute>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn publish_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
) -> Result<Json<Envelope<CampusRoute>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:manage").await?;
    let route = service::set_route_status(&state.pool, &caller, &route_id, "published").await?;
    Ok(Envelope::ok(CampusRoute::from(route)))
}

/// `POST /api/v1/campus-map/routes/{id}/archive`.
#[utoipa::path(
    post,
    path = "/api/v1/campus-map/routes/{id}/archive",
    tag = "campus-map",
    description = "Archive one published route. Other states answer 422 CAMPUS_MAP_INVALID_TRANSITION. Requires permission campus_map:manage.",
    params(("id" = String, Path, description = "Route id")),
    responses((status = 200, description = "Updated route", body = Envelope<CampusRoute>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn archive_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
) -> Result<Json<Envelope<CampusRoute>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:manage").await?;
    let route = service::set_route_status(&state.pool, &caller, &route_id, "archived").await?;
    Ok(Envelope::ok(CampusRoute::from(route)))
}

/// `POST /api/v1/campus-map/routes/{id}/restore`.
#[utoipa::path(
    post,
    path = "/api/v1/campus-map/routes/{id}/restore",
    tag = "campus-map",
    description = "Restore one archived route to draft. Other states answer 422 CAMPUS_MAP_INVALID_TRANSITION. Requires permission campus_map:manage.",
    params(("id" = String, Path, description = "Route id")),
    responses((status = 200, description = "Updated route", body = Envelope<CampusRoute>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn restore_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
) -> Result<Json<Envelope<CampusRoute>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:manage").await?;
    let route = service::set_route_status(&state.pool, &caller, &route_id, "draft").await?;
    Ok(Envelope::ok(CampusRoute::from(route)))
}

/// `DELETE /api/v1/campus-map/routes/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/campus-map/routes/{id}",
    tag = "campus-map",
    description = "Soft-delete one draft or archived route; a published route must be archived first. Requires permission campus_map:manage.",
    params(("id" = String, Path, description = "Route id")),
    responses((status = 200, description = "Deleted route", body = Envelope<CampusRoute>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
) -> Result<Json<Envelope<CampusRoute>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:manage").await?;
    let route = service::delete_route(&state.pool, &caller, &route_id).await?;
    Ok(Envelope::ok(CampusRoute::from(route)))
}

/// `GET /api/v1/campus-map/directions`.
#[utoipa::path(
    get,
    path = "/api/v1/campus-map/directions",
    tag = "campus-map",
    description = "Directions between two points: the best published route in either direction, flagged when stored reversed. No published route answers CAMPUS_ROUTE_NOT_FOUND. Requires permission campus_map:read.",
    params(DirectionsQuery),
    responses((status = 200, description = "Directions", body = Envelope<CampusDirections>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn directions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<DirectionsQuery>,
) -> Result<Json<Envelope<CampusDirections>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:read").await?;
    let result = service::directions(
        &state.pool,
        &caller,
        &query.from_point_id,
        &query.to_point_id,
    )
    .await?;
    Ok(Envelope::ok(CampusDirections {
        route: CampusRoute::from(result.route),
        is_reversed: result.is_reversed,
        from_point: CampusMapPoint::from(result.from_point),
        to_point: CampusMapPoint::from(result.to_point),
    }))
}

/// `GET /api/v1/campus-map/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/campus-map/summary",
    tag = "campus-map",
    description = "Registry counts for the summary cards. Requires permission campus_map:read.",
    responses((status = 200, description = "Campus map summary", body = Envelope<CampusMapSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn campus_map_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<CampusMapSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "campus_map:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(CampusMapSummary::from(summary)))
}
