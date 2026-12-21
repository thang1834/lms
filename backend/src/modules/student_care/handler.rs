//! HTTP handlers for student care services
//! (phase 9, feature 77): school-bus routes with
//! a passenger roster, boarding (meal and nap)
//! records per student per day, and medical
//! records followed until resolved or referred.
//! The service layer owns validation and the
//! lifecycles; these handlers authenticate, check
//! the permission plus a matrix role and center
//! scope, and map DTOs.
//!
//! RBAC: `transport:read`/`transport:manage`,
//! `boarding:read`/`boarding:manage` and
//! `medical:read`/`medical:manage` for
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`. Audit rows carry
//! direction/type/severity/status/counts only --
//! never names, phone numbers, dietary notes or
//! medical text.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::student_care::repository::{
    BoardingRow, MedicalRow, PassengerRow, RouteRow, SummaryRow,
};
use crate::modules::student_care::service::{
    self, BoardingInput, BoardingListQuery, Caller, MedicalInput, MedicalListQuery, PassengerInput,
    RouteInput, RouteListQuery,
};

/// Roles that may read or manage care registers.
const OPERATOR_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One passenger line of a route roster.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PassengerRequest {
    pub student_name: String,
    pub student_code: Option<String>,
    pub pickup_point: String,
    pub guardian_phone: Option<String>,
    pub note: Option<String>,
}

impl From<PassengerRequest> for PassengerInput {
    fn from(request: PassengerRequest) -> Self {
        Self {
            student_name: request.student_name,
            student_code: request.student_code,
            pickup_point: request.pickup_point,
            guardian_phone: request.guardian_phone,
            note: request.note,
        }
    }
}

/// Create one draft school-bus route with roster.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateRouteRequest {
    pub name: String,
    /// `pickup`, `dropoff` or `round_trip`
    /// (default).
    pub direction: Option<String>,
    pub vehicle_plate: Option<String>,
    pub driver_name: Option<String>,
    pub driver_phone: Option<String>,
    /// Vehicle seats, 1-100 (default 16).
    pub capacity: Option<i32>,
    /// Departure time `HH:MM` (24-hour).
    pub departure_time: Option<String>,
    pub note: Option<String>,
    /// At most 100 passengers, in pickup order;
    /// the roster must fit the capacity.
    pub passengers: Option<Vec<PassengerRequest>>,
}

/// Record one passenger outcome.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PassengerStatusRequest {
    /// `registered`, `boarded`, `dropped`,
    /// `absent` or `cancelled`.
    pub status: String,
}

/// One school-bus route.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TransportRoute {
    pub id: String,
    pub name: String,
    pub direction: String,
    pub vehicle_plate: Option<String>,
    pub driver_name: Option<String>,
    pub driver_phone: Option<String>,
    pub capacity: i32,
    pub departure_time: Option<String>,
    /// `draft`, `active`, `suspended` or
    /// `archived`.
    pub status: String,
    pub note: Option<String>,
    /// Non-cancelled passengers holding a seat.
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

impl From<RouteRow> for TransportRoute {
    fn from(row: RouteRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            direction: row.direction,
            vehicle_plate: row.vehicle_plate,
            driver_name: row.driver_name,
            driver_phone: row.driver_phone,
            capacity: row.capacity,
            departure_time: row.departure_time,
            status: row.status,
            note: row.note,
            passenger_count: row.passenger_count,
            boarded_count: row.boarded_count,
            dropped_count: row.dropped_count,
            absent_count: row.absent_count,
            created_by_name: row.created_by_name,
            activated_at: row.activated_at,
            archived_at: row.archived_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// One passenger of a route roster.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TransportPassenger {
    pub id: String,
    pub sequence: i32,
    pub student_name: String,
    pub student_code: Option<String>,
    pub pickup_point: String,
    pub guardian_phone: Option<String>,
    /// `registered`, `boarded`, `dropped`,
    /// `absent` or `cancelled`.
    pub status: String,
    pub note: Option<String>,
    pub boarded_at: Option<String>,
    pub dropped_at: Option<String>,
}

impl From<PassengerRow> for TransportPassenger {
    fn from(row: PassengerRow) -> Self {
        Self {
            id: row.id,
            sequence: row.sequence,
            student_name: row.student_name,
            student_code: row.student_code,
            pickup_point: row.pickup_point,
            guardian_phone: row.guardian_phone,
            status: row.status,
            note: row.note,
            boarded_at: row.boarded_at,
            dropped_at: row.dropped_at,
        }
    }
}

/// One route with its full roster.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TransportRouteDetail {
    #[serde(flatten)]
    pub route: TransportRoute,
    pub passengers: Vec<TransportPassenger>,
}

impl From<(RouteRow, Vec<PassengerRow>)> for TransportRouteDetail {
    fn from((route, passengers): (RouteRow, Vec<PassengerRow>)) -> Self {
        Self {
            route: TransportRoute::from(route),
            passengers: passengers
                .into_iter()
                .map(TransportPassenger::from)
                .collect(),
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListRoutesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub direction: Option<String>,
    pub search: Option<String>,
}

/// Create one boarding record for a student-day.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateBoardingRequest {
    pub student_name: String,
    pub student_code: Option<String>,
    /// Service day `YYYY-MM-DD`.
    pub service_date: String,
    /// `lunch` (default), `snack`,
    /// `lunch_and_snack` or `none`.
    pub meal_type: Option<String>,
    /// Nap included (default true).
    pub nap: Option<bool>,
    pub dietary_note: Option<String>,
    pub note: Option<String>,
}

/// Record one boarding outcome.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardingStatusRequest {
    /// `present`, `absent`, `completed` or
    /// `cancelled`.
    pub status: String,
}

/// One boarding (meal and nap) record.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoardingRecord {
    pub id: String,
    pub student_name: String,
    pub student_code: Option<String>,
    pub service_date: String,
    pub meal_type: String,
    pub nap: bool,
    pub dietary_note: Option<String>,
    /// `registered`, `present`, `absent`,
    /// `completed` or `cancelled`.
    pub status: String,
    pub note: Option<String>,
    pub checked_in_at: Option<String>,
    pub checked_out_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<BoardingRow> for BoardingRecord {
    fn from(row: BoardingRow) -> Self {
        Self {
            id: row.id,
            student_name: row.student_name,
            student_code: row.student_code,
            service_date: row.service_date,
            meal_type: row.meal_type,
            nap: row.nap,
            dietary_note: row.dietary_note,
            status: row.status,
            note: row.note,
            checked_in_at: row.checked_in_at,
            checked_out_at: row.checked_out_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListBoardingQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub service_date: Option<String>,
    pub search: Option<String>,
}

/// Create one open medical record.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateMedicalRequest {
    pub student_name: String,
    pub student_code: Option<String>,
    /// `health_check`, `vaccination`,
    /// `medication`, `illness`, `injury` or
    /// `other`.
    pub record_type: String,
    /// `low` (default), `medium`, `high` or
    /// `critical`.
    pub severity: Option<String>,
    /// Occurrence day `YYYY-MM-DD`.
    pub occurred_on: String,
    pub summary: String,
    pub action_taken: Option<String>,
    pub guardian_notified: Option<bool>,
    /// Follow-up day `YYYY-MM-DD`, on or after
    /// `occurredOn`.
    pub follow_up_date: Option<String>,
}

/// Move one medical record along its lifecycle.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MedicalStatusRequest {
    /// `monitoring`, `referred` or `resolved`.
    pub status: String,
}

/// One student medical record.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MedicalRecord {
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
    /// `open`, `monitoring`, `referred` or
    /// `resolved`.
    pub status: String,
    pub resolved_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<MedicalRow> for MedicalRecord {
    fn from(row: MedicalRow) -> Self {
        Self {
            id: row.id,
            student_name: row.student_name,
            student_code: row.student_code,
            record_type: row.record_type,
            severity: row.severity,
            occurred_on: row.occurred_on,
            summary: row.summary,
            action_taken: row.action_taken,
            guardian_notified: row.guardian_notified,
            follow_up_date: row.follow_up_date,
            status: row.status,
            resolved_at: row.resolved_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListMedicalQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub record_type: Option<String>,
    pub severity: Option<String>,
    pub search: Option<String>,
}

/// Care counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct StudentCareSummary {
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

impl From<SummaryRow> for StudentCareSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            routes_total: row.routes_total,
            routes_active: row.routes_active,
            routes_suspended: row.routes_suspended,
            passengers_total: row.passengers_total,
            passengers_boarded: row.passengers_boarded,
            boarding_today: row.boarding_today,
            boarding_present: row.boarding_present,
            medical_open: row.medical_open,
            medical_monitoring: row.medical_monitoring,
            medical_referred: row.medical_referred,
            medical_severe_open: row.medical_severe_open,
            latest_record_at: row.latest_record_at,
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
        .any(|role| OPERATOR_ROLES.contains(&role.as_str()))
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
// Transport handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/transport-routes` — route list.
#[utoipa::path(
    get,
    path = "/api/v1/transport-routes",
    tag = "student-care",
    description = "List school-bus routes of the caller's center (feature 77), active first by departure time, optionally filtered by status, direction and name search. Requires permission transport:read.",
    params(ListRoutesQuery),
    responses((status = 200, description = "Transport route page", body = Envelope<Vec<TransportRoute>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_routes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListRoutesQuery>,
) -> Result<Json<Envelope<Vec<TransportRoute>>>, ApiError> {
    let caller = authorize(&state, &headers, "transport:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (routes, total) = service::list_routes(
        &state.pool,
        &caller,
        RouteListQuery {
            status: query.status.as_deref(),
            direction: query.direction.as_deref(),
            search: query.search.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        routes.into_iter().map(TransportRoute::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/transport-routes` — create draft.
#[utoipa::path(
    post,
    path = "/api/v1/transport-routes",
    tag = "student-care",
    description = "Create a draft school-bus route with vehicle, driver, capacity, departure time and a passenger roster that must fit the capacity. No vehicle is tracked and no notification is sent. Requires permission transport:manage.",
    request_body = CreateRouteRequest,
    responses((status = 201, description = "Created transport route with roster", body = Envelope<TransportRouteDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateRouteRequest>,
) -> Result<(StatusCode, Json<Envelope<TransportRouteDetail>>), ApiError> {
    let caller = authorize(&state, &headers, "transport:manage").await?;
    let detail = service::create_route(
        &state.pool,
        &caller,
        RouteInput {
            name: request.name,
            direction: request.direction,
            vehicle_plate: request.vehicle_plate,
            driver_name: request.driver_name,
            driver_phone: request.driver_phone,
            capacity: request.capacity,
            departure_time: request.departure_time,
            note: request.note,
            passengers: request
                .passengers
                .unwrap_or_default()
                .into_iter()
                .map(PassengerInput::from)
                .collect(),
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(TransportRouteDetail::from(detail)),
    ))
}

/// `GET /api/v1/transport-routes/{id}` — roster.
#[utoipa::path(
    get,
    path = "/api/v1/transport-routes/{id}",
    tag = "student-care",
    description = "Get one transport route of the caller's center with its passenger roster in pickup order; another center's route answers TRANSPORT_ROUTE_NOT_FOUND. Requires permission transport:read.",
    params(("id" = String, Path, description = "Transport route id")),
    responses((status = 200, description = "Transport route with roster", body = Envelope<TransportRouteDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
) -> Result<Json<Envelope<TransportRouteDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "transport:read").await?;
    let detail = service::get_route(&state.pool, &caller, &route_id).await?;
    Ok(Envelope::ok(TransportRouteDetail::from(detail)))
}

/// `DELETE /api/v1/transport-routes/{id}` — remove.
#[utoipa::path(
    delete,
    path = "/api/v1/transport-routes/{id}",
    tag = "student-care",
    description = "Soft-delete a draft, suspended or archived transport route together with its roster; an active route answers 422 TRANSPORT_ROUTE_INVALID_TRANSITION. Requires permission transport:manage.",
    params(("id" = String, Path, description = "Transport route id")),
    responses((status = 200, description = "Deleted transport route with roster", body = Envelope<TransportRouteDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
) -> Result<Json<Envelope<TransportRouteDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "transport:manage").await?;
    let detail = service::get_route(&state.pool, &caller, &route_id).await?;
    service::delete_route(&state.pool, &caller, &route_id).await?;
    Ok(Envelope::ok(TransportRouteDetail::from(detail)))
}

/// `POST /api/v1/transport-routes/{id}/activate`.
#[utoipa::path(
    post,
    path = "/api/v1/transport-routes/{id}/activate",
    tag = "student-care",
    description = "Activate a draft or suspended transport route so passenger outcomes can be recorded. Requires permission transport:manage.",
    params(("id" = String, Path, description = "Transport route id")),
    responses((status = 200, description = "Active transport route with roster", body = Envelope<TransportRouteDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn activate_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
) -> Result<Json<Envelope<TransportRouteDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "transport:manage").await?;
    let detail = service::activate_route(&state.pool, &caller, &route_id).await?;
    Ok(Envelope::ok(TransportRouteDetail::from(detail)))
}

/// `POST /api/v1/transport-routes/{id}/suspend`.
#[utoipa::path(
    post,
    path = "/api/v1/transport-routes/{id}/suspend",
    tag = "student-care",
    description = "Suspend an active transport route. Requires permission transport:manage.",
    params(("id" = String, Path, description = "Transport route id")),
    responses((status = 200, description = "Suspended transport route with roster", body = Envelope<TransportRouteDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn suspend_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
) -> Result<Json<Envelope<TransportRouteDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "transport:manage").await?;
    let detail = service::suspend_route(&state.pool, &caller, &route_id).await?;
    Ok(Envelope::ok(TransportRouteDetail::from(detail)))
}

/// `POST /api/v1/transport-routes/{id}/archive`.
#[utoipa::path(
    post,
    path = "/api/v1/transport-routes/{id}/archive",
    tag = "student-care",
    description = "Archive a draft or suspended transport route; an active route must be suspended first. Requires permission transport:manage.",
    params(("id" = String, Path, description = "Transport route id")),
    responses((status = 200, description = "Archived transport route with roster", body = Envelope<TransportRouteDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn archive_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
) -> Result<Json<Envelope<TransportRouteDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "transport:manage").await?;
    let detail = service::archive_route(&state.pool, &caller, &route_id).await?;
    Ok(Envelope::ok(TransportRouteDetail::from(detail)))
}

/// `POST /api/v1/transport-routes/{id}/passengers`.
#[utoipa::path(
    post,
    path = "/api/v1/transport-routes/{id}/passengers",
    tag = "student-care",
    description = "Add one passenger to a draft or active route; a duplicate student answers 409 TRANSPORT_PASSENGER_ALREADY_REGISTERED and a full vehicle 422 TRANSPORT_ROUTE_FULL. Requires permission transport:manage.",
    params(("id" = String, Path, description = "Transport route id")),
    request_body = PassengerRequest,
    responses((status = 200, description = "Transport route with updated roster", body = Envelope<TransportRouteDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn add_passenger(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(route_id): Path<String>,
    Json(request): Json<PassengerRequest>,
) -> Result<Json<Envelope<TransportRouteDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "transport:manage").await?;
    let detail = service::add_passenger(
        &state.pool,
        &caller,
        &route_id,
        PassengerInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(TransportRouteDetail::from(detail)))
}

/// `POST /api/v1/transport-routes/{id}/passengers/{passengerId}/status`.
#[utoipa::path(
    post,
    path = "/api/v1/transport-routes/{id}/passengers/{passengerId}/status",
    tag = "student-care",
    description = "Record one passenger outcome (registered, boarded, dropped, absent or cancelled) while its route is active; a passenger outside the route answers TRANSPORT_PASSENGER_NOT_FOUND. Requires permission transport:manage.",
    params(("id" = String, Path, description = "Transport route id"), ("passengerId" = String, Path, description = "Passenger id")),
    request_body = PassengerStatusRequest,
    responses((status = 200, description = "Transport route with updated roster", body = Envelope<TransportRouteDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn set_passenger_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((route_id, passenger_id)): Path<(String, String)>,
    Json(request): Json<PassengerStatusRequest>,
) -> Result<Json<Envelope<TransportRouteDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "transport:manage").await?;
    let detail = service::set_passenger_status(
        &state.pool,
        &caller,
        &route_id,
        &passenger_id,
        &request.status,
    )
    .await?;
    Ok(Envelope::ok(TransportRouteDetail::from(detail)))
}

// ---------------------------------------------------------------------
// Boarding handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/boarding-records` — record list.
#[utoipa::path(
    get,
    path = "/api/v1/boarding-records",
    tag = "student-care",
    description = "List boarding meal and nap records of the caller's center (feature 77), newest day first with present students ahead, optionally filtered by status, service date and student search. Requires permission boarding:read.",
    params(ListBoardingQuery),
    responses((status = 200, description = "Boarding record page", body = Envelope<Vec<BoardingRecord>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_boarding(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListBoardingQuery>,
) -> Result<Json<Envelope<Vec<BoardingRecord>>>, ApiError> {
    let caller = authorize(&state, &headers, "boarding:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (records, total) = service::list_boarding(
        &state.pool,
        &caller,
        BoardingListQuery {
            status: query.status.as_deref(),
            service_date: query.service_date.as_deref(),
            search: query.search.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        records.into_iter().map(BoardingRecord::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/boarding-records` — register.
#[utoipa::path(
    post,
    path = "/api/v1/boarding-records",
    tag = "student-care",
    description = "Register one student for boarding (meal type, nap flag, dietary note) on one day; a second live record for the same student and day answers 409 BOARDING_RECORD_ALREADY_EXISTS. No fee is charged. Requires permission boarding:manage.",
    request_body = CreateBoardingRequest,
    responses((status = 201, description = "Created boarding record", body = Envelope<BoardingRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_boarding(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateBoardingRequest>,
) -> Result<(StatusCode, Json<Envelope<BoardingRecord>>), ApiError> {
    let caller = authorize(&state, &headers, "boarding:manage").await?;
    let record = service::create_boarding(
        &state.pool,
        &caller,
        BoardingInput {
            student_name: request.student_name,
            student_code: request.student_code,
            service_date: request.service_date,
            meal_type: request.meal_type,
            nap: request.nap,
            dietary_note: request.dietary_note,
            note: request.note,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(BoardingRecord::from(record)),
    ))
}

/// `POST /api/v1/boarding-records/{id}/status`.
#[utoipa::path(
    post,
    path = "/api/v1/boarding-records/{id}/status",
    tag = "student-care",
    description = "Move one boarding record along registered -> present -> completed or registered -> absent/cancelled; a wrong step answers 422 BOARDING_RECORD_INVALID_TRANSITION. Requires permission boarding:manage.",
    params(("id" = String, Path, description = "Boarding record id")),
    request_body = BoardingStatusRequest,
    responses((status = 200, description = "Updated boarding record", body = Envelope<BoardingRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn set_boarding_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(record_id): Path<String>,
    Json(request): Json<BoardingStatusRequest>,
) -> Result<Json<Envelope<BoardingRecord>>, ApiError> {
    let caller = authorize(&state, &headers, "boarding:manage").await?;
    let record =
        service::set_boarding_status(&state.pool, &caller, &record_id, &request.status).await?;
    Ok(Envelope::ok(BoardingRecord::from(record)))
}

/// `DELETE /api/v1/boarding-records/{id}` — remove.
#[utoipa::path(
    delete,
    path = "/api/v1/boarding-records/{id}",
    tag = "student-care",
    description = "Soft-delete a registered or cancelled boarding record; an attended day stays as history and answers 422 BOARDING_RECORD_INVALID_TRANSITION. Requires permission boarding:manage.",
    params(("id" = String, Path, description = "Boarding record id")),
    responses((status = 200, description = "Deleted boarding record", body = Envelope<BoardingRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_boarding(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(record_id): Path<String>,
) -> Result<Json<Envelope<BoardingRecord>>, ApiError> {
    let caller = authorize(&state, &headers, "boarding:manage").await?;
    let record = service::delete_boarding(&state.pool, &caller, &record_id).await?;
    Ok(Envelope::ok(BoardingRecord::from(record)))
}

// ---------------------------------------------------------------------
// Medical handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/medical-records` — record list.
#[utoipa::path(
    get,
    path = "/api/v1/medical-records",
    tag = "student-care",
    description = "List student medical records of the caller's center (feature 77), open and severe first, optionally filtered by status, record type, severity and student search. Requires permission medical:read.",
    params(ListMedicalQuery),
    responses((status = 200, description = "Medical record page", body = Envelope<Vec<MedicalRecord>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_medical(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListMedicalQuery>,
) -> Result<Json<Envelope<Vec<MedicalRecord>>>, ApiError> {
    let caller = authorize(&state, &headers, "medical:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (records, total) = service::list_medical(
        &state.pool,
        &caller,
        MedicalListQuery {
            status: query.status.as_deref(),
            record_type: query.record_type.as_deref(),
            severity: query.severity.as_deref(),
            search: query.search.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        records.into_iter().map(MedicalRecord::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/medical-records` — open record.
#[utoipa::path(
    post,
    path = "/api/v1/medical-records",
    tag = "student-care",
    description = "Open one student medical record (health check, vaccination, medication, illness, injury or other) with severity, summary, action taken, guardian-notified flag and follow-up date. No file is stored and no notification is sent. Requires permission medical:manage.",
    request_body = CreateMedicalRequest,
    responses((status = 201, description = "Created medical record", body = Envelope<MedicalRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_medical(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateMedicalRequest>,
) -> Result<(StatusCode, Json<Envelope<MedicalRecord>>), ApiError> {
    let caller = authorize(&state, &headers, "medical:manage").await?;
    let record = service::create_medical(
        &state.pool,
        &caller,
        MedicalInput {
            student_name: request.student_name,
            student_code: request.student_code,
            record_type: request.record_type,
            severity: request.severity,
            occurred_on: request.occurred_on,
            summary: request.summary,
            action_taken: request.action_taken,
            guardian_notified: request.guardian_notified,
            follow_up_date: request.follow_up_date,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(MedicalRecord::from(record)),
    ))
}

/// `POST /api/v1/medical-records/{id}/status`.
#[utoipa::path(
    post,
    path = "/api/v1/medical-records/{id}/status",
    tag = "student-care",
    description = "Move one medical record along open -> monitoring/referred -> resolved; resolved is terminal history and a wrong step answers 422 MEDICAL_RECORD_INVALID_TRANSITION. Requires permission medical:manage.",
    params(("id" = String, Path, description = "Medical record id")),
    request_body = MedicalStatusRequest,
    responses((status = 200, description = "Updated medical record", body = Envelope<MedicalRecord>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn set_medical_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(record_id): Path<String>,
    Json(request): Json<MedicalStatusRequest>,
) -> Result<Json<Envelope<MedicalRecord>>, ApiError> {
    let caller = authorize(&state, &headers, "medical:manage").await?;
    let record =
        service::set_medical_status(&state.pool, &caller, &record_id, &request.status).await?;
    Ok(Envelope::ok(MedicalRecord::from(record)))
}

/// `GET /api/v1/student-care/summary` — counts.
#[utoipa::path(
    get,
    path = "/api/v1/student-care/summary",
    tag = "student-care",
    description = "Count transport routes and boarded passengers, today's boarding registrations and present students, and open/monitoring/referred/severe medical records for the caller's center. Requires permission transport:read.",
    responses((status = 200, description = "Student care summary", body = Envelope<StudentCareSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn care_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<StudentCareSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "transport:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(StudentCareSummary::from(summary)))
}
