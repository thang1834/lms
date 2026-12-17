//! HTTP handlers for the substitute teacher marketplace
//! (phase 6, issue #10, FR-SUB-02).
//!
//! A teacher who cannot teach one of their future sessions posts
//! a substitute request (reason category plus handover note);
//! another teacher of the same center claims it; a center
//! manager approves or rejects the claim. Approval writes the
//! substitute into `class_sessions.teacher_id` for that one
//! session only -- the session-level assignment FR-SCH-03
//! describes -- so the cockpit, the coordinator today board,
//! student attendance and the teacher timesheet all read the
//! substitute as the effective teacher with no extra plumbing,
//! and the substitute's check-in lands in `teacher_attendance`
//! under their own id for payroll to read. The class-level
//! teacher is never touched, so later sessions stay with the
//! original teacher.
//!
//! Concurrency: every write runs in one transaction that locks
//! the session row (create/approve) or the request row
//! (claim/decide/cancel) `FOR UPDATE`, so two teachers claiming
//! the same request serialize and exactly one wins; the partial
//! unique index on live requests per session is the backstop
//! behind create. A claim (and approval, again) is refused when
//! the substitute already teaches or assists an overlapping
//! non-cancelled session, with the conflicting sessions named
//! in `details.conflicts`, the same shape as the scheduling
//! conflict guard.
//!
//! Scope mirrors the cockpit slice: the caller's `center_id`
//! scopes every row, platform accounts are refused, and a
//! session or request outside the caller's scope answers the
//! same not-found as a missing one. RBAC matrix section 3.3:
//! managers read and decide for the whole center, `TEACHER`
//! posts for their own sessions, claims peers' open requests and
//! cancels their own; `TA`/`EXAMINER`/`STUDENT`/`PARENT` get
//! nothing. Since the FR-SUB-01 slice every row also flags
//! `callerAvailability` from the caller's declared weekly
//! calendar (`available`/`busy`/`undeclared` for the session
//! window): a warning only, claiming is never blocked by an
//! undeclared or busy declaration -- the schedule-conflict
//! guard stays the only hard stop. Automatic same-subject
//! matching and push notification to free teachers are later
//! slices: the marketplace list is the matching surface for
//! now, with the caller's own schedule conflict flagged on
//! every open row.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::teacher::handler::{
    audit_tx, caller_roles, has_role, permission_denied, require_center, session_not_found,
    MANAGER_ROLES,
};

/// Reason categories of FR-SUB-02, mirrored by the CHECK
/// constraint in migration 0038.
const REASON_CATEGORIES: [&str; 4] = ["sick", "business_trip", "family", "other"];
/// Request statuses, mirrored by the CHECK constraint.
const REQUEST_STATUSES: [&str; 5] = ["open", "claimed", "approved", "rejected", "cancelled"];
/// Note caps, mirrored by the CHECK constraints in 0038.
const MAX_REASON_NOTE_CHARS: usize = 500;
const MAX_HANDOVER_NOTE_CHARS: usize = 2000;
const MAX_DECISION_NOTE_CHARS: usize = 500;
/// Conflicting sessions named in one conflict answer; the cap
/// only guards a pathological schedule.
const MAX_CONFLICTS: i64 = 20;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One substitute request with its session/class context and the
/// caller's relation to it, so the marketplace page can render
/// the right action without a second round trip.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SubstituteRequest {
    pub id: String,
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub course_name: String,
    pub campus_name: String,
    pub room_code: Option<String>,
    pub room_name: Option<String>,
    pub session_starts_at: String,
    pub session_ends_at: String,
    pub session_topic: Option<String>,
    /// Stored session status: `scheduled`, `completed` or
    /// `cancelled`.
    pub session_status: String,
    pub requesting_teacher_id: String,
    pub requesting_teacher_name: Option<String>,
    pub substitute_teacher_id: Option<String>,
    pub substitute_teacher_name: Option<String>,
    /// `sick`, `business_trip`, `family` or `other`.
    pub reason_category: String,
    pub reason_note: Option<String>,
    pub handover_note: Option<String>,
    /// `open`, `claimed`, `approved`, `rejected` or `cancelled`.
    pub status: String,
    pub claimed_at: Option<String>,
    pub decided_by_name: Option<String>,
    pub decided_at: Option<String>,
    pub decision_note: Option<String>,
    pub cancelled_by_name: Option<String>,
    pub cancelled_at: Option<String>,
    /// How the caller relates: `manager`, `requester`,
    /// `substitute` or `peer` (another teacher of the center).
    pub caller_relation: String,
    /// True when claiming this session would overlap a session
    /// the caller already teaches or assists; only meaningful
    /// for a peer looking at an open request.
    pub caller_has_conflict: bool,
    /// The caller's declared weekly availability (FR-SUB-01)
    /// for this session's local window: `available` (a declared
    /// free slot covers it), `busy` (a declared busy slot
    /// overlaps it) or `undeclared`. Warning only: it never
    /// blocks claiming.
    pub caller_availability: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Body of `POST /api/v1/teacher/sessions/{sessionId}/substitute-request`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateSubstituteRequest {
    /// `sick`, `business_trip`, `family` or `other`.
    pub reason_category: String,
    /// Optional detail, at most 500 characters.
    pub reason_note: Option<String>,
    /// Optional handover note for the substitute (lesson plan,
    /// class notes), at most 2000 characters.
    pub handover_note: Option<String>,
}

