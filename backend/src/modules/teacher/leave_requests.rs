//! HTTP handlers for teacher/TA leave requests
//! (phase 3, feature 37): a `TEACHER` or `TA` asks for
//! their own leave -- annual, sick, personal, unpaid or
//! other -- over an explicit `startsAt`/`endsAt` window
//! with a reason, and a manager approves or rejects it
//! in one step, or the requester cancels it while it is
//! still pending. This is the owning module the generic
//! approval workflow (feature 52) deliberately did not
//! execute, sitting next to the weekly availability
//! calendar (`availability`).
//!
//! Boundary: recording and deciding only. Approving a
//! leave does NOT cancel or reassign the teacher's
//! sessions, post substitute requests, change the
//! availability calendar, adjust payroll or send a
//! notification -- those wirings are later slices -- and
//! there is no web UI in this slice.
//!
//! Assumptions pending the owner's word: the five leave
//! types, the role grants below, the ban on deciding
//! one's own request (separation of duties, also a
//! database CHECK), the required decision note on
//! rejection, a reason always being required, no minimum
//! lead time (retroactive sick leave is allowed), a
//! window of at most 366 days, and cancel being the
//! requester's own pending request only.
//!
//! RBAC: `leave-requests:request` (create, cancel own
//! pending) goes to `TEACHER` and `TA`;
//! `leave-requests:read` (list, detail, summary) goes to
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER`, `TEACHER` and `TA`;
//! `leave-requests:decide` (approve/reject) goes to
//! `SUPER_ADMIN` and `ACADEMIC_MANAGER` only.
//! Non-deciders see only their own requests, narrowed
//! inside the query; deciders see the whole center.
//! Every handler additionally requires a matrix role plus
//! a center scope, so a custom role holding the
//! permission alone and a platform-level account reach
//! nothing. A request outside the caller's scope answers
//! `LEAVE_REQUEST_NOT_FOUND`, never leaking existence.
//! One person can never hold two overlapping pending or
//! approved leaves (`409 LEAVE_REQUEST_OVERLAP`, backed
//! by a database exclusion constraint). Audit rows carry
//! ids, the leave type and the status only -- never the
//! reason or the decision note.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Leave types a teacher/TA can ask for, in display
/// order.
const LEAVE_TYPES: [&str; 5] = ["annual", "sick", "personal", "unpaid", "other"];
/// Leave lifecycle states.
const STATUSES: [&str; 4] = ["pending", "approved", "rejected", "cancelled"];
/// Roles that ask for their own leave.
const REQUESTER_ROLES: [&str; 2] = ["TEACHER", "TA"];
/// Roles that read leave requests (own rows only unless
/// they are also deciders).
const READER_ROLES: [&str; 4] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "TEACHER", "TA"];
/// Roles that decide leave requests and read them
/// center-wide.
const DECIDER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Longest leave window accepted, in seconds (366 days,
/// so a full leap year of leave still fits).
const MAX_WINDOW_SECONDS: i64 = 366 * 24 * 60 * 60;

/// Whether a decision or cancel is allowed: only a
/// pending request can still move; approved, rejected
/// and cancelled are final.
fn transition_allowed(status: &str) -> bool {
    status == "pending"
}

/// Whether the caller may see one request: deciders see
/// the whole center, everyone else only their own rows.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "decider scope and ownership are the two scope facts of the caller"
)]
fn can_view(is_decider: bool, is_own: bool) -> bool {
    is_decider || is_own
}

/// Whether two half-open windows overlap; touching
/// windows (one ends exactly when the other starts) do
/// not, matching the database exclusion constraint.
fn windows_overlap(a_start: i64, a_end: i64, b_start: i64, b_end: i64) -> bool {
    a_start < b_end && b_start < a_end
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Ask for one's own leave.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateLeaveRequestRequest {
    /// One of `annual`, `sick`, `personal`, `unpaid`,
    /// `other`.
    pub leave_type: String,
    /// Leave window start, ISO-8601 with an explicit
    /// offset.
    pub starts_at: String,
    /// Leave window end (exclusive), ISO-8601 with an
    /// explicit offset; must be after `startsAt` and at
    /// most 366 days later.
    pub ends_at: String,
    /// Why the leave is asked, 1-1000 characters; shown
    /// to the decider, never written to the audit log.
    pub reason: String,
}

/// Decide one pending leave request.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecideLeaveRequestRequest {
    /// `approve` or `reject`.
    pub decision: String,
    /// Decision note, at most 1000 characters; required
    /// when rejecting, optional when approving. Stored
    /// on the row, never written to the audit log.
    pub decision_note: Option<String>,
}

/// One teacher/TA leave request and its decision.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LeaveRequest {
    pub id: String,
    pub requested_by: String,
    pub requested_by_name: String,
    /// `annual`, `sick`, `personal`, `unpaid` or `other`.
    pub leave_type: String,
    pub starts_at: String,
    pub ends_at: String,
    pub reason: String,
    /// `pending`, `approved`, `rejected` or `cancelled`.
    pub status: String,
    pub decided_by: Option<String>,
    pub decided_by_name: Option<String>,
    pub decided_at: Option<String>,
    pub decision_note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListLeaveRequestsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub leave_type: Option<String>,
    pub requester_id: Option<String>,
    /// Only requests whose window overlaps
    /// `[from, to)`; ISO-8601 with an explicit offset.
    pub from: Option<String>,
    pub to: Option<String>,
}

/// Count of requests in one lifecycle state.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LeaveStatusCount {
    pub status: String,
    pub count: i64,
}

/// Count of requests of one leave type, with its
/// pending part.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LeaveTypeCount {
    pub leave_type: String,
    pub count: i64,
    pub pending: i64,
}

/// Leave board counts in the caller's scope.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LeaveRequestSummary {
    pub total: i64,
    /// Approved leaves whose window has not ended yet.
    pub upcoming_approved: i64,
    /// Zero-filled counts for all four statuses, in
    /// lifecycle order.
    pub by_status: Vec<LeaveStatusCount>,
    /// Zero-filled counts for all five leave types, in
    /// type order.
    pub by_type: Vec<LeaveTypeCount>,
    pub generated_at: String,
}

// ---------------------------------------------------------------------
// Validation (pure, unit-tested without a database)
// ---------------------------------------------------------------------

fn validate_choice(
    message: &'static str,
    raw: Option<String>,
    allowed: &[&str],
    default: &str,
) -> Result<String, ApiError> {
    let Some(value) = raw else {
        return Ok(default.to_string());
    };
    let value = value.trim();
    if allowed.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

fn validate_required_text(
    message: &'static str,
    raw: &str,
    max_chars: usize,
) -> Result<String, ApiError> {
    let value = raw.trim();
    if value.is_empty() || value.chars().count() > max_chars {
        return Err(ApiError::validation(message));
    }
    Ok(value.to_string())
}

fn validate_optional_text(
    message: &'static str,
    raw: Option<String>,
    max_chars: usize,
) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.trim().to_string();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > max_chars {
        return Err(ApiError::validation(message));
    }
    Ok(Some(value))
}

fn validate_uuid(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

/// Days since 1970-01-01 for a civil date (Howard
/// Hinnant's algorithm), so window arithmetic needs no
/// date crate.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// ISO-8601 timestamp with an explicit offset
/// (`YYYY-MM-DDTHH:MM[:SS](Z|±HH:MM)`), shape- and
/// calendar-checked here so a malformed value is a
/// validation error, never a database cast failure.
/// Returns the trimmed text (bound as `timestamptz`)
/// and its epoch seconds for window arithmetic.
fn validate_timestamp(message: &'static str, raw: &str) -> Result<(String, i64), ApiError> {
    let value = raw.trim();
    let invalid = || ApiError::validation(message);
    let bytes = value.as_bytes();
    // Shortest accepted form: 2026-12-19T08:00Z (17 chars).
    if bytes.len() < 17
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
    {
        return Err(invalid());
    }
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    if !digits(0..4) || !digits(5..7) || !digits(8..10) || !digits(11..13) || !digits(14..16) {
        return Err(invalid());
    }
    let number = |range: std::ops::Range<usize>| -> i64 { value[range].parse().unwrap_or(-1) };
    let year = number(0..4);
    let month = number(5..7);
    let day = number(8..10);
    let hour = number(11..13);
    let minute = number(14..16);
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
    {
        return Err(invalid());
    }
    let rest = &value[16..];
    let (second, offset) = if let Some(after_colon) = rest.strip_prefix(':') {
        if after_colon.len() < 3 || !after_colon.as_bytes()[..2].iter().all(u8::is_ascii_digit) {
            return Err(invalid());
        }
        let second: i64 = after_colon[..2].parse().unwrap_or(99);
        if second > 59 {
            return Err(invalid());
        }
        (second, &after_colon[2..])
    } else {
        (0, rest)
    };
    let offset_seconds = if offset == "Z" {
        0
    } else if offset.len() == 6
        && (offset.starts_with('+') || offset.starts_with('-'))
        && offset.as_bytes()[3] == b':'
        && offset[1..3].bytes().all(|b| b.is_ascii_digit())
        && offset[4..6].bytes().all(|b| b.is_ascii_digit())
    {
        let offset_hour: i64 = offset[1..3].parse().unwrap_or(99);
        let offset_minute: i64 = offset[4..6].parse().unwrap_or(99);
        if offset_hour > 14 || offset_minute > 59 {
            return Err(invalid());
        }
        let magnitude = offset_hour * 3600 + offset_minute * 60;
        if offset.starts_with('-') {
            -magnitude
        } else {
            magnitude
        }
    } else {
        return Err(invalid());
    };
    let epoch = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second
        - offset_seconds;
    Ok((value.to_string(), epoch))
}

struct ValidatedCreate {
    leave_type: String,
    starts_at: String,
    ends_at: String,
    starts_epoch: i64,
    ends_epoch: i64,
    reason: String,
}

fn validate_create(request: CreateLeaveRequestRequest) -> Result<ValidatedCreate, ApiError> {
    let leave_type = validate_choice(
        "leaveType must be one of annual, sick, personal, unpaid, other.",
        Some(request.leave_type),
        &LEAVE_TYPES,
        "other",
    )?;
    let (starts_at, starts_epoch) = validate_timestamp(
        "startsAt must be an ISO-8601 timestamp with an explicit offset.",
        &request.starts_at,
    )?;
    let (ends_at, ends_epoch) = validate_timestamp(
        "endsAt must be an ISO-8601 timestamp with an explicit offset.",
        &request.ends_at,
    )?;
    if ends_epoch <= starts_epoch {
        return Err(ApiError::validation("endsAt must be after startsAt."));
    }
    if ends_epoch - starts_epoch > MAX_WINDOW_SECONDS {
        return Err(ApiError::validation(
            "A leave request can span at most 366 days.",
        ));
    }
    Ok(ValidatedCreate {
        leave_type,
        starts_at,
        ends_at,
        starts_epoch,
        ends_epoch,
        reason: validate_required_text("reason must be 1-1000 characters.", &request.reason, 1000)?,
    })
}

/// Maps a decision body to the target status and its
/// note; rejecting without a note is a validation error
/// so the requester always learns why.
fn validate_decide(
    request: DecideLeaveRequestRequest,
) -> Result<(&'static str, Option<String>), ApiError> {
    let decision = validate_choice(
        "decision must be one of approve, reject.",
        Some(request.decision),
        &["approve", "reject"],
        "approve",
    )?;
    let note = validate_optional_text(
        "decisionNote must be at most 1000 characters.",
        request.decision_note,
        1000,
    )?;
    if decision == "reject" && note.is_none() {
        return Err(ApiError::validation(
            "decisionNote is required when rejecting.",
        ));
    }
    Ok((
        if decision == "approve" {
            "approved"
        } else {
            "rejected"
        },
        note,
    ))
}

/// Builds the summary from raw aggregates, zero-filling
/// every status and leave type so the board renders the
/// same shape whether or not a bucket has rows yet.
fn summarize(
    total: i64,
    upcoming_approved: i64,
    by_status: &[(String, i64)],
    by_type: &[(String, i64, i64)],
    generated_at: String,
) -> LeaveRequestSummary {
    LeaveRequestSummary {
        total,
        upcoming_approved,
        by_status: STATUSES
            .iter()
            .map(|status| LeaveStatusCount {
                status: (*status).to_string(),
                count: by_status
                    .iter()
                    .find(|(name, _)| name == status)
                    .map_or(0, |(_, count)| *count),
            })
            .collect(),
        by_type: LEAVE_TYPES
            .iter()
            .map(|leave_type| {
                let (count, pending) = by_type
                    .iter()
                    .find(|(name, _, _)| name == leave_type)
                    .map_or((0, 0), |(_, count, pending)| (*count, *pending));
                LeaveTypeCount {
                    leave_type: (*leave_type).to_string(),
                    count,
                    pending,
                }
            })
            .collect(),
        generated_at,
    }
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn request_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "LEAVE_REQUEST_NOT_FOUND",
        "Leave request not found.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "LEAVE_REQUEST_INVALID_TRANSITION",
        "Only a pending leave request can be decided or cancelled.",
    )
}

fn self_decision() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "LEAVE_REQUEST_SELF_DECISION",
        "The requester cannot decide their own leave request.",
    )
}

fn overlap_conflict() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "LEAVE_REQUEST_OVERLAP",
        "The leave window overlaps another pending or approved leave request of the same person.",
    )
}

struct Caller {
    authorized: Authorized,
    center_id: String,
    is_decider: bool,
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<Caller, ApiError> {
    let authorized = rbac::require_permission(state, headers, permission).await?;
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
        .any(|role| allowed_roles.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        authorized,
        center_id,
        is_decider: DECIDER_ROLES
            .iter()
            .any(|role| roles.iter().any(|held| held == role)),
    })
}

/// Audit row inside the caller's transaction, so a
/// request change and its audit entry commit or roll
/// back together. Metadata carries ids, the leave type
/// and the status only -- never the reason or the
/// decision note.
struct AuditEntry<'a> {
    action: &'a str,
    leave_type: &'a str,
    status: &'a str,
    requested_by: &'a str,
}

async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    request_id: &str,
    entry: AuditEntry<'_>,
) -> Result<(), ApiError> {
    let metadata = serde_json::json!({
        "leaveType": entry.leave_type,
        "status": entry.status,
        "requestedById": entry.requested_by,
    })
    .to_string();
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, 'leave_request', $4, $5::jsonb)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(entry.action)
    .bind(request_id)
    .bind(metadata)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

const REQUEST_SELECT: &str = "SELECT lr.id::text AS id, \
    lr.requested_by::text AS requested_by, \
    requester.full_name AS requested_by_name, \
    lr.leave_type, lr.starts_at::text AS starts_at, \
    lr.ends_at::text AS ends_at, lr.reason, lr.status, \
    lr.decided_by::text AS decided_by, \
    decider.full_name AS decided_by_name, \
    lr.decided_at::text AS decided_at, lr.decision_note, \
    lr.created_at::text AS created_at, \
    lr.updated_at::text AS updated_at \
    FROM leave_requests lr \
    JOIN users requester ON requester.id = lr.requested_by \
    LEFT JOIN users decider ON decider.id = lr.decided_by";

/// Maps one database row; manual because sqlx is built
/// without the derive feature and the column count
/// exceeds tuple `FromRow`.
fn request_from_row(row: &sqlx::postgres::PgRow) -> Result<LeaveRequest, ApiError> {
    use sqlx::Row;
    Ok(LeaveRequest {
        id: row.try_get("id")?,
        requested_by: row.try_get("requested_by")?,
        requested_by_name: row.try_get("requested_by_name")?,
        leave_type: row.try_get("leave_type")?,
        starts_at: row.try_get("starts_at")?,
        ends_at: row.try_get("ends_at")?,
        reason: row.try_get("reason")?,
        status: row.try_get("status")?,
        decided_by: row.try_get("decided_by")?,
        decided_by_name: row.try_get("decided_by_name")?,
        decided_at: row.try_get("decided_at")?,
        decision_note: row.try_get("decision_note")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// One request of the caller's center; the caller still
/// applies the own-rows scope before returning it, so an
/// out-of-scope row answers the same not-found as a
/// missing or other-center one.
async fn fetch_request(
    pool: &sqlx::PgPool,
    center_id: &str,
    request_id: &str,
) -> Result<LeaveRequest, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{REQUEST_SELECT} WHERE lr.id = $1::uuid \
           AND lr.center_id = $2::uuid AND lr.deleted_at IS NULL"
    )))
    .bind(request_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => request_from_row(&row),
        None => Err(request_not_found()),
    }
}

fn require_visible(caller: &Caller, request: &LeaveRequest) -> Result<(), ApiError> {
    if can_view(
        caller.is_decider,
        request.requested_by == caller.authorized.user_id(),
    ) {
        Ok(())
    } else {
        Err(request_not_found())
    }
}

/// Locks one request row of the caller's center inside
/// the transaction, returning its status, leave type and
/// requester for the transition rules.
async fn lock_request(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    request_id: &str,
) -> Result<(String, String, String), ApiError> {
    let current = sqlx::query_as::<_, (String, String, String)>(
        "SELECT status, leave_type, requested_by::text \
         FROM leave_requests \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(request_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    current.ok_or_else(request_not_found)
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/teacher/leave-requests` — asks for
/// one's own leave.
#[utoipa::path(
    post,
    path = "/api/v1/teacher/leave-requests",
    tag = "teacher",
    description = "Ask for one's own teacher/TA leave (phase 3, feature 37): leaveType one of annual/sick/personal/unpaid/other, startsAt/endsAt ISO-8601 with offset (endsAt after startsAt, at most 366 days, no minimum lead time so retroactive sick leave is allowed), reason 1-1000 characters. The request starts pending; a window overlapping another pending or approved leave of the same person answers 409 LEAVE_REQUEST_OVERLAP. Recording or approving leave does not cancel sessions, post substitute requests or send notifications. Requires permission leave-requests:request (TEACHER/TA, own requests only).",
    request_body = CreateLeaveRequestRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created pending leave request", body = Envelope<LeaveRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_leave_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateLeaveRequestRequest>,
) -> Result<(StatusCode, Json<Envelope<LeaveRequest>>), ApiError> {
    let caller = authorize(&state, &headers, "leave-requests:request", &REQUESTER_ROLES).await?;
    let create = validate_create(request)?;

    let mut tx = state.pool.begin().await?;
    // Lock the requester row so two concurrent creates
    // for the same person serialize on the overlap
    // check; the exclusion constraint is the backstop.
    sqlx::query("SELECT id FROM users WHERE id = $1::uuid FOR UPDATE")
        .bind(caller.authorized.user_id())
        .fetch_one(&mut *tx)
        .await?;
    // Candidate windows narrowed in the query, the
    // half-open overlap rule itself applied here so it
    // is the same rule the unit tests pin down.
    let candidates = sqlx::query_as::<_, (i64, i64)>(
        "SELECT extract(epoch FROM starts_at)::bigint, \
             extract(epoch FROM ends_at)::bigint \
         FROM leave_requests \
         WHERE center_id = $1::uuid AND requested_by = $2::uuid \
           AND deleted_at IS NULL \
           AND status IN ('pending', 'approved') \
           AND starts_at < $4::timestamptz \
           AND ends_at > $3::timestamptz",
    )
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(&create.starts_at)
    .bind(&create.ends_at)
    .fetch_all(&mut *tx)
    .await?;
    if candidates
        .iter()
        .any(|(start, end)| windows_overlap(create.starts_epoch, create.ends_epoch, *start, *end))
    {
        return Err(overlap_conflict());
    }
    let request_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO leave_requests \
             (center_id, requested_by, leave_type, starts_at, \
              ends_at, reason, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4::timestamptz, \
              $5::timestamptz, $6, $2::uuid, $2::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(&create.leave_type)
    .bind(&create.starts_at)
    .bind(&create.ends_at)
    .bind(&create.reason)
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &request_id,
        AuditEntry {
            action: "leave_requests.request_created",
            leave_type: &create.leave_type,
            status: "pending",
            requested_by: caller.authorized.user_id(),
        },
    )
    .await?;
    tx.commit().await?;

    let created = fetch_request(&state.pool, &caller.center_id, &request_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/teacher/leave-requests` — leave
/// requests in the caller's scope, pending first.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/leave-requests",
    tag = "teacher",
    description = "List teacher/TA leave requests (phase 3, feature 37), pending first then soonest leave, paginated (page/perPage, default 20, max 100), optionally filtered by status (pending/approved/rejected/cancelled), leaveType, requesterId and a from/to window the leave must overlap. Scope is narrowed in the query: deciders (SUPER_ADMIN/ACADEMIC_MANAGER) see the whole center, teachers/TAs only their own requests. Requires permission leave-requests:read.",
    params(ListLeaveRequestsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of leave requests with meta", body = Envelope<Vec<LeaveRequest>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_leave_requests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListLeaveRequestsQuery>,
) -> Result<Json<Envelope<Vec<LeaveRequest>>>, ApiError> {
    let caller = authorize(&state, &headers, "leave-requests:read", &READER_ROLES).await?;
    let status = query
        .status
        .map(|value| {
            validate_choice(
                "status must be one of pending, approved, rejected, cancelled.",
                Some(value),
                &STATUSES,
                "pending",
            )
        })
        .transpose()?;
    let leave_type = query
        .leave_type
        .map(|value| {
            validate_choice(
                "leaveType must be one of annual, sick, personal, unpaid, other.",
                Some(value),
                &LEAVE_TYPES,
                "other",
            )
        })
        .transpose()?;
    let requester_id = query
        .requester_id
        .as_deref()
        .map(|value| validate_uuid("requesterId must be a user id.", value))
        .transpose()?;
    let from = query
        .from
        .as_deref()
        .map(|value| {
            validate_timestamp(
                "from must be an ISO-8601 timestamp with an explicit offset.",
                value,
            )
        })
        .transpose()?;
    let to = query
        .to
        .as_deref()
        .map(|value| {
            validate_timestamp(
                "to must be an ISO-8601 timestamp with an explicit offset.",
                value,
            )
        })
        .transpose()?;
    if let (Some((_, from_epoch)), Some((_, to_epoch))) = (&from, &to) {
        if to_epoch <= from_epoch {
            return Err(ApiError::validation("to must be after from."));
        }
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    // Scope inside the query: deciders center-wide,
    // everyone else their own rows only.
    let filters = "lr.center_id = $1::uuid AND lr.deleted_at IS NULL \
        AND ($2::text IS NULL OR lr.status = $2) \
        AND ($3::text IS NULL OR lr.leave_type = $3) \
        AND ($4::uuid IS NULL OR lr.requested_by = $4::uuid) \
        AND ($5::timestamptz IS NULL OR lr.ends_at > $5::timestamptz) \
        AND ($6::timestamptz IS NULL OR lr.starts_at < $6::timestamptz) \
        AND ($7 OR lr.requested_by = $8::uuid)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM leave_requests lr WHERE {filters}"
    )))
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(leave_type.as_deref())
    .bind(requester_id.as_deref())
    .bind(from.as_ref().map(|(text, _)| text.as_str()))
    .bind(to.as_ref().map(|(text, _)| text.as_str()))
    .bind(caller.is_decider)
    .bind(caller.authorized.user_id())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{REQUEST_SELECT} WHERE {filters} \
         ORDER BY (lr.status = 'pending') DESC, \
           lr.starts_at ASC, lr.created_at DESC \
         LIMIT $9 OFFSET $10"
    )))
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(leave_type.as_deref())
    .bind(requester_id.as_deref())
    .bind(from.as_ref().map(|(text, _)| text.as_str()))
    .bind(to.as_ref().map(|(text, _)| text.as_str()))
    .bind(caller.is_decider)
    .bind(caller.authorized.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.iter()
            .map(request_from_row)
            .collect::<Result<Vec<_>, _>>()?,
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/teacher/leave-requests/summary` — leave
/// board counts in the caller's scope.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/leave-requests/summary",
    tag = "teacher",
    description = "Teacher/TA leave board counts (phase 3, feature 37): total, upcomingApproved (approved leaves whose window has not ended yet), zero-filled counts by status (pending/approved/rejected/cancelled) and by leave type (all five types, each with its pending part). Same scope as the list: deciders count the whole center, teachers/TAs only their own requests. Requires permission leave-requests:read.",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The leave board summary", body = Envelope<LeaveRequestSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn leave_request_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<LeaveRequestSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "leave-requests:read", &READER_ROLES).await?;

    let scope = "center_id = $1::uuid AND deleted_at IS NULL \
        AND ($2 OR requested_by = $3::uuid)";
    let (total, upcoming_approved) = sqlx::query_as::<_, (i64, i64)>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*), \
           count(*) FILTER (WHERE status = 'approved' \
             AND ends_at > now()) \
         FROM leave_requests WHERE {scope}"
    )))
    .bind(&caller.center_id)
    .bind(caller.is_decider)
    .bind(caller.authorized.user_id())
    .fetch_one(&state.pool)
    .await?;
    let by_status = sqlx::query_as::<_, (String, i64)>(sqlx::AssertSqlSafe(format!(
        "SELECT status, count(*) FROM leave_requests \
         WHERE {scope} GROUP BY status"
    )))
    .bind(&caller.center_id)
    .bind(caller.is_decider)
    .bind(caller.authorized.user_id())
    .fetch_all(&state.pool)
    .await?;
    let by_type = sqlx::query_as::<_, (String, i64, i64)>(sqlx::AssertSqlSafe(format!(
        "SELECT leave_type, count(*), \
           count(*) FILTER (WHERE status = 'pending') \
         FROM leave_requests WHERE {scope} GROUP BY leave_type"
    )))
    .bind(&caller.center_id)
    .bind(caller.is_decider)
    .bind(caller.authorized.user_id())
    .fetch_all(&state.pool)
    .await?;
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(summarize(
        total,
        upcoming_approved,
        &by_status,
        &by_type,
        generated_at,
    )))
}

