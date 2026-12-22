//! HTTP handlers for the call center and
//! consultation recording registry (feature 73):
//! coordinators log inbound and outbound
//! consultation calls, schedule callbacks, close
//! and reopen calls, and register recording
//! references with retention. The service layer
//! owns validation and the lifecycle; these
//! handlers authenticate, check the permission
//! plus a matrix role and center scope, and map
//! DTOs.
//!
//! RBAC: `call_center:read` and
//! `call_center:manage` both go to
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`. The registry connects to
//! no telephone exchange, places no call, sends
//! no message and records no audio; the full
//! phone number is never stored (only its last
//! four digits and a hash) and only the
//! recording reference and its SHA-256 hash are
//! registered, never a recording file. Audit
//! rows carry kinds, statuses and counts only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::call_center::repository::{CallRow, RecordingRow, RetentionFilter, SummaryRow};
use crate::modules::call_center::service::{
    self, CallInput, CallListFilter, Caller, CloseInput, FollowUpInput, RecordingInput, ReopenInput,
};

/// Roles that may read and manage the registry;
/// the service re-checks the same matrix.
const MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One consultation call log. The phone is
/// shown masked from its last four digits only;
/// the full number is never stored.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CallLog {
    pub id: String,
    pub lead_id: Option<String>,
    pub lead_contact_name: Option<String>,
    pub appointment_id: Option<String>,
    /// `inbound` or `outbound`.
    pub direction: String,
    /// `admissions`, `course_info`, `tuition`,
    /// `schedule`, `complaint` or `other`.
    pub purpose: String,
    pub contact_name: Option<String>,
    pub phone_last4: String,
    /// Masked display form, for example
    /// `******4567`.
    pub phone_masked: String,
    pub staff_user_id: String,
    pub staff_name: Option<String>,
    pub started_at: String,
    pub duration_seconds: i32,
    /// `connected`, `no_answer`, `busy`,
    /// `wrong_number`, `callback_requested` or
    /// `other`.
    pub outcome: String,
    /// `logged`, `follow_up` or `closed`.
    pub status: String,
    pub callback_at: Option<String>,
    /// Follow-up past its callback time.
    pub callback_overdue: bool,
    pub note: Option<String>,
    pub recordings_total: i64,
    pub recordings_active: i64,
    pub closed_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<CallRow> for CallLog {
    fn from(row: CallRow) -> Self {
        Self {
            id: row.id,
            lead_id: row.lead_id,
            lead_contact_name: row.lead_contact_name,
            appointment_id: row.appointment_id,
            direction: row.direction,
            purpose: row.purpose,
            contact_name: row.contact_name,
            phone_last4: row.phone_last4,
            phone_masked: row.phone_masked,
            staff_user_id: row.staff_user_id,
            staff_name: row.staff_name,
            started_at: row.started_at,
            duration_seconds: row.duration_seconds,
            outcome: row.outcome,
            status: row.status,
            callback_at: row.callback_at,
            callback_overdue: row.callback_overdue,
            note: row.note,
            recordings_total: row.recordings_total,
            recordings_active: row.recordings_active,
            closed_at: row.closed_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Log or replace one consultation call.
/// `phoneNumber` is required on create and may
/// be omitted on update to keep the stored tail
/// and hash; the full number is never stored.
/// A stated `callbackAt` opens the log as
/// `follow_up`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CallLogRequest {
    pub lead_id: Option<String>,
    pub appointment_id: Option<String>,
    pub direction: Option<String>,
    pub purpose: Option<String>,
    pub contact_name: Option<String>,
    pub phone_number: Option<String>,
    pub staff_user_id: String,
    pub started_at: String,
    pub duration_seconds: Option<i32>,
    pub outcome: Option<String>,
    pub callback_at: Option<String>,
    pub note: Option<String>,
}

impl From<CallLogRequest> for CallInput {
    fn from(request: CallLogRequest) -> Self {
        Self {
            lead_id: request.lead_id,
            appointment_id: request.appointment_id,
            direction: request.direction,
            purpose: request.purpose,
            contact_name: request.contact_name,
            phone_number: request.phone_number,
            staff_user_id: request.staff_user_id,
            started_at: request.started_at,
            duration_seconds: request.duration_seconds,
            outcome: request.outcome,
            callback_at: request.callback_at,
            note: request.note,
        }
    }
}

/// Schedule or move the callback of one open
/// call.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CallFollowUpRequest {
    pub callback_at: String,
    pub note: Option<String>,
}

impl From<CallFollowUpRequest> for FollowUpInput {
    fn from(request: CallFollowUpRequest) -> Self {
        Self {
            callback_at: request.callback_at,
            note: request.note,
        }
    }
}

/// Close one open call, optionally restating the
/// outcome and note.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CallCloseRequest {
    pub outcome: Option<String>,
    pub note: Option<String>,
}

impl From<CallCloseRequest> for CloseInput {
    fn from(request: CallCloseRequest) -> Self {
        Self {
            outcome: request.outcome,
            note: request.note,
        }
    }
}

/// Reopen one closed call, optionally straight
/// into `follow_up` with a callback time.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CallReopenRequest {
    pub callback_at: Option<String>,
}

impl From<CallReopenRequest> for ReopenInput {
    fn from(request: CallReopenRequest) -> Self {
        Self {
            callback_at: request.callback_at,
        }
    }
}

/// One recording reference of a call. Only the
/// reference and its SHA-256 hash are
/// registered, never the recording file; after
/// a retention purge the reference is cleared.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CallRecording {
    pub id: String,
    pub call_log_id: String,
    pub call_direction: Option<String>,
    pub call_status: Option<String>,
    pub call_started_at: Option<String>,
    pub recording_reference: Option<String>,
    pub recording_hash_sha256: String,
    pub duration_seconds: Option<i32>,
    /// Date-only retention date (`YYYY-MM-DD`);
    /// the reference may be purged after it.
    pub retention_until: String,
    /// Active past its retention date.
    pub retention_due: bool,
    /// `active` or `purged`.
    pub status: String,
    pub purged_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<RecordingRow> for CallRecording {
    fn from(row: RecordingRow) -> Self {
        Self {
            id: row.id,
            call_log_id: row.call_log_id,
            call_direction: row.call_direction,
            call_status: row.call_status,
            call_started_at: row.call_started_at,
            recording_reference: row.recording_reference,
            recording_hash_sha256: row.recording_hash_sha256,
            duration_seconds: row.duration_seconds,
            retention_until: row.retention_until,
            retention_due: row.retention_due,
            status: row.status,
            purged_at: row.purged_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Register or replace one recording reference.
/// The recording file itself is never uploaded
/// here.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CallRecordingRequest {
    pub recording_reference: String,
    pub recording_hash_sha256: String,
    pub duration_seconds: Option<i32>,
    pub retention_until: String,
}

impl From<CallRecordingRequest> for RecordingInput {
    fn from(request: CallRecordingRequest) -> Self {
        Self {
            recording_reference: request.recording_reference,
            recording_hash_sha256: request.recording_hash_sha256,
            duration_seconds: request.duration_seconds,
            retention_until: request.retention_until,
        }
    }
}

/// Registry counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CallCenterSummary {
    pub calls_total: i64,
    pub calls_inbound: i64,
    pub calls_outbound: i64,
    pub calls_logged: i64,
    pub calls_follow_up: i64,
    pub calls_closed: i64,
    pub callbacks_overdue: i64,
    pub duration_seconds_total: i64,
    pub recordings_total: i64,
    pub recordings_active: i64,
    pub recordings_purged: i64,
    pub recordings_retention_due: i64,
}

impl From<SummaryRow> for CallCenterSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            calls_total: row.calls_total,
            calls_inbound: row.calls_inbound,
            calls_outbound: row.calls_outbound,
            calls_logged: row.calls_logged,
            calls_follow_up: row.calls_follow_up,
            calls_closed: row.calls_closed,
            callbacks_overdue: row.callbacks_overdue,
            duration_seconds_total: row.duration_seconds_total,
            recordings_total: row.recordings_total,
            recordings_active: row.recordings_active,
            recordings_purged: row.recordings_purged,
            recordings_retention_due: row.recordings_retention_due,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct CallListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub direction: Option<String>,
    pub outcome: Option<String>,
    pub staff_user_id: Option<String>,
    pub lead_id: Option<String>,
    /// Last four digits of the phone number;
    /// the full number is never stored and never
    /// travels in a query string.
    pub phone_last4: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct RecordingListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct AllRecordingListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    /// Only active recordings past their
    /// retention date.
    pub retention_due: Option<bool>,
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
        .any(|role| MANAGER_ROLES.contains(&role.as_str()))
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
// Calls
// ---------------------------------------------------------------------

/// `GET /api/v1/call-center/calls`.
#[utoipa::path(
    get,
    path = "/api/v1/call-center/calls",
    tag = "call-center",
    description = "List consultation call logs, follow-ups first then by callback time, optionally filtered by status, direction, outcome, staff member, CRM lead or the last four phone digits (the full number is never stored). Requires permission call_center:read.",
    params(CallListQuery),
    responses((status = 200, description = "Call log page", body = Envelope<Vec<CallLog>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_calls(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CallListQuery>,
) -> Result<Json<Envelope<Vec<CallLog>>>, ApiError> {
    let caller = authorize(&state, &headers, "call_center:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (calls, total) = service::list_calls(
        &state.pool,
        &caller,
        CallListFilter {
            status: query.status,
            direction: query.direction,
            outcome: query.outcome,
            staff_user_id: query.staff_user_id,
            lead_id: query.lead_id,
            phone_last4: query.phone_last4,
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        calls.into_iter().map(CallLog::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/call-center/calls`.
#[utoipa::path(
    post,
    path = "/api/v1/call-center/calls",
    tag = "call-center",
    description = "Log one inbound or outbound consultation call. The full phone number is reduced to its last four digits plus a hash and never stored; a stated callbackAt opens the log as follow_up. No call is placed and no message is sent. Requires permission call_center:manage.",
    request_body = CallLogRequest,
    responses((status = 201, description = "Created call log", body = Envelope<CallLog>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_call(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CallLogRequest>,
) -> Result<(StatusCode, Json<Envelope<CallLog>>), ApiError> {
    let caller = authorize(&state, &headers, "call_center:manage").await?;
    let call = service::create_call(&state.pool, &caller, CallInput::from(request)).await?;
    Ok((StatusCode::CREATED, Envelope::ok(CallLog::from(call))))
}

/// `GET /api/v1/call-center/calls/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/call-center/calls/{id}",
    tag = "call-center",
    description = "Get one call log; another center call answers CALL_LOG_NOT_FOUND. Requires permission call_center:read.",
    params(("id" = String, Path, description = "Call log id")),
    responses((status = 200, description = "Call log", body = Envelope<CallLog>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_call(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(call_id): Path<String>,
) -> Result<Json<Envelope<CallLog>>, ApiError> {
    let caller = authorize(&state, &headers, "call_center:read").await?;
    let call = service::get_call(&state.pool, &caller, &call_id).await?;
    Ok(Envelope::ok(CallLog::from(call)))
}

/// `PUT /api/v1/call-center/calls/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/call-center/calls/{id}",
    tag = "call-center",
    description = "Replace one open call log; phoneNumber may be omitted to keep the stored tail and hash. A closed call is history and answers 422 CALL_CENTER_INVALID_TRANSITION until reopened. Requires permission call_center:manage.",
    params(("id" = String, Path, description = "Call log id")),
    request_body = CallLogRequest,
    responses((status = 200, description = "Updated call log", body = Envelope<CallLog>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_call(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(call_id): Path<String>,
    Json(request): Json<CallLogRequest>,
) -> Result<Json<Envelope<CallLog>>, ApiError> {
    let caller = authorize(&state, &headers, "call_center:manage").await?;
    let call =
        service::update_call(&state.pool, &caller, &call_id, CallInput::from(request)).await?;
    Ok(Envelope::ok(CallLog::from(call)))
}

/// `POST /api/v1/call-center/calls/{id}/follow-up`.
#[utoipa::path(
    post,
    path = "/api/v1/call-center/calls/{id}/follow-up",
    tag = "call-center",
    description = "Schedule or move the callback of one open call, moving it to follow_up. No reminder is sent. Requires permission call_center:manage.",
    params(("id" = String, Path, description = "Call log id")),
    request_body = CallFollowUpRequest,
    responses((status = 200, description = "Updated call log", body = Envelope<CallLog>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn follow_up_call(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(call_id): Path<String>,
    Json(request): Json<CallFollowUpRequest>,
) -> Result<Json<Envelope<CallLog>>, ApiError> {
    let caller = authorize(&state, &headers, "call_center:manage").await?;
    let call =
        service::follow_up_call(&state.pool, &caller, &call_id, FollowUpInput::from(request))
            .await?;
    Ok(Envelope::ok(CallLog::from(call)))
}

/// `POST /api/v1/call-center/calls/{id}/close`.
#[utoipa::path(
    post,
    path = "/api/v1/call-center/calls/{id}/close",
    tag = "call-center",
    description = "Close one open call, optionally restating its outcome and note. Requires permission call_center:manage.",
    params(("id" = String, Path, description = "Call log id")),
    request_body = CallCloseRequest,
    responses((status = 200, description = "Updated call log", body = Envelope<CallLog>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn close_call(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(call_id): Path<String>,
    Json(request): Json<CallCloseRequest>,
) -> Result<Json<Envelope<CallLog>>, ApiError> {
    let caller = authorize(&state, &headers, "call_center:manage").await?;
    let call =
        service::close_call(&state.pool, &caller, &call_id, CloseInput::from(request)).await?;
    Ok(Envelope::ok(CallLog::from(call)))
}

/// `POST /api/v1/call-center/calls/{id}/reopen`.
#[utoipa::path(
    post,
    path = "/api/v1/call-center/calls/{id}/reopen",
    tag = "call-center",
    description = "Reopen one closed call as logged, or as follow_up when a callback time is stated. Requires permission call_center:manage.",
    params(("id" = String, Path, description = "Call log id")),
    request_body = CallReopenRequest,
    responses((status = 200, description = "Updated call log", body = Envelope<CallLog>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reopen_call(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(call_id): Path<String>,
    Json(request): Json<CallReopenRequest>,
) -> Result<Json<Envelope<CallLog>>, ApiError> {
    let caller = authorize(&state, &headers, "call_center:manage").await?;
    let call =
        service::reopen_call(&state.pool, &caller, &call_id, ReopenInput::from(request)).await?;
    Ok(Envelope::ok(CallLog::from(call)))
}

/// `DELETE /api/v1/call-center/calls/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/call-center/calls/{id}",
    tag = "call-center",
    description = "Soft-delete one logged call with no recording; a call that entered follow-up or was closed stays as history. Requires permission call_center:manage.",
    params(("id" = String, Path, description = "Call log id")),
    responses((status = 200, description = "Deleted call log", body = Envelope<CallLog>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_call(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(call_id): Path<String>,
) -> Result<Json<Envelope<CallLog>>, ApiError> {
    let caller = authorize(&state, &headers, "call_center:manage").await?;
    let call = service::delete_call(&state.pool, &caller, &call_id).await?;
    Ok(Envelope::ok(CallLog::from(call)))
}

// ---------------------------------------------------------------------
// Recordings
// ---------------------------------------------------------------------

/// `GET /api/v1/call-center/calls/{id}/recordings`.
#[utoipa::path(
    get,
    path = "/api/v1/call-center/calls/{id}/recordings",
    tag = "call-center",
    description = "List recording references of one call, soonest retention date first. Requires permission call_center:read.",
    params(("id" = String, Path, description = "Call log id"), RecordingListQuery),
    responses((status = 200, description = "Recording page", body = Envelope<Vec<CallRecording>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_call_recordings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(call_id): Path<String>,
    Query(query): Query<RecordingListQuery>,
) -> Result<Json<Envelope<Vec<CallRecording>>>, ApiError> {
    let caller = authorize(&state, &headers, "call_center:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (recordings, total) = service::list_call_recordings(
        &state.pool,
        &caller,
        &call_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        recordings.into_iter().map(CallRecording::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/call-center/calls/{id}/recordings`.
#[utoipa::path(
    post,
    path = "/api/v1/call-center/calls/{id}/recordings",
    tag = "call-center",
    description = "Register one recording reference on a call. Only the reference and its SHA-256 hash are stored, never the recording file. A taken reference answers 409 CALL_RECORDING_REFERENCE_ALREADY_EXISTS. Requires permission call_center:manage.",
    params(("id" = String, Path, description = "Call log id")),
    request_body = CallRecordingRequest,
    responses((status = 201, description = "Created recording", body = Envelope<CallRecording>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_recording(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(call_id): Path<String>,
    Json(request): Json<CallRecordingRequest>,
) -> Result<(StatusCode, Json<Envelope<CallRecording>>), ApiError> {
    let caller = authorize(&state, &headers, "call_center:manage").await?;
    let recording = service::create_recording(
        &state.pool,
        &caller,
        &call_id,
        RecordingInput::from(request),
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(CallRecording::from(recording)),
    ))
}

/// `GET /api/v1/call-center/recordings`.
#[utoipa::path(
    get,
    path = "/api/v1/call-center/recordings",
    tag = "call-center",
    description = "List recording references across calls, active first then by retention date, optionally filtered by status or only those past their retention date. Requires permission call_center:read.",
    params(AllRecordingListQuery),
    responses((status = 200, description = "Recording page", body = Envelope<Vec<CallRecording>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_recordings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AllRecordingListQuery>,
) -> Result<Json<Envelope<Vec<CallRecording>>>, ApiError> {
    let caller = authorize(&state, &headers, "call_center:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (recordings, total) = service::list_recordings(
        &state.pool,
        &caller,
        query.status.as_deref(),
        if query.retention_due.unwrap_or(false) {
            RetentionFilter::DueOnly
        } else {
            RetentionFilter::All
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        recordings.into_iter().map(CallRecording::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/call-center/recordings/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/call-center/recordings/{id}",
    tag = "call-center",
    description = "Get one recording reference; another center recording answers CALL_RECORDING_NOT_FOUND. Requires permission call_center:read.",
    params(("id" = String, Path, description = "Recording id")),
    responses((status = 200, description = "Recording", body = Envelope<CallRecording>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_recording(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(recording_id): Path<String>,
) -> Result<Json<Envelope<CallRecording>>, ApiError> {
    let caller = authorize(&state, &headers, "call_center:read").await?;
    let recording = service::get_recording(&state.pool, &caller, &recording_id).await?;
    Ok(Envelope::ok(CallRecording::from(recording)))
}

/// `PUT /api/v1/call-center/recordings/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/call-center/recordings/{id}",
    tag = "call-center",
    description = "Replace one active recording reference. A purged recording is a tombstone and answers 422 CALL_CENTER_INVALID_TRANSITION. Requires permission call_center:manage.",
    params(("id" = String, Path, description = "Recording id")),
    request_body = CallRecordingRequest,
    responses((status = 200, description = "Updated recording", body = Envelope<CallRecording>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_recording(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(recording_id): Path<String>,
    Json(request): Json<CallRecordingRequest>,
) -> Result<Json<Envelope<CallRecording>>, ApiError> {
    let caller = authorize(&state, &headers, "call_center:manage").await?;
    let recording = service::update_recording(
        &state.pool,
        &caller,
        &recording_id,
        RecordingInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(CallRecording::from(recording)))
}

/// `POST /api/v1/call-center/recordings/{id}/purge`.
#[utoipa::path(
    post,
    path = "/api/v1/call-center/recordings/{id}/purge",
    tag = "call-center",
    description = "Purge one recording reference whose retention date has passed: the reference is cleared and the hash stays as a tombstone. Before the retention date it answers 422 CALL_RECORDING_RETENTION_NOT_DUE. Deleting the recording held elsewhere stays with whoever holds it. Requires permission call_center:manage.",
    params(("id" = String, Path, description = "Recording id")),
    responses((status = 200, description = "Purged recording", body = Envelope<CallRecording>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn purge_recording(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(recording_id): Path<String>,
) -> Result<Json<Envelope<CallRecording>>, ApiError> {
    let caller = authorize(&state, &headers, "call_center:manage").await?;
    let recording = service::purge_recording(&state.pool, &caller, &recording_id).await?;
    Ok(Envelope::ok(CallRecording::from(recording)))
}

/// `GET /api/v1/call-center/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/call-center/summary",
    tag = "call-center",
    description = "Registry counts for the summary cards. Requires permission call_center:read.",
    responses((status = 200, description = "Call center summary", body = Envelope<CallCenterSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn call_center_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<CallCenterSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "call_center:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(CallCenterSummary::from(summary)))
}
