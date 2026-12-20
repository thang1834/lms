//! HTTP handlers for consultation and trial-lesson
//! appointments (phase 5, feature 74): admissions
//! staff schedule consultations and trial lessons,
//! confirm them, and record completion with an
//! outcome, no-show or cancellation. The service
//! layer owns validation, the staff overlap guard and
//! the lifecycle; these handlers authenticate, check
//! the permission plus a matrix role and center
//! scope, and map DTOs.
//!
//! RBAC: `appointments:read` for `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER`, `CLASS_COORDINATOR` and
//! `TEACHER` (a teacher reads only appointments
//! assigned to them); `appointments:manage` for the
//! first three roles. Audit rows carry kind, channel,
//! status and outcome only -- never the contact name,
//! phone, email, learner name or notes.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::appointments::repository::{AppointmentRow, SummaryRow};
use crate::modules::appointments::service::{self, AppointmentInput, Caller, ListQuery};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that may read or manage appointments; the
/// service narrows a teacher read to own assignments
/// and refuses teacher writes.
const READER_ROLES: [&str; 4] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create or replace one appointment.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertAppointmentRequest {
    /// Optional CRM lead of the same center.
    pub lead_id: Option<String>,
    /// Optional campus of the same center.
    pub campus_id: Option<String>,
    /// Assigned consultant or trial-lesson teacher.
    pub staff_user_id: String,
    /// `consultation` or `trial_lesson`; defaults to
    /// `consultation`.
    pub kind: Option<String>,
    /// `in_person`, `online` or `phone`; defaults to
    /// `in_person`.
    pub channel: Option<String>,
    pub contact_name: String,
    /// Phone and/or email: at least one is required.
    pub phone: Option<String>,
    pub email: Option<String>,
    pub learner_name: Option<String>,
    pub interest_text: Option<String>,
    pub location_note: Option<String>,
    pub note: Option<String>,
    /// RFC 3339 with offset, e.g.
    /// `2027-01-15T09:00:00+07:00`.
    pub scheduled_start: String,
    /// 15-480 minutes after the start.
    pub scheduled_end: String,
}

/// One appointment with its linked names.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConsultationAppointment {
    pub id: String,
    pub lead_id: Option<String>,
    pub lead_contact_name: Option<String>,
    pub campus_id: Option<String>,
    pub campus_name: Option<String>,
    pub staff_user_id: String,
    pub staff_name: Option<String>,
    /// `consultation` or `trial_lesson`.
    pub kind: String,
    /// `in_person`, `online` or `phone`.
    pub channel: String,
    pub contact_name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub learner_name: Option<String>,
    pub interest_text: Option<String>,
    pub location_note: Option<String>,
    pub note: Option<String>,
    pub scheduled_start: String,
    pub scheduled_end: String,
    /// `scheduled`, `confirmed`, `completed`,
    /// `no_show` or `cancelled`.
    pub status: String,
    /// `enrolled`, `follow_up`, `not_interested` or
    /// `other` once completed.
    pub outcome: Option<String>,
    pub outcome_note: Option<String>,
    pub cancel_reason: Option<String>,
    pub reschedule_count: i32,
    pub confirmed_at: Option<String>,
    pub completed_at: Option<String>,
    pub cancelled_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<AppointmentRow> for ConsultationAppointment {
    fn from(row: AppointmentRow) -> Self {
        Self {
            id: row.id,
            lead_id: row.lead_id,
            lead_contact_name: row.lead_contact_name,
            campus_id: row.campus_id,
            campus_name: row.campus_name,
            staff_user_id: row.staff_user_id,
            staff_name: row.staff_name,
            kind: row.kind,
            channel: row.channel,
            contact_name: row.contact_name,
            phone: row.phone,
            email: row.email,
            learner_name: row.learner_name,
            interest_text: row.interest_text,
            location_note: row.location_note,
            note: row.note,
            scheduled_start: row.scheduled_start,
            scheduled_end: row.scheduled_end,
            status: row.status,
            outcome: row.outcome,
            outcome_note: row.outcome_note,
            cancel_reason: row.cancel_reason,
            reschedule_count: row.reschedule_count,
            confirmed_at: row.confirmed_at,
            completed_at: row.completed_at,
            cancelled_at: row.cancelled_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListAppointmentsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub kind: Option<String>,
    pub staff_user_id: Option<String>,
    /// Matches contact, learner, phone or email.
    pub search: Option<String>,
    /// Start-time window, RFC 3339 with offset.
    pub from: Option<String>,
    pub to: Option<String>,
}

/// Empty body for the confirm action.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmAppointmentRequest {
    pub note: Option<String>,
}

/// Completion outcome with an optional note.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompleteAppointmentRequest {
    /// `enrolled`, `follow_up`, `not_interested` or
    /// `other`.
    pub outcome: String,
    pub outcome_note: Option<String>,
}