/// `GET /api/v1/teacher/leave-requests/{id}` — one leave
/// request in the caller's scope.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/leave-requests/{id}",
    tag = "teacher",
    description = "One teacher/TA leave request (phase 3, feature 37) with its decision fields. Deciders (SUPER_ADMIN/ACADEMIC_MANAGER) may read any request of the center, teachers/TAs only their own; a missing, other-center or out-of-scope request answers LEAVE_REQUEST_NOT_FOUND. Requires permission leave-requests:read.",
    params(("id" = String, Path, description = "Leave request id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The leave request", body = Envelope<LeaveRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_leave_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Json<Envelope<LeaveRequest>>, ApiError> {
    let caller = authorize(&state, &headers, "leave-requests:read", &READER_ROLES).await?;
    let request_id = validate_uuid("id must be a leave request id.", &request_id)
        .map_err(|_| request_not_found())?;
    let request = fetch_request(&state.pool, &caller.center_id, &request_id).await?;
    require_visible(&caller, &request)?;
    Ok(Envelope::ok(request))
}

/// `POST /api/v1/teacher/leave-requests/{id}/decide` —
/// approves or rejects one pending leave request.
#[utoipa::path(
    post,
    path = "/api/v1/teacher/leave-requests/{id}/decide",
    tag = "teacher",
    description = "Approve or reject one pending teacher/TA leave request (phase 3, feature 37): decision approve/reject, decisionNote up to 1000 characters and required when rejecting. Separation of duties: the requester deciding their own request answers 403 LEAVE_REQUEST_SELF_DECISION; a request that is no longer pending answers 422 LEAVE_REQUEST_INVALID_TRANSITION; a missing or other-center request answers LEAVE_REQUEST_NOT_FOUND. Approving records the leave only -- it does not cancel sessions, post substitute requests, adjust payroll or send a notification. Requires permission leave-requests:decide (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Leave request id")),
    request_body = DecideLeaveRequestRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The leave request after the decision", body = Envelope<LeaveRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn decide_leave_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
    Json(request): Json<DecideLeaveRequestRequest>,
) -> Result<Json<Envelope<LeaveRequest>>, ApiError> {
    let caller = authorize(&state, &headers, "leave-requests:decide", &DECIDER_ROLES).await?;
    let request_id = validate_uuid("id must be a leave request id.", &request_id)
        .map_err(|_| request_not_found())?;
    let (target_status, note) = validate_decide(request)?;

    let mut tx = state.pool.begin().await?;
    let (status, leave_type, requested_by) =
        lock_request(&mut tx, &caller.center_id, &request_id).await?;
    if requested_by == caller.authorized.user_id() {
        return Err(self_decision());
    }
    if !transition_allowed(&status) {
        return Err(invalid_transition());
    }
    sqlx::query(
        "UPDATE leave_requests \
         SET status = $3, decided_by = $4::uuid, \
             decided_at = now(), decision_note = $5, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&request_id)
    .bind(&caller.center_id)
    .bind(target_status)
    .bind(caller.authorized.user_id())
    .bind(note.as_deref())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &request_id,
        AuditEntry {
            action: if target_status == "approved" {
                "leave_requests.request_approved"
            } else {
                "leave_requests.request_rejected"
            },
            leave_type: &leave_type,
            status: target_status,
            requested_by: &requested_by,
        },
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_request(&state.pool, &caller.center_id, &request_id).await?;
    Ok(Envelope::ok(updated))
}

/// `POST /api/v1/teacher/leave-requests/{id}/cancel` —
/// cancels one's own pending leave request.
#[utoipa::path(
    post,
    path = "/api/v1/teacher/leave-requests/{id}/cancel",
    tag = "teacher",
    description = "Cancel one's own pending teacher/TA leave request (phase 3, feature 37): only the requester may cancel, and only while it is still pending; a request that is no longer pending answers 422 LEAVE_REQUEST_INVALID_TRANSITION, and a missing, other-center or somebody else's request answers LEAVE_REQUEST_NOT_FOUND. Cancelling frees the window for a new request. Requires permission leave-requests:request (TEACHER/TA).",
    params(("id" = String, Path, description = "Leave request id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The leave request after the cancel", body = Envelope<LeaveRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_leave_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Json<Envelope<LeaveRequest>>, ApiError> {
    let caller = authorize(&state, &headers, "leave-requests:request", &REQUESTER_ROLES).await?;
    let request_id = validate_uuid("id must be a leave request id.", &request_id)
        .map_err(|_| request_not_found())?;

    let mut tx = state.pool.begin().await?;
    let (status, leave_type, requested_by) =
        lock_request(&mut tx, &caller.center_id, &request_id).await?;
    if requested_by != caller.authorized.user_id() {
        return Err(request_not_found());
    }
    if !transition_allowed(&status) {
        return Err(invalid_transition());
    }
    sqlx::query(
        "UPDATE leave_requests \
         SET status = 'cancelled', updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&request_id)
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &request_id,
        AuditEntry {
            action: "leave_requests.request_cancelled",
            leave_type: &leave_type,
            status: "cancelled",
            requested_by: &requested_by,
        },
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_request(&state.pool, &caller.center_id, &request_id).await?;
    Ok(Envelope::ok(updated))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_request() -> CreateLeaveRequestRequest {
        CreateLeaveRequestRequest {
            leave_type: "annual".to_string(),
            starts_at: "2026-12-24T00:00:00+07:00".to_string(),
            ends_at: "2026-12-28T00:00:00+07:00".to_string(),
            reason: "Nghỉ phép năm cùng gia đình".to_string(),
        }
    }

    #[test]
    fn create_validation_trims_and_accepts_every_leave_type() {
        for leave_type in LEAVE_TYPES {
            let mut request = create_request();
            request.leave_type = leave_type.to_string();
            request.reason = "  Lý do nghỉ  ".to_string();
            let validated = validate_create(request).expect("valid create");
            assert_eq!(validated.leave_type, leave_type);
            assert_eq!(validated.reason, "Lý do nghỉ");
        }
        // Touching windows and a retroactive (past)
        // window are accepted: no minimum lead time.
        let mut past = create_request();
        past.starts_at = "2026-12-01T08:00+07:00".to_string();
        past.ends_at = "2026-12-01T17:00+07:00".to_string();
        assert!(validate_create(past).is_ok());
    }

    #[test]
    fn create_validation_rejects_bad_input() {
        let mut bad_type = create_request();
        bad_type.leave_type = "maternity".to_string();
        assert!(validate_create(bad_type).is_err());

        let mut blank_reason = create_request();
        blank_reason.reason = "   ".to_string();
        assert!(validate_create(blank_reason).is_err());

        let mut long_reason = create_request();
        long_reason.reason = "a".repeat(1001);
        assert!(validate_create(long_reason).is_err());

        let mut no_offset = create_request();
        no_offset.starts_at = "2026-12-24T00:00:00".to_string();
        assert!(validate_create(no_offset).is_err());

        // 2026 is not a leap year, so 29 February does
        // not exist.
        let mut bad_day = create_request();
        bad_day.starts_at = "2026-02-29T00:00:00+07:00".to_string();
        assert!(validate_create(bad_day).is_err());

        let mut reversed = create_request();
        reversed.ends_at = "2026-12-24T00:00:00+07:00".to_string();
        assert!(validate_create(reversed).is_err());

        let mut too_long = create_request();
        too_long.ends_at = "2028-01-01T00:00:00+07:00".to_string();
        assert!(validate_create(too_long).is_err());
    }

    #[test]
    fn timestamp_epochs_agree_across_offsets() {
        let (_, vietnam) =
            validate_timestamp("t", "2026-12-24T07:00:00+07:00").expect("offset form");
        let (_, utc) = validate_timestamp("t", "2026-12-24T00:00Z").expect("utc form");
        assert_eq!(vietnam, utc);
        // 2028 is a leap year: 29 February exists.
        assert!(validate_timestamp("t", "2028-02-29T00:00:00+07:00").is_ok());
        assert!(validate_timestamp("t", "2026-12-24T24:00:00+07:00").is_err());
        assert!(validate_timestamp("t", "2026-12-24T00:00:60+07:00").is_err());
        assert!(validate_timestamp("t", "2026-12-24T00:00:00+15:00").is_err());
    }

    #[test]
    fn overlapping_windows_conflict_but_touching_ones_do_not() {
        assert!(windows_overlap(0, 10, 5, 15));
        assert!(windows_overlap(5, 15, 0, 10));
        assert!(windows_overlap(0, 20, 5, 10));
        assert!(!windows_overlap(0, 10, 10, 20));
        assert!(!windows_overlap(10, 20, 0, 10));
        assert!(!windows_overlap(0, 5, 10, 20));
    }

    #[test]
    fn decide_validation_maps_decision_and_requires_reject_note() {
        let (status, note) = validate_decide(DecideLeaveRequestRequest {
            decision: "approve".to_string(),
            decision_note: None,
        })
        .expect("approve without note");
        assert_eq!(status, "approved");
        assert_eq!(note, None);

        let (status, note) = validate_decide(DecideLeaveRequestRequest {
            decision: "reject".to_string(),
            decision_note: Some("  Trùng kỳ thi cuối khoá  ".to_string()),
        })
        .expect("reject with note");
        assert_eq!(status, "rejected");
        assert_eq!(note.as_deref(), Some("Trùng kỳ thi cuối khoá"));

        // Rejecting silently is refused.
        assert!(validate_decide(DecideLeaveRequestRequest {
            decision: "reject".to_string(),
            decision_note: Some("   ".to_string()),
        })
        .is_err());
        assert!(validate_decide(DecideLeaveRequestRequest {
            decision: "maybe".to_string(),
            decision_note: None,
        })
        .is_err());
        assert!(validate_decide(DecideLeaveRequestRequest {
            decision: "approve".to_string(),
            decision_note: Some("a".repeat(1001)),
        })
        .is_err());
    }

    #[test]
    fn only_a_pending_request_can_move() {
        assert!(transition_allowed("pending"));
        assert!(!transition_allowed("approved"));
        assert!(!transition_allowed("rejected"));
        assert!(!transition_allowed("cancelled"));
    }

    #[test]
    fn scope_rules_follow_decider_and_owner() {
        // Deciders see the center, teachers/TAs only
        // their own requests.
        assert!(can_view(true, false));
        assert!(can_view(false, true));
        assert!(!can_view(false, false));
        assert!(can_view(true, true));
    }

    #[test]
    fn summary_zero_fills_statuses_and_types() {
        let summary = summarize(
            5,
            2,
            &[("pending".to_string(), 3), ("approved".to_string(), 2)],
            &[("annual".to_string(), 3, 2), ("sick".to_string(), 2, 1)],
            "2026-12-19T00:00:00Z".to_string(),
        );
        assert_eq!(summary.total, 5);
        assert_eq!(summary.upcoming_approved, 2);
        assert_eq!(summary.by_status.len(), 4);
        assert_eq!(summary.by_status[0].status, "pending");
        assert_eq!(summary.by_status[0].count, 3);
        assert_eq!(summary.by_status[2].status, "rejected");
        assert_eq!(summary.by_status[2].count, 0);
        assert_eq!(summary.by_type.len(), 5);
        assert_eq!(summary.by_type[0].leave_type, "annual");
        assert_eq!(summary.by_type[0].pending, 2);
        // A type with no rows at all is zero-filled.
        assert_eq!(summary.by_type[4].leave_type, "other");
        assert_eq!(summary.by_type[4].count, 0);
        assert_eq!(summary.by_type[4].pending, 0);
    }
}