/// Body of the approve/reject decisions; the note is optional
/// and shown to both teachers.
#[derive(Deserialize, ToSchema, Default)]
#[serde(rename_all = "camelCase")]
pub struct DecideSubstituteRequest {
    /// Optional decision note, at most 500 characters.
    pub decision_note: Option<String>,
}

/// Query of `GET /api/v1/teacher/substitute-requests`.
#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct SubstituteListQuery {
    /// `open` (marketplace: open requests of peers for future
    /// sessions), `mine` (posted or claimed by the caller) or
    /// `all` (managers only). Default `open`.
    pub scope: Option<String>,
    /// Optional status filter; ignored for the `open` scope,
    /// which is open by definition.
    pub status: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

// ---------------------------------------------------------------------
// Pure validation / state rules (unit-tested)
// ---------------------------------------------------------------------

/// One validated create body ready to store.
struct ValidatedCreate {
    reason_category: String,
    reason_note: Option<String>,
    handover_note: Option<String>,
}

fn validate_note(
    raw: Option<&str>,
    max_chars: usize,
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > max_chars {
        return Err(ApiError::validation(match field {
            "reasonNote" => "reasonNote must be at most 500 characters.",
            "handoverNote" => "handoverNote must be at most 2000 characters.",
            _ => "decisionNote must be at most 500 characters.",
        }));
    }
    Ok(Some(value.to_string()))
}

fn validate_create(body: &CreateSubstituteRequest) -> Result<ValidatedCreate, ApiError> {
    let reason_category = body.reason_category.trim();
    if !REASON_CATEGORIES.contains(&reason_category) {
        return Err(ApiError::validation(
            "reasonCategory must be one of sick, business_trip, family, other.",
        ));
    }
    Ok(ValidatedCreate {
        reason_category: reason_category.to_string(),
        reason_note: validate_note(
            body.reason_note.as_deref(),
            MAX_REASON_NOTE_CHARS,
            "reasonNote",
        )?,
        handover_note: validate_note(
            body.handover_note.as_deref(),
            MAX_HANDOVER_NOTE_CHARS,
            "handoverNote",
        )?,
    })
}

/// Which list the caller asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ListScope {
    Open,
    Mine,
    All,
}

fn validate_scope(raw: Option<&str>) -> Result<ListScope, ApiError> {
    match raw.map(str::trim) {
        None | Some("" | "open") => Ok(ListScope::Open),
        Some("mine") => Ok(ListScope::Mine),
        Some("all") => Ok(ListScope::All),
        Some(_) => Err(ApiError::validation(
            "scope must be one of open, mine, all.",
        )),
    }
}

fn validate_status_filter(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(status) if REQUEST_STATUSES.contains(&status) => Ok(Some(status.to_string())),
        Some(_) => Err(ApiError::validation(
            "status must be one of open, claimed, approved, rejected, cancelled.",
        )),
    }
}

/// What a claim attempt does about the stored status.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ClaimDecision {
    Claim,
    /// Another teacher claimed first (or it was approved).
    AlreadyClaimed,
    /// Rejected/cancelled: no longer claimable.
    Closed,
}

fn claim_decision(status: &str) -> ClaimDecision {
    match status {
        "open" => ClaimDecision::Claim,
        "claimed" | "approved" => ClaimDecision::AlreadyClaimed,
        _ => ClaimDecision::Closed,
    }
}

/// Whether a manager decision may proceed from this status:
/// only a claimed request can be approved or rejected.
fn decidable(status: &str) -> bool {
    status == "claimed"
}

/// Whether a request may still be cancelled: while open or
/// claimed. Approved is final (undo via manager reschedule),
/// rejected/cancelled are already closed.
fn cancellable(status: &str) -> bool {
    matches!(status, "open" | "claimed")
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

/// Whether the caller acts as a center manager or as a teacher;
/// decides the `callerRelation` label on request rows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CallerScope {
    Manager,
    Teacher,
}

impl CallerScope {
    fn from_roles(roles: &[String]) -> Self {
        if has_role(roles, &MANAGER_ROLES) {
            CallerScope::Manager
        } else {
            CallerScope::Teacher
        }
    }
}

/// Manager decision on a claimed request.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Decision {
    Approve,
    Reject,
}

fn request_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SUBSTITUTE_REQUEST_NOT_FOUND",
        "Substitute request not found.",
    )
}

fn invalid_state(message: &'static str) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "INVALID_STATE_TRANSITION",
        message,
    )
}

/// Requires the given substitute permission, a center scope and
/// a matrix role; returns the caller, their center id and their
/// role codes.
async fn require_substitute(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<(Authorized, String, Vec<String>), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_role(&roles, allowed_roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id, roles))
}