/// No-show record with an optional note.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NoShowAppointmentRequest {
    pub outcome_note: Option<String>,
}

/// Cancellation with its mandatory reason.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CancelAppointmentRequest {
    pub reason: String,
}

/// Appointment counts by status plus open pressure.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppointmentSummary {
    pub total: i64,
    pub scheduled: i64,
    pub confirmed: i64,
    pub completed: i64,
    pub no_show: i64,
    pub cancelled: i64,
    /// Open appointments not yet ended.
    pub upcoming: i64,
    /// Open appointments already past their end.
    pub overdue: i64,
}

impl From<SummaryRow> for AppointmentSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            total: row.total,
            scheduled: row.scheduled,
            confirmed: row.confirmed,
            completed: row.completed,
            no_show: row.no_show,
            cancelled: row.cancelled,
            upcoming: row.upcoming,
            overdue: row.overdue,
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

fn appointment_input(request: UpsertAppointmentRequest) -> AppointmentInput {
    AppointmentInput {
        lead_id: request.lead_id,
        campus_id: request.campus_id,
        staff_user_id: request.staff_user_id,
        kind: request.kind,
        channel: request.channel,
        contact_name: request.contact_name,
        phone: request.phone,
        email: request.email,
        learner_name: request.learner_name,
        interest_text: request.interest_text,
        location_note: request.location_note,
        note: request.note,
        scheduled_start: request.scheduled_start,
        scheduled_end: request.scheduled_end,
    }
}