/// The full request read model, one SELECT shared by the list
/// and every write's response. `caller_has_conflict` is
/// computed against the caller's own effective teaching and
/// assisting assignments (session assignment, falling back to
/// the class assignment), overlapping in time and not cancelled.
/// `caller_availability` classifies the session's local window
/// (weekday and minute range in `Asia/Ho_Chi_Minh`, the
/// `AVAILABILITY_TIMEZONE` of the availability module; a
/// session running past local midnight is capped at the day
/// end) against the caller's declared weekly slots.
const REQUEST_SELECT: &str = "SELECT r.id::text AS id, \
     r.session_id::text AS session_id, r.class_id::text AS class_id, \
     c.code AS class_code, c.name AS class_name, \
     co.name AS course_name, ca.name AS campus_name, \
     rm.code AS room_code, rm.name AS room_name, \
     s.starts_at::text AS session_starts_at, \
     s.ends_at::text AS session_ends_at, s.topic AS session_topic, \
     s.status AS session_status, \
     r.requesting_teacher_id::text AS requesting_teacher_id, \
     rt.full_name AS requesting_teacher_name, \
     r.substitute_teacher_id::text AS substitute_teacher_id, \
     st.full_name AS substitute_teacher_name, \
     r.reason_category, r.reason_note, r.handover_note, r.status, \
     r.claimed_at::text AS claimed_at, \
     db.full_name AS decided_by_name, \
     r.decided_at::text AS decided_at, r.decision_note, \
     cb.full_name AS cancelled_by_name, \
     r.cancelled_at::text AS cancelled_at, \
     r.created_at::text AS created_at, \
     r.updated_at::text AS updated_at, \
     EXISTS ( \
         SELECT 1 FROM class_sessions mine \
         JOIN classes mc ON mc.id = mine.class_id \
         WHERE mine.center_id = r.center_id \
           AND mine.deleted_at IS NULL AND mc.deleted_at IS NULL \
           AND mine.status <> 'cancelled' \
           AND mine.id <> r.session_id \
           AND mine.starts_at < s.ends_at \
           AND mine.ends_at > s.starts_at \
           AND (COALESCE(mine.teacher_id, mc.teacher_id) = $2::uuid \
             OR COALESCE(mine.assistant_id, mc.assistant_id) = $2::uuid) \
     ) AS caller_has_conflict, \
     CASE \
         WHEN EXISTS ( \
             SELECT 1 FROM teacher_availability_slots a \
             WHERE a.center_id = r.center_id \
               AND a.teacher_id = $2::uuid AND a.deleted_at IS NULL \
               AND a.weekday = win.weekday AND a.kind = 'unavailable' \
               AND a.start_minute < win.end_minute \
               AND a.end_minute > win.start_minute) \
         THEN 'busy' \
         WHEN EXISTS ( \
             SELECT 1 FROM teacher_availability_slots a \
             WHERE a.center_id = r.center_id \
               AND a.teacher_id = $2::uuid AND a.deleted_at IS NULL \
               AND a.weekday = win.weekday AND a.kind = 'available' \
               AND a.start_minute <= win.start_minute \
               AND a.end_minute >= win.end_minute) \
         THEN 'available' \
         ELSE 'undeclared' \
     END AS caller_availability \
     FROM substitute_requests r \
     JOIN class_sessions s ON s.id = r.session_id \
     JOIN classes c ON c.id = r.class_id \
     JOIN courses co ON co.id = c.course_id \
     JOIN campuses ca ON ca.id = c.campus_id \
     LEFT JOIN rooms rm ON rm.id = s.room_id \
     LEFT JOIN users rt ON rt.id = r.requesting_teacher_id \
     LEFT JOIN users st ON st.id = r.substitute_teacher_id \
     LEFT JOIN users db ON db.id = r.decided_by \
     LEFT JOIN users cb ON cb.id = r.cancelled_by \
     CROSS JOIN LATERAL ( \
         SELECT extract(isodow FROM \
                    (s.starts_at AT TIME ZONE 'Asia/Ho_Chi_Minh'))::int \
                    AS weekday, \
             (extract(hour FROM \
                  (s.starts_at AT TIME ZONE 'Asia/Ho_Chi_Minh')) * 60 \
              + extract(minute FROM \
                  (s.starts_at AT TIME ZONE 'Asia/Ho_Chi_Minh')))::int \
                    AS start_minute, \
             least(1440, \
                 (extract(hour FROM \
                      (s.starts_at AT TIME ZONE 'Asia/Ho_Chi_Minh')) * 60 \
                  + extract(minute FROM \
                      (s.starts_at AT TIME ZONE 'Asia/Ho_Chi_Minh')) \
                  + ceil(extract(epoch FROM (s.ends_at - s.starts_at)) \
                         / 60))::int) AS end_minute \
     ) win \
     WHERE r.center_id = $1::uuid AND r.deleted_at IS NULL \
       AND s.deleted_at IS NULL AND c.deleted_at IS NULL";