// ---------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/appointments` — appointments.
#[utoipa::path(
    get,
    path = "/api/v1/appointments",
    tag = "appointment",
    description = "List consultation and trial-lesson appointments of the caller's center (feature 74), soonest first, optionally filtered by status, kind, assigned staff and start-time window and searched by contact, learner, phone or email. A teacher reads only appointments assigned to them. Requires permission appointments:read.",
    params(ListAppointmentsQuery),
    responses((status = 200, description = "Appointment page", body = Envelope<Vec<ConsultationAppointment>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_appointments(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListAppointmentsQuery>,
) -> Result<Json<Envelope<Vec<ConsultationAppointment>>>, ApiError> {
    let caller = authorize(&state, &headers, "appointments:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (appointments, total) = service::list_appointments(
        &state.pool,
        &caller,
        ListQuery {
            status: query.status.as_deref(),
            kind: query.kind.as_deref(),
            staff_user_id: query.staff_user_id.as_deref(),
            search: query.search.as_deref(),
            from: query.from.as_deref(),
            to: query.to.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        appointments
            .into_iter()
            .map(ConsultationAppointment::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/appointments` — book one appointment.
#[utoipa::path(
    post,
    path = "/api/v1/appointments",
    tag = "appointment",
    description = "Book a consultation or trial-lesson appointment assigned to one staff member of the center, optionally linked to a CRM lead and campus; booking a trial lesson moves a new/contacted lead to trial_scheduled. An overlapping open appointment for the same staff member answers 409 APPOINTMENT_STAFF_CONFLICT. No reminder is sent. Requires permission appointments:manage.",
    request_body = UpsertAppointmentRequest,
    responses((status = 201, description = "Created appointment", body = Envelope<ConsultationAppointment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_appointment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpsertAppointmentRequest>,
) -> Result<(StatusCode, Json<Envelope<ConsultationAppointment>>), ApiError> {
    let caller = authorize(&state, &headers, "appointments:manage").await?;
    let appointment =
        service::create_appointment(&state.pool, &caller, appointment_input(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(ConsultationAppointment::from(appointment)),
    ))
}

/// `GET /api/v1/appointments/summary` — status counts.
#[utoipa::path(
    get,
    path = "/api/v1/appointments/summary",
    tag = "appointment",
    description = "Count appointments of the caller's center by status plus upcoming and overdue open appointments; a teacher counts only their assignments. Requires permission appointments:read.",
    responses((status = 200, description = "Appointment summary", body = Envelope<AppointmentSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn appointment_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<AppointmentSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "appointments:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(AppointmentSummary::from(summary)))
}

/// `GET /api/v1/appointments/{id}` — one appointment.
#[utoipa::path(
    get,
    path = "/api/v1/appointments/{id}",
    tag = "appointment",
    description = "Get one appointment of the caller's center; another center's appointment, or one not assigned to a teacher caller, answers APPOINTMENT_NOT_FOUND. Requires permission appointments:read.",
    params(("id" = String, Path, description = "Appointment id")),
    responses((status = 200, description = "Appointment", body = Envelope<ConsultationAppointment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_appointment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(appointment_id): Path<String>,
) -> Result<Json<Envelope<ConsultationAppointment>>, ApiError> {
    let caller = authorize(&state, &headers, "appointments:read").await?;
    let appointment = service::get_appointment(&state.pool, &caller, &appointment_id).await?;
    Ok(Envelope::ok(ConsultationAppointment::from(appointment)))
}

/// `PUT /api/v1/appointments/{id}` — edit/reschedule.
#[utoipa::path(
    put,
    path = "/api/v1/appointments/{id}",
    tag = "appointment",
    description = "Replace the fields of a scheduled or confirmed appointment, rescheduling it when the start time moves (counted in rescheduleCount); a closed appointment answers 422 APPOINTMENT_LOCKED and an overlapping open appointment for the staff member 409 APPOINTMENT_STAFF_CONFLICT. Requires permission appointments:manage.",
    params(("id" = String, Path, description = "Appointment id")),
    request_body = UpsertAppointmentRequest,
    responses((status = 200, description = "Updated appointment", body = Envelope<ConsultationAppointment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_appointment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(appointment_id): Path<String>,
    Json(request): Json<UpsertAppointmentRequest>,
) -> Result<Json<Envelope<ConsultationAppointment>>, ApiError> {
    let caller = authorize(&state, &headers, "appointments:manage").await?;
    let appointment = service::update_appointment(
        &state.pool,
        &caller,
        &appointment_id,
        appointment_input(request),
    )
    .await?;
    Ok(Envelope::ok(ConsultationAppointment::from(appointment)))
}

/// `DELETE /api/v1/appointments/{id}` — remove cancelled.
#[utoipa::path(
    delete,
    path = "/api/v1/appointments/{id}",
    tag = "appointment",
    description = "Soft-delete a cancelled appointment; an open or closed appointment answers 422 APPOINTMENT_INVALID_TRANSITION so the schedule record keeps it. Requires permission appointments:manage.",
    params(("id" = String, Path, description = "Appointment id")),
    responses((status = 200, description = "Deleted appointment", body = Envelope<ConsultationAppointment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_appointment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(appointment_id): Path<String>,
) -> Result<Json<Envelope<ConsultationAppointment>>, ApiError> {
    let caller = authorize(&state, &headers, "appointments:manage").await?;
    let appointment = service::get_appointment(&state.pool, &caller, &appointment_id).await?;
    service::delete_appointment(&state.pool, &caller, &appointment_id).await?;
    Ok(Envelope::ok(ConsultationAppointment::from(appointment)))
}

/// `POST /api/v1/appointments/{id}/confirm`.
#[utoipa::path(
    post,
    path = "/api/v1/appointments/{id}/confirm",
    tag = "appointment",
    description = "Confirm a scheduled appointment with the family. Requires permission appointments:manage.",
    params(("id" = String, Path, description = "Appointment id")),
    request_body = ConfirmAppointmentRequest,
    responses((status = 200, description = "Confirmed appointment", body = Envelope<ConsultationAppointment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn confirm_appointment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(appointment_id): Path<String>,
    Json(_request): Json<ConfirmAppointmentRequest>,
) -> Result<Json<Envelope<ConsultationAppointment>>, ApiError> {
    let caller = authorize(&state, &headers, "appointments:manage").await?;
    let appointment = service::confirm_appointment(&state.pool, &caller, &appointment_id).await?;
    Ok(Envelope::ok(ConsultationAppointment::from(appointment)))
}

/// `POST /api/v1/appointments/{id}/complete`.
#[utoipa::path(
    post,
    path = "/api/v1/appointments/{id}/complete",
    tag = "appointment",
    description = "Complete a scheduled or confirmed appointment with its outcome (enrolled, follow_up, not_interested or other) and an optional note; completing never enrolls the learner by itself. Requires permission appointments:manage.",
    params(("id" = String, Path, description = "Appointment id")),
    request_body = CompleteAppointmentRequest,
    responses((status = 200, description = "Completed appointment", body = Envelope<ConsultationAppointment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn complete_appointment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(appointment_id): Path<String>,
    Json(request): Json<CompleteAppointmentRequest>,
) -> Result<Json<Envelope<ConsultationAppointment>>, ApiError> {
    let caller = authorize(&state, &headers, "appointments:manage").await?;
    let appointment = service::complete_appointment(
        &state.pool,
        &caller,
        &appointment_id,
        &request.outcome,
        request.outcome_note,
    )
    .await?;
    Ok(Envelope::ok(ConsultationAppointment::from(appointment)))
}

/// `POST /api/v1/appointments/{id}/no-show`.
#[utoipa::path(
    post,
    path = "/api/v1/appointments/{id}/no-show",
    tag = "appointment",
    description = "Mark a scheduled or confirmed appointment as no-show, with an optional note. Requires permission appointments:manage.",
    params(("id" = String, Path, description = "Appointment id")),
    request_body = NoShowAppointmentRequest,
    responses((status = 200, description = "No-show appointment", body = Envelope<ConsultationAppointment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn no_show_appointment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(appointment_id): Path<String>,
    Json(request): Json<NoShowAppointmentRequest>,
) -> Result<Json<Envelope<ConsultationAppointment>>, ApiError> {
    let caller = authorize(&state, &headers, "appointments:manage").await?;
    let appointment =
        service::no_show_appointment(&state.pool, &caller, &appointment_id, request.outcome_note)
            .await?;
    Ok(Envelope::ok(ConsultationAppointment::from(appointment)))
}

/// `POST /api/v1/appointments/{id}/cancel`.
#[utoipa::path(
    post,
    path = "/api/v1/appointments/{id}/cancel",
    tag = "appointment",
    description = "Cancel a scheduled or confirmed appointment with its mandatory reason, keeping it in the schedule record and freeing the staff member's time. Requires permission appointments:manage.",
    params(("id" = String, Path, description = "Appointment id")),
    request_body = CancelAppointmentRequest,
    responses((status = 200, description = "Cancelled appointment", body = Envelope<ConsultationAppointment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_appointment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(appointment_id): Path<String>,
    Json(request): Json<CancelAppointmentRequest>,
) -> Result<Json<Envelope<ConsultationAppointment>>, ApiError> {
    let caller = authorize(&state, &headers, "appointments:manage").await?;
    let appointment =
        service::cancel_appointment(&state.pool, &caller, &appointment_id, &request.reason).await?;
    Ok(Envelope::ok(ConsultationAppointment::from(appointment)))
}