fn row_to_request(
    row: &sqlx::postgres::PgRow,
    caller_id: &str,
    scope: CallerScope,
) -> Result<SubstituteRequest, ApiError> {
    let requesting_teacher_id: String = row.try_get("requesting_teacher_id")?;
    let substitute_teacher_id: Option<String> = row.try_get("substitute_teacher_id")?;
    let caller_relation = if scope == CallerScope::Manager {
        "manager"
    } else if requesting_teacher_id == caller_id {
        "requester"
    } else if substitute_teacher_id.as_deref() == Some(caller_id) {
        "substitute"
    } else {
        "peer"
    };
    Ok(SubstituteRequest {
        id: row.try_get("id")?,
        session_id: row.try_get("session_id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        course_name: row.try_get("course_name")?,
        campus_name: row.try_get("campus_name")?,
        room_code: row.try_get("room_code")?,
        room_name: row.try_get("room_name")?,
        session_starts_at: row.try_get("session_starts_at")?,
        session_ends_at: row.try_get("session_ends_at")?,
        session_topic: row.try_get("session_topic")?,
        session_status: row.try_get("session_status")?,
        requesting_teacher_id,
        requesting_teacher_name: row.try_get("requesting_teacher_name")?,
        substitute_teacher_id,
        substitute_teacher_name: row.try_get("substitute_teacher_name")?,
        reason_category: row.try_get("reason_category")?,
        reason_note: row.try_get("reason_note")?,
        handover_note: row.try_get("handover_note")?,
        status: row.try_get("status")?,
        claimed_at: row.try_get("claimed_at")?,
        decided_by_name: row.try_get("decided_by_name")?,
        decided_at: row.try_get("decided_at")?,
        decision_note: row.try_get("decision_note")?,
        cancelled_by_name: row.try_get("cancelled_by_name")?,
        cancelled_at: row.try_get("cancelled_at")?,
        caller_relation: caller_relation.to_string(),
        caller_has_conflict: row.try_get("caller_has_conflict")?,
        caller_availability: row.try_get("caller_availability")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Loads one request the caller is already scoped to.
async fn load_request(
    state: &AppState,
    center_id: &str,
    request_id: &str,
    caller_id: &str,
    scope: CallerScope,
) -> Result<SubstituteRequest, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{REQUEST_SELECT} AND r.id = $3::uuid"
    )))
    .bind(center_id)
    .bind(caller_id)
    .bind(request_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(request_not_found());
    };
    row_to_request(&row, caller_id, scope)
}

/// Overlapping sessions the given teacher already teaches or
/// assists, for the claim/approve conflict answer. Runs inside
/// the caller's transaction so the check and the write it
/// guards are one atomic step.
async fn schedule_conflicts(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    teacher_id: &str,
    session_id: &str,
) -> Result<Vec<serde_json::Value>, ApiError> {
    let rows = sqlx::query(
        "SELECT mine.id::text AS session_id, c.code AS class_code, \
             c.name AS class_name, \
             mine.starts_at::text AS starts_at, \
             mine.ends_at::text AS ends_at, \
             CASE WHEN COALESCE(mine.teacher_id, c.teacher_id) = $2::uuid \
                  THEN 'teacher' ELSE 'assistant' END AS conflict_role \
         FROM class_sessions mine \
         JOIN classes c ON c.id = mine.class_id \
         JOIN class_sessions target ON target.id = $3::uuid \
         WHERE mine.center_id = $1::uuid \
           AND mine.deleted_at IS NULL AND c.deleted_at IS NULL \
           AND mine.status <> 'cancelled' \
           AND mine.id <> target.id \
           AND mine.starts_at < target.ends_at \
           AND mine.ends_at > target.starts_at \
           AND (COALESCE(mine.teacher_id, c.teacher_id) = $2::uuid \
             OR COALESCE(mine.assistant_id, c.assistant_id) = $2::uuid) \
         ORDER BY mine.starts_at \
         LIMIT $4",
    )
    .bind(center_id)
    .bind(teacher_id)
    .bind(session_id)
    .bind(MAX_CONFLICTS)
    .fetch_all(&mut **tx)
    .await?;
    let mut conflicts = Vec::with_capacity(rows.len());
    for row in &rows {
        conflicts.push(serde_json::json!({
            "sessionId": row.try_get::<String, _>("session_id")?,
            "classCode": row.try_get::<String, _>("class_code")?,
            "className": row.try_get::<String, _>("class_name")?,
            "startsAt": row.try_get::<String, _>("starts_at")?,
            "endsAt": row.try_get::<String, _>("ends_at")?,
            "role": row.try_get::<String, _>("conflict_role")?,
        }));
    }
    Ok(conflicts)
}

fn schedule_conflict_error(conflicts: &[serde_json::Value]) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::CONFLICT,
        "SUBSTITUTE_SCHEDULE_CONFLICT",
        "Substitute teacher already has an overlapping session.",
    );
    error.details = Some(serde_json::json!({ "conflicts": conflicts }));
    error
}

/// Session fields the write endpoints re-read under a row lock.
struct LockedSession {
    class_id: String,
    status: String,
    teacher_id: Option<String>,
    /// Seconds from now until the session starts; negative once
    /// it has started. The server clock is the only clock.
    seconds_until_start: i64,
}

async fn lock_session(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    session_id: &str,
) -> Result<Option<LockedSession>, ApiError> {
    let row = sqlx::query(
        "SELECT s.class_id::text AS class_id, s.status, \
             COALESCE(s.teacher_id, c.teacher_id)::text AS teacher_id, \
             floor(extract(epoch FROM (s.starts_at - now())))::bigint \
                 AS seconds_until_start \
         FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL AND c.deleted_at IS NULL \
         FOR UPDATE OF s",
    )
    .bind(session_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(LockedSession {
        class_id: row.try_get("class_id")?,
        status: row.try_get("status")?,
        teacher_id: row.try_get("teacher_id")?,
        seconds_until_start: row.try_get("seconds_until_start")?,
    }))
}

/// Request fields the claim/decide/cancel endpoints re-read
/// under a row lock.
struct LockedRequest {
    session_id: String,
    requesting_teacher_id: String,
    substitute_teacher_id: Option<String>,
    status: String,
}

async fn lock_request(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    request_id: &str,
) -> Result<Option<LockedRequest>, ApiError> {
    if uuid::Uuid::parse_str(request_id).is_err() {
        return Ok(None);
    }
    let row = sqlx::query(
        "SELECT session_id::text AS session_id, \
             requesting_teacher_id::text AS requesting_teacher_id, \
             substitute_teacher_id::text AS substitute_teacher_id, \
             status \
         FROM substitute_requests \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(request_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(LockedRequest {
        session_id: row.try_get("session_id")?,
        requesting_teacher_id: row.try_get("requesting_teacher_id")?,
        substitute_teacher_id: row.try_get("substitute_teacher_id")?,
        status: row.try_get("status")?,
    }))
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/teacher/sessions/{sessionId}/substitute-request`
/// — post a substitute request for one's own future session.
#[utoipa::path(
    post,
    path = "/api/v1/teacher/sessions/{sessionId}/substitute-request",
    tag = "teacher",
    description = "Post a substitute teacher request for one future session the caller effectively teaches (FR-SUB-02): reasonCategory sick/business_trip/family/other, optional reasonNote up to 500 characters and handoverNote up to 2000. Only the session's effective teacher (session assignment, falling back to the class assignment) may post, and only before the session starts; a session the caller does not teach answers SESSION_NOT_FOUND, a cancelled session SESSION_CANCELLED, a completed or already started session INVALID_STATE_TRANSITION, and a session that already has a live (open or claimed) request 409 SUBSTITUTE_REQUEST_ALREADY_EXISTS. Requires permission substitute:create (TEACHER only).",
    params(("sessionId" = String, Path, description = "Class session id")),
    request_body = CreateSubstituteRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Posted substitute request", body = Envelope<SubstituteRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_substitute_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(body): Json<CreateSubstituteRequest>,
) -> Result<(StatusCode, Json<Envelope<SubstituteRequest>>), ApiError> {
    let (caller, center_id, _roles) =
        require_substitute(&state, &headers, "substitute:create", &["TEACHER"]).await?;
    let validated = validate_create(&body)?;
    let session_id = session_id.trim();
    if uuid::Uuid::parse_str(session_id).is_err() {
        return Err(session_not_found());
    }
    let mut tx = state.pool.begin().await?;
    // Locking the session row serializes posts for one session,
    // so the live-request check below cannot race a second post.
    let Some(session) = lock_session(&mut tx, &center_id, session_id).await? else {
        return Err(session_not_found());
    };
    if session.teacher_id.as_deref() != Some(caller.user_id()) {
        return Err(session_not_found());
    }
    if session.status == "cancelled" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "SESSION_CANCELLED",
            "Class session has been cancelled.",
        ));
    }
    if session.status == "completed" || session.seconds_until_start <= 0 {
        return Err(invalid_state(
            "Substitute requests are only for sessions that have not started.",
        ));
    }
    let request_id: String = sqlx::query_scalar(
        "INSERT INTO substitute_requests ( \
             center_id, session_id, class_id, requesting_teacher_id, \
             reason_category, reason_note, handover_note, \
             created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, $7, \
             $4::uuid, $4::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(session_id)
    .bind(&session.class_id)
    .bind(caller.user_id())
    .bind(&validated.reason_category)
    .bind(&validated.reason_note)
    .bind(&validated.handover_note)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        // One live request per session partial unique index, the
        // backstop behind the session row lock.
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "SUBSTITUTE_REQUEST_ALREADY_EXISTS",
            "Session already has a live substitute request.",
        ),
        _ => ApiError::from(error),
    })?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "substitute_request.created",
        "substitute_request",
        &request_id,
    )
    .await?;
    tx.commit().await?;
    let request = load_request(
        &state,
        &center_id,
        &request_id,
        caller.user_id(),
        CallerScope::Teacher,
    )
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(request)))
}

/// `GET /api/v1/teacher/substitute-requests` — the marketplace
/// list, the caller's own requests, or (managers) everything.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/substitute-requests",
    tag = "teacher",
    description = "List substitute teacher requests (FR-SUB-02), paginated page/perPage (default 20, max 100), soonest session first. scope=open (default) is the marketplace: open requests posted by other teachers for future scheduled sessions, each row flagging callerHasConflict when claiming would overlap a session the caller already teaches or assists, and callerAvailability (available/busy/undeclared) from the caller's declared weekly calendar (FR-SUB-01) for the session window -- a warning only, claiming is never blocked by it. scope=mine lists requests the caller posted or claimed, any status. scope=all lists the whole center and is manager-only (a teacher asking for it answers PERMISSION_DENIED). Optional status filter for mine/all. Requires permission substitute:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR whole center, TEACHER marketplace plus own).",
    params(SubstituteListQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of substitute requests", body = Envelope<Vec<SubstituteRequest>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_substitute_requests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SubstituteListQuery>,
) -> Result<Json<Envelope<Vec<SubstituteRequest>>>, ApiError> {
    let (caller, center_id, roles) = require_substitute(
        &state,
        &headers,
        "substitute:read",
        &[
            "SUPER_ADMIN",
            "ACADEMIC_MANAGER",
            "CLASS_COORDINATOR",
            "TEACHER",
        ],
    )
    .await?;
    let scope = validate_scope(query.scope.as_deref())?;
    let status = validate_status_filter(query.status.as_deref())?;
    let caller_scope = CallerScope::from_roles(&roles);
    if scope == ListScope::All && caller_scope != CallerScope::Manager {
        return Err(permission_denied());
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    // Scope predicates; $1 center, $2 caller, $3 status.
    let scope_predicate = match scope {
        ListScope::Open => {
            "r.status = 'open' AND r.requesting_teacher_id <> $2::uuid \
             AND s.status = 'scheduled' AND s.starts_at > now()"
        }
        ListScope::Mine => {
            "(r.requesting_teacher_id = $2::uuid \
              OR r.substitute_teacher_id = $2::uuid) \
             AND ($3::text IS NULL OR r.status = $3)"
        }
        ListScope::All => "($3::text IS NULL OR r.status = $3)",
    };
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*)::bigint FROM substitute_requests r \
         JOIN class_sessions s ON s.id = r.session_id \
         JOIN classes c ON c.id = r.class_id \
         WHERE r.center_id = $1::uuid AND r.deleted_at IS NULL \
           AND s.deleted_at IS NULL AND c.deleted_at IS NULL \
           AND {scope_predicate}"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&status)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{REQUEST_SELECT} AND {scope_predicate} \
         AND ($3::text IS NULL OR true) \
         ORDER BY s.starts_at, r.created_at \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&status)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(row_to_request(row, caller.user_id(), caller_scope)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `PUT /api/v1/teacher/substitute-requests/{id}/accept` — a
/// peer teacher claims an open request.
#[utoipa::path(
    put,
    path = "/api/v1/teacher/substitute-requests/{id}/accept",
    tag = "teacher",
    description = "Claim an open substitute request as the substitute teacher (FR-SUB-02). First claim wins: the request row is locked in the transaction, a request another teacher already claimed (or that was approved) answers 409 SUBSTITUTE_ALREADY_CLAIMED, a rejected/cancelled one INVALID_STATE_TRANSITION. The requester cannot claim their own request (SUBSTITUTE_REQUEST_NOT_FOUND, like any request outside the caller's scope). Claiming is refused with 409 SUBSTITUTE_SCHEDULE_CONFLICT naming the overlapping sessions in details.conflicts when the caller already teaches or assists an overlapping non-cancelled session; a cancelled session answers SESSION_CANCELLED and a session that already started INVALID_STATE_TRANSITION. The claim still needs manager approval before the session changes teacher. Requires permission substitute:claim (TEACHER only).",
    params(("id" = String, Path, description = "Substitute request id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Claimed substitute request", body = Envelope<SubstituteRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn claim_substitute_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Json<Envelope<SubstituteRequest>>, ApiError> {
    let (caller, center_id, _roles) =
        require_substitute(&state, &headers, "substitute:claim", &["TEACHER"]).await?;
    let request_id = request_id.trim();
    let mut tx = state.pool.begin().await?;
    let Some(request) = lock_request(&mut tx, &center_id, request_id).await? else {
        return Err(request_not_found());
    };
    if request.requesting_teacher_id == caller.user_id() {
        return Err(request_not_found());
    }
    match claim_decision(&request.status) {
        ClaimDecision::Claim => {}
        ClaimDecision::AlreadyClaimed => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "SUBSTITUTE_ALREADY_CLAIMED",
                "Substitute request has already been claimed.",
            ));
        }
        ClaimDecision::Closed => {
            return Err(invalid_state(
                "Substitute request is no longer open for claiming.",
            ));
        }
    }
    let Some(session) = lock_session(&mut tx, &center_id, &request.session_id).await? else {
        return Err(request_not_found());
    };
    if session.status == "cancelled" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "SESSION_CANCELLED",
            "Class session has been cancelled.",
        ));
    }
    if session.status == "completed" || session.seconds_until_start <= 0 {
        return Err(invalid_state(
            "Session has already started and can no longer be claimed.",
        ));
    }
    let conflicts =
        schedule_conflicts(&mut tx, &center_id, caller.user_id(), &request.session_id).await?;
    if !conflicts.is_empty() {
        return Err(schedule_conflict_error(&conflicts));
    }
    sqlx::query(
        "UPDATE substitute_requests \
         SET status = 'claimed', substitute_teacher_id = $3::uuid, \
             claimed_at = now(), updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(request_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "substitute_request.claimed",
        "substitute_request",
        request_id,
    )
    .await?;
    tx.commit().await?;
    let request = load_request(
        &state,
        &center_id,
        request_id,
        caller.user_id(),
        CallerScope::Teacher,
    )
    .await?;
    Ok(Envelope::ok(request))
}

/// Shared manager decision: approve writes the substitute into
/// the session, reject closes the request without touching it.
async fn decide_substitute_request(
    state: &AppState,
    headers: &HeaderMap,
    request_id: &str,
    body: &DecideSubstituteRequest,
    decision: Decision,
) -> Result<SubstituteRequest, ApiError> {
    let (caller, center_id, _roles) =
        require_substitute(state, headers, "substitute:approve", &MANAGER_ROLES).await?;
    let decision_note = validate_note(
        body.decision_note.as_deref(),
        MAX_DECISION_NOTE_CHARS,
        "decisionNote",
    )?;
    let request_id = request_id.trim();
    let mut tx = state.pool.begin().await?;
    let Some(request) = lock_request(&mut tx, &center_id, request_id).await? else {
        return Err(request_not_found());
    };
    if !decidable(&request.status) {
        return Err(invalid_state(
            "Only a claimed substitute request can be approved or rejected.",
        ));
    }
    let substitute_id = request
        .substitute_teacher_id
        .clone()
        .expect("claimed request names a substitute");
    if decision == Decision::Approve {
        let Some(session) = lock_session(&mut tx, &center_id, &request.session_id).await? else {
            return Err(request_not_found());
        };
        if session.status == "cancelled" {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "SESSION_CANCELLED",
                "Class session has been cancelled.",
            ));
        }
        if session.status == "completed" || session.seconds_until_start <= 0 {
            return Err(invalid_state(
                "Session has already started; reassign it from the schedule instead.",
            ));
        }
        if session.teacher_id.as_deref() != Some(request.requesting_teacher_id.as_str()) {
            return Err(invalid_state(
                "Session teacher changed since the request was posted.",
            ));
        }
        // The substitute may have picked up an overlapping
        // session between claiming and approval.
        let conflicts =
            schedule_conflicts(&mut tx, &center_id, &substitute_id, &request.session_id).await?;
        if !conflicts.is_empty() {
            return Err(schedule_conflict_error(&conflicts));
        }
        // A requester who already checked in cannot hand the
        // shift over: their timesheet row would stay behind
        // under the old teacher while the session names the
        // substitute.
        let checked_in: bool = sqlx::query_scalar(
            "SELECT EXISTS ( \
                 SELECT 1 FROM teacher_attendance \
                 WHERE session_id = $1::uuid \
                   AND staff_user_id = $2::uuid \
                   AND deleted_at IS NULL)",
        )
        .bind(&request.session_id)
        .bind(&request.requesting_teacher_id)
        .fetch_one(&mut *tx)
        .await?;
        if checked_in {
            return Err(invalid_state(
                "Requesting teacher already checked in for this session.",
            ));
        }
        // Session-level assignment only; the class teacher and
        // every later session stay untouched. When the
        // substitute was the session-level assistant, that slot
        // is cleared so one person is not both roles.
        sqlx::query(
            "UPDATE class_sessions \
             SET teacher_id = $3::uuid, \
                 assistant_id = CASE WHEN assistant_id = $3::uuid \
                                     THEN NULL ELSE assistant_id END, \
                 updated_at = now() \
             WHERE id = $1::uuid AND center_id = $2::uuid",
        )
        .bind(&request.session_id)
        .bind(&center_id)
        .bind(&substitute_id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE substitute_requests \
         SET status = $3, decided_by = $4::uuid, decided_at = now(), \
             decision_note = $5, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(request_id)
    .bind(&center_id)
    .bind(match decision {
        Decision::Approve => "approved",
        Decision::Reject => "rejected",
    })
    .bind(caller.user_id())
    .bind(&decision_note)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        if decision == Decision::Approve {
            "substitute_request.approved"
        } else {
            "substitute_request.rejected"
        },
        "substitute_request",
        request_id,
    )
    .await?;
    tx.commit().await?;
    load_request(
        state,
        &center_id,
        request_id,
        caller.user_id(),
        CallerScope::Manager,
    )
    .await
}

/// `PUT /api/v1/teacher/substitute-requests/{id}/approve` —
/// manager approval; the session changes teacher.
#[utoipa::path(
    put,
    path = "/api/v1/teacher/substitute-requests/{id}/approve",
    tag = "teacher",
    description = "Approve a claimed substitute request (FR-SUB-02): the substitute becomes the session's teacher for that one session (class_sessions.teacher_id; the class-level teacher and later sessions are untouched), so cockpit, coordinator board, attendance and timesheet read the substitute as effective teacher and their check-in is recorded under their own id. Approval re-checks that the session is still scheduled and not started, still taught by the requester, the requester has not checked in, and the substitute has no overlapping session (409 SUBSTITUTE_SCHEDULE_CONFLICT with details.conflicts). Only a claimed request can be approved; anything else answers INVALID_STATE_TRANSITION, a request outside the center SUBSTITUTE_REQUEST_NOT_FOUND. Optional decisionNote up to 500 characters. Requires permission substitute:approve (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "Substitute request id")),
    request_body = DecideSubstituteRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Approved substitute request", body = Envelope<SubstituteRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn approve_substitute_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
    Json(body): Json<DecideSubstituteRequest>,
) -> Result<Json<Envelope<SubstituteRequest>>, ApiError> {
    let request =
        decide_substitute_request(&state, &headers, &request_id, &body, Decision::Approve).await?;
    Ok(Envelope::ok(request))
}

/// `PUT /api/v1/teacher/substitute-requests/{id}/reject` —
/// manager rejection; the session keeps its teacher and the
/// requester may post a fresh request.
#[utoipa::path(
    put,
    path = "/api/v1/teacher/substitute-requests/{id}/reject",
    tag = "teacher",
    description = "Reject a claimed substitute request (FR-SUB-02): the session keeps its original teacher, the request closes as rejected, and the requester may post a fresh request for the same session. Only a claimed request can be rejected; anything else answers INVALID_STATE_TRANSITION, a request outside the center SUBSTITUTE_REQUEST_NOT_FOUND. Optional decisionNote up to 500 characters, shown to both teachers. Requires permission substitute:approve (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "Substitute request id")),
    request_body = DecideSubstituteRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Rejected substitute request", body = Envelope<SubstituteRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reject_substitute_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
    Json(body): Json<DecideSubstituteRequest>,
) -> Result<Json<Envelope<SubstituteRequest>>, ApiError> {
    let request =
        decide_substitute_request(&state, &headers, &request_id, &body, Decision::Reject).await?;
    Ok(Envelope::ok(request))
}

/// `PUT /api/v1/teacher/substitute-requests/{id}/cancel` — the
/// requester (or a manager) withdraws an open/claimed request.
#[utoipa::path(
    put,
    path = "/api/v1/teacher/substitute-requests/{id}/cancel",
    tag = "teacher",
    description = "Cancel an open or claimed substitute request (FR-SUB-02). The requesting teacher cancels their own request; a center manager may cancel any request of the center. A peer teacher asking about someone else's request answers SUBSTITUTE_REQUEST_NOT_FOUND. An approved request is final and answers INVALID_STATE_TRANSITION (undo an approved substitution from the schedule, FR-SCH-03), as do already rejected/cancelled requests. Requires permission substitute:cancel (TEACHER own requests, SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR whole center).",
    params(("id" = String, Path, description = "Substitute request id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Cancelled substitute request", body = Envelope<SubstituteRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_substitute_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Json<Envelope<SubstituteRequest>>, ApiError> {
    let (caller, center_id, roles) = require_substitute(
        &state,
        &headers,
        "substitute:cancel",
        &[
            "SUPER_ADMIN",
            "ACADEMIC_MANAGER",
            "CLASS_COORDINATOR",
            "TEACHER",
        ],
    )
    .await?;
    let caller_scope = CallerScope::from_roles(&roles);
    let request_id = request_id.trim();
    let mut tx = state.pool.begin().await?;
    let Some(request) = lock_request(&mut tx, &center_id, request_id).await? else {
        return Err(request_not_found());
    };
    if caller_scope != CallerScope::Manager && request.requesting_teacher_id != caller.user_id() {
        return Err(request_not_found());
    }
    if !cancellable(&request.status) {
        return Err(invalid_state(
            "Only an open or claimed substitute request can be cancelled.",
        ));
    }
    sqlx::query(
        "UPDATE substitute_requests \
         SET status = 'cancelled', cancelled_by = $3::uuid, \
             cancelled_at = now(), updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(request_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "substitute_request.cancelled",
        "substitute_request",
        request_id,
    )
    .await?;
    tx.commit().await?;
    let request = load_request(
        &state,
        &center_id,
        request_id,
        caller.user_id(),
        caller_scope,
    )
    .await?;
    Ok(Envelope::ok(request))
}

#[cfg(test)]
mod tests {
    use super::{
        cancellable, claim_decision, decidable, validate_create, validate_scope,
        validate_status_filter, ClaimDecision, CreateSubstituteRequest, ListScope,
    };

    fn create_body(
        category: &str,
        reason_note: Option<&str>,
        handover_note: Option<&str>,
    ) -> CreateSubstituteRequest {
        CreateSubstituteRequest {
            reason_category: category.to_string(),
            reason_note: reason_note.map(str::to_string),
            handover_note: handover_note.map(str::to_string),
        }
    }

    #[test]
    fn validate_create_accepts_fr_sub_02_reasons_and_trims_notes() {
        for category in ["sick", "business_trip", "family", "other"] {
            let validated = validate_create(&create_body(category, Some("  ốm  "), Some("")))
                .expect("valid body");
            assert_eq!(validated.reason_category, category, "category kept");
            assert_eq!(validated.reason_note.as_deref(), Some("ốm"), "note trimmed");
            assert_eq!(validated.handover_note, None, "blank note is absent");
        }
    }

    #[test]
    fn validate_create_rejects_unknown_reason_and_long_notes() {
        assert!(
            validate_create(&create_body("vacation", None, None)).is_err(),
            "unknown reason category"
        );
        let long_reason = "x".repeat(501);
        assert!(
            validate_create(&create_body("sick", Some(&long_reason), None)).is_err(),
            "reason note over 500 characters"
        );
        let long_handover = "x".repeat(2001);
        assert!(
            validate_create(&create_body("sick", None, Some(&long_handover))).is_err(),
            "handover note over 2000 characters"
        );
    }

    #[test]
    fn validate_scope_defaults_to_open_marketplace() {
        assert_eq!(validate_scope(None).expect("default"), ListScope::Open);
        assert_eq!(
            validate_scope(Some(" mine ")).expect("mine"),
            ListScope::Mine
        );
        assert_eq!(validate_scope(Some("all")).expect("all"), ListScope::All);
        assert!(validate_scope(Some("everything")).is_err(), "unknown scope");
    }

    #[test]
    fn validate_status_filter_accepts_only_request_statuses() {
        assert_eq!(validate_status_filter(None).expect("none"), None);
        assert_eq!(
            validate_status_filter(Some("claimed")).expect("claimed"),
            Some("claimed".to_string())
        );
        assert!(
            validate_status_filter(Some("pending")).is_err(),
            "unknown status"
        );
    }

    #[test]
    fn claim_decision_first_claim_wins() {
        assert_eq!(claim_decision("open"), ClaimDecision::Claim);
        assert_eq!(claim_decision("claimed"), ClaimDecision::AlreadyClaimed);
        assert_eq!(claim_decision("approved"), ClaimDecision::AlreadyClaimed);
        assert_eq!(claim_decision("rejected"), ClaimDecision::Closed);
        assert_eq!(claim_decision("cancelled"), ClaimDecision::Closed);
    }

    #[test]
    fn decide_and_cancel_state_rules() {
        assert!(decidable("claimed"), "claimed can be decided");
        for status in ["open", "approved", "rejected", "cancelled"] {
            assert!(!decidable(status), "{status} cannot be decided");
        }
        assert!(cancellable("open"), "open can be cancelled");
        assert!(cancellable("claimed"), "claimed can be cancelled");
        for status in ["approved", "rejected", "cancelled"] {
            assert!(!cancellable(status), "{status} cannot be cancelled");
        }
    }
}
