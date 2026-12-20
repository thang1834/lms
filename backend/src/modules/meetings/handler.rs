//! HTTP handlers for online meeting links and the
//! calendar feed (phase 6, feature 42). Staff or the
//! session teacher attach one live Zoom / Google Meet /
//! Microsoft Teams / other-https join link to a class
//! session; only people with a real tie to the session
//! (staff, session teacher/assistant, enrolled student,
//! linked parent) can see it, and each caller can
//! download their upcoming meetings as an iCalendar
//! (.ics) file for Google/Apple/Outlook Calendar.
//!
//! Boundary: meetings are created in the provider's own
//! product -- no provider API account, OAuth, recording,
//! provider attendance sync or two-way calendar sync in
//! this slice. Join URLs are validated server-side
//! (https only, provider host allowlist, no embedded
//! credentials) so a stored link cannot become a
//! phishing redirect.
//!
//! Assumptions pending the owner's word: one live link
//! per session (replacing soft-deletes the old row),
//! `CLASS_COORDINATOR` manages center-wide, `TEACHER` only
//! own sessions, the passcode is stored in plain text
//! because joiners must see it, and the .ics feed
//! covers the next 90 days.
//!
//! RBAC: `meetings:read` for the seven center roles
//! with a session tie (handler-narrowed),
//! `meetings:manage` for `SUPER_ADMIN`, `ACADEMIC_MANAGER`,
//! `CLASS_COORDINATOR` and `TEACHER`. Every handler also
//! requires a matrix role plus a center scope. Audit
//! metadata carries provider only -- never the join
//! URL, meeting code, passcode or notes.

use std::fmt::Write as _;

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that may read meeting links (handler-narrowed
/// to sessions the caller is tied to).
const READER_ROLES: [&str; 7] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "STUDENT",
    "PARENT",
];
/// Roles that may set or remove meeting links.
const MANAGER_ROLES: [&str; 4] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
];
/// Staff roles that see every meeting of the center.
const STAFF_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Hard cap on events in one .ics download.
const MAX_ICS_EVENTS: i64 = 500;

const PROVIDERS: [&str; 4] = ["zoom", "google_meet", "microsoft_teams", "other"];

/// Validates a join URL for a provider: https only, no
/// embedded credentials, host on the provider allowlist
/// (`other` accepts any public-looking host name).
fn valid_join_url(provider: &str, raw: &str) -> bool {
    let url = raw.trim();
    if url.len() > 2048 || url.chars().any(char::is_whitespace) {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if host.is_empty()
        || !host.contains('.')
        || host.starts_with('.')
        || host.ends_with('.')
        || host
            .chars()
            .any(|ch| !(ch.is_ascii_alphanumeric() || ch == '.' || ch == '-'))
    {
        return false;
    }
    match provider {
        "zoom" => host == "zoom.us" || host.ends_with(".zoom.us"),
        "google_meet" => host == "meet.google.com",
        "microsoft_teams" => host == "teams.microsoft.com" || host == "teams.live.com",
        "other" => {
            // Reject bare IP addresses and local names so
            // the link cannot point inside a network.
            !host
                .split('.')
                .all(|part| part.chars().all(|ch| ch.is_ascii_digit()))
                && host != "localhost"
                && !matches!(host.rsplit('.').next(), Some("local" | "internal"))
        }
        _ => false,
    }
}

/// Escapes one iCalendar text value (RFC 5545).
fn ics_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\\n");
            }
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Set or replace the meeting link of one session.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertMeetingRequest {
    /// `zoom`, `google_meet`, `microsoft_teams` or `other`.
    pub provider: String,
    /// Https join URL on the provider's own host.
    pub join_url: String,
    /// Optional meeting id/code shown to joiners.
    pub meeting_code: Option<String>,
    /// Optional passcode shown to joiners.
    pub passcode: Option<String>,
    /// Optional short note for joiners.
    pub notes: Option<String>,
}

/// One online meeting link with its session context.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeeting {
    pub id: String,
    pub class_session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub session_topic: Option<String>,
    pub starts_at: String,
    pub ends_at: String,
    pub provider: String,
    pub join_url: String,
    pub meeting_code: Option<String>,
    pub passcode: Option<String>,
    pub notes: Option<String>,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListMeetingsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional provider filter.
    pub provider: Option<String>,
    /// Include sessions that already ended (default false).
    pub include_past: Option<bool>,
}

// ---------------------------------------------------------------------
// Authorization and scope helpers
// ---------------------------------------------------------------------

struct Caller {
    authorized: Authorized,
    center_id: String,
    roles: Vec<String>,
}

impl Caller {
    fn has_role(&self, roles: &[&str]) -> bool {
        self.roles.iter().any(|role| roles.contains(&role.as_str()))
    }
}

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn meeting_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "MEETING_NOT_FOUND",
        "The requested meeting link does not exist.",
    )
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
        roles,
    })
}

/// SQL tie condition for read scope. Binds, in order:
/// center id, user id, staff flag, teacher flag,
/// student flag, parent flag. Aliases: `s` session,
/// `c` class.
const READ_SCOPE: &str = "s.center_id = $1::uuid AND s.deleted_at IS NULL \
     AND c.deleted_at IS NULL AND ( \
       $3::boolean \
       OR ($4::boolean AND (s.teacher_id = $2::uuid \
             OR s.assistant_id = $2::uuid \
             OR c.teacher_id = $2::uuid \
             OR c.assistant_id = $2::uuid)) \
       OR ($5::boolean AND EXISTS ( \
             SELECT 1 FROM enrollments e \
             WHERE e.class_id = c.id AND e.center_id = $1::uuid \
               AND e.student_id = $2::uuid \
               AND e.status = 'active' AND e.deleted_at IS NULL)) \
       OR ($6::boolean AND EXISTS ( \
             SELECT 1 FROM enrollments e \
             JOIN parent_student_links p \
               ON p.student_user_id = e.student_id \
              AND p.parent_user_id = $2::uuid \
              AND p.center_id = $1::uuid \
              AND p.deleted_at IS NULL \
             WHERE e.class_id = c.id AND e.center_id = $1::uuid \
               AND e.status = 'active' AND e.deleted_at IS NULL)))";

fn scope_flags(caller: &Caller) -> (bool, bool, bool, bool) {
    (
        caller.has_role(&STAFF_ROLES),
        caller.has_role(&["TEACHER", "TA"]),
        caller.has_role(&["STUDENT"]),
        caller.has_role(&["PARENT"]),
    )
}

const MEETING_COLUMNS: &str = "m.id::text AS id, \
     m.class_session_id::text AS class_session_id, \
     c.id::text AS class_id, c.code AS class_code, \
     c.name AS class_name, s.topic AS session_topic, \
     s.starts_at::text AS starts_at, s.ends_at::text AS ends_at, \
     m.provider, m.join_url, m.meeting_code, m.passcode, \
     m.notes, m.updated_at::text AS updated_at";

fn meeting_from_row(row: &sqlx::postgres::PgRow) -> Result<SessionMeeting, ApiError> {
    Ok(SessionMeeting {
        id: row.try_get("id")?,
        class_session_id: row.try_get("class_session_id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        session_topic: row.try_get("session_topic")?,
        starts_at: row.try_get("starts_at")?,
        ends_at: row.try_get("ends_at")?,
        provider: row.try_get("provider")?,
        join_url: row.try_get("join_url")?,
        meeting_code: row.try_get("meeting_code")?,
        passcode: row.try_get("passcode")?,
        notes: row.try_get("notes")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    action: &str,
    meeting_id: &str,
    provider: &str,
) -> Result<(), ApiError> {
    let metadata = serde_json::json!({ "provider": provider });
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, 'session_meeting', $4, $5::jsonb)",
    )
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(action)
    .bind(meeting_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Loads a session the caller may manage: staff any
/// session of the center, TEACHER only own sessions.
/// Anything else is indistinguishable from missing.
async fn manageable_session(
    state: &AppState,
    caller: &Caller,
    session_id: &str,
) -> Result<(), ApiError> {
    let staff = caller.has_role(&STAFF_ROLES);
    let found = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS ( \
           SELECT 1 FROM class_sessions s \
           JOIN classes c ON c.id = s.class_id \
           WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
             AND s.deleted_at IS NULL AND c.deleted_at IS NULL \
             AND s.status <> 'cancelled' \
             AND ($3::boolean OR s.teacher_id = $4::uuid \
                  OR c.teacher_id = $4::uuid))",
    )
    .bind(session_id)
    .bind(&caller.center_id)
    .bind(staff)
    .bind(caller.authorized.user_id())
    .fetch_one(&state.pool)
    .await?;
    if found {
        Ok(())
    } else {
        Err(meeting_not_found())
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

// ---------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/meetings` — meetings the caller is tied
/// to, soonest first.
#[utoipa::path(
    get,
    path = "/api/v1/meetings",
    tag = "meetings",
    description = "List online meeting links (feature 42) of sessions the caller is tied to: staff see the whole center, teacher/TA their sessions, students their enrolled classes, parents their linked children's classes. Upcoming only unless includePast. Requires permission meetings:read.",
    params(ListMeetingsQuery),
    responses((status = 200, description = "Meeting page", body = Envelope<Vec<SessionMeeting>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_meetings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListMeetingsQuery>,
) -> Result<Json<Envelope<Vec<SessionMeeting>>>, ApiError> {
    let caller = authorize(&state, &headers, "meetings:read", &READER_ROLES).await?;
    if let Some(provider) = &query.provider {
        if !PROVIDERS.contains(&provider.as_str()) {
            return Err(ApiError::validation(
                "provider must be zoom, google_meet, microsoft_teams or other.",
            ));
        }
    }
    let (staff, teacher, student, parent) = scope_flags(&caller);
    let include_past = query.include_past.unwrap_or(false);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let offset = (page - 1) * per_page;
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM session_meetings m \
         JOIN class_sessions s ON s.id = m.class_session_id \
         JOIN classes c ON c.id = s.class_id \
         WHERE m.center_id = $1::uuid AND m.deleted_at IS NULL \
           AND ({READ_SCOPE}) \
           AND ($7::text IS NULL OR m.provider = $7) \
           AND ($8::boolean OR s.ends_at >= now())"
    )))
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(staff)
    .bind(teacher)
    .bind(student)
    .bind(parent)
    .bind(&query.provider)
    .bind(include_past)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {MEETING_COLUMNS} FROM session_meetings m \
         JOIN class_sessions s ON s.id = m.class_session_id \
         JOIN classes c ON c.id = s.class_id \
         WHERE m.center_id = $1::uuid AND m.deleted_at IS NULL \
           AND ({READ_SCOPE}) \
           AND ($7::text IS NULL OR m.provider = $7) \
           AND ($8::boolean OR s.ends_at >= now()) \
         ORDER BY s.starts_at, m.id LIMIT $9 OFFSET $10"
    )))
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(staff)
    .bind(teacher)
    .bind(student)
    .bind(parent)
    .bind(&query.provider)
    .bind(include_past)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;
    let meetings = rows
        .iter()
        .map(meeting_from_row)
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(Envelope::paged(meetings, page_meta(page, per_page, total)))
}

/// `GET /api/v1/sessions/{id}/meeting` — the live link
/// of one session in the caller's scope.
#[utoipa::path(
    get,
    path = "/api/v1/sessions/{id}/meeting",
    tag = "meetings",
    description = "Get the live online meeting link of one class session the caller is tied to; sessions outside the caller's scope answer MEETING_NOT_FOUND. Requires permission meetings:read.",
    params(("id" = String, Path, description = "Class session id")),
    responses((status = 200, description = "Session meeting", body = Envelope<SessionMeeting>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_session_meeting(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Json<Envelope<SessionMeeting>>, ApiError> {
    let caller = authorize(&state, &headers, "meetings:read", &READER_ROLES).await?;
    let (staff, teacher, student, parent) = scope_flags(&caller);
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {MEETING_COLUMNS} FROM session_meetings m \
         JOIN class_sessions s ON s.id = m.class_session_id \
         JOIN classes c ON c.id = s.class_id \
         WHERE m.center_id = $1::uuid AND m.deleted_at IS NULL \
           AND s.id = $7::uuid AND ({READ_SCOPE})"
    )))
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(staff)
    .bind(teacher)
    .bind(student)
    .bind(parent)
    .bind(&session_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(meeting_not_found)?;
    Ok(Envelope::ok(meeting_from_row(&row)?))
}

/// `PUT /api/v1/sessions/{id}/meeting` — set or replace
/// the live link of one session.
#[utoipa::path(
    put,
    path = "/api/v1/sessions/{id}/meeting",
    tag = "meetings",
    description = "Set or replace the online meeting link of one class session (staff center-wide, TEACHER own sessions). The join URL must be https on the provider's host. Replacing soft-deletes the previous link; audit-logged with provider only. Requires permission meetings:manage.",
    params(("id" = String, Path, description = "Class session id")),
    request_body = UpsertMeetingRequest,
    responses((status = 200, description = "Session meeting", body = Envelope<SessionMeeting>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn upsert_session_meeting(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(request): Json<UpsertMeetingRequest>,
) -> Result<Json<Envelope<SessionMeeting>>, ApiError> {
    let caller = authorize(&state, &headers, "meetings:manage", &MANAGER_ROLES).await?;
    if !PROVIDERS.contains(&request.provider.as_str()) {
        return Err(ApiError::validation(
            "provider must be zoom, google_meet, microsoft_teams or other.",
        ));
    }
    if !valid_join_url(&request.provider, &request.join_url) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "MEETING_JOIN_URL_INVALID",
            "The join URL must be an https link on the provider's own host.",
        ));
    }
    let meeting_code = clean_optional(
        request.meeting_code,
        64,
        "meetingCode must be at most 64 characters.",
    )?;
    let passcode = clean_optional(
        request.passcode,
        64,
        "passcode must be at most 64 characters.",
    )?;
    let notes = clean_optional(request.notes, 500, "notes must be at most 500 characters.")?;
    manageable_session(&state, &caller, &session_id).await?;

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE session_meetings \
         SET deleted_at = now(), deleted_by = $2::uuid, \
             updated_at = now(), updated_by = $2::uuid \
         WHERE class_session_id = $1::uuid \
           AND center_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(&session_id)
    .bind(caller.authorized.user_id())
    .bind(&caller.center_id)
    .execute(&mut *tx)
    .await?;
    let meeting_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO session_meetings \
             (center_id, class_session_id, provider, join_url, \
              meeting_code, passcode, notes, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&session_id)
    .bind(&request.provider)
    .bind(request.join_url.trim())
    .bind(&meeting_code)
    .bind(&passcode)
    .bind(&notes)
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller,
        "meeting.link_set",
        &meeting_id,
        &request.provider,
    )
    .await?;
    tx.commit().await?;

    // Read back through the scoped path so the response
    // shape matches every other meeting read.
    get_session_meeting(State(state), headers, Path(session_id)).await
}

/// `DELETE /api/v1/sessions/{id}/meeting` — remove the
/// live link of one session.
#[utoipa::path(
    delete,
    path = "/api/v1/sessions/{id}/meeting",
    tag = "meetings",
    description = "Remove (soft-delete) the online meeting link of one class session (staff center-wide, TEACHER own sessions); audit-logged with provider only. Requires permission meetings:manage.",
    params(("id" = String, Path, description = "Class session id")),
    responses((status = 204, description = "Meeting link removed"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_session_meeting(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = authorize(&state, &headers, "meetings:manage", &MANAGER_ROLES).await?;
    manageable_session(&state, &caller, &session_id).await?;
    let mut tx = state.pool.begin().await?;
    let removed = sqlx::query(
        "UPDATE session_meetings \
         SET deleted_at = now(), deleted_by = $2::uuid, \
             updated_at = now(), updated_by = $2::uuid \
         WHERE class_session_id = $1::uuid \
           AND center_id = $3::uuid AND deleted_at IS NULL \
         RETURNING id::text AS id, provider",
    )
    .bind(&session_id)
    .bind(caller.authorized.user_id())
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(meeting_not_found)?;
    let meeting_id: String = removed.try_get("id")?;
    let provider: String = removed.try_get("provider")?;
    audit_tx(
        &mut tx,
        &caller,
        "meeting.link_removed",
        &meeting_id,
        &provider,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/meetings/calendar.ics` — the caller's
/// upcoming meetings as an iCalendar download.
#[utoipa::path(
    get,
    path = "/api/v1/meetings/calendar.ics",
    tag = "meetings",
    description = "Download the caller's upcoming online meetings (next 90 days, same scope as the list) as an iCalendar .ics file for Google/Apple/Outlook Calendar. Requires permission meetings:read.",
    responses((status = 200, description = "iCalendar document", content_type = "text/calendar", body = String), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn download_meeting_calendar(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let caller = authorize(&state, &headers, "meetings:read", &READER_ROLES).await?;
    let (staff, teacher, student, parent) = scope_flags(&caller);
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT m.id::text AS id, c.code AS class_code, \
                c.name AS class_name, s.topic AS session_topic, \
                m.provider, m.join_url, m.meeting_code, m.passcode, \
                to_char(s.starts_at AT TIME ZONE 'UTC', \
                        'YYYYMMDD\"T\"HH24MISS\"Z\"') AS dt_start, \
                to_char(s.ends_at AT TIME ZONE 'UTC', \
                        'YYYYMMDD\"T\"HH24MISS\"Z\"') AS dt_end, \
                to_char(now() AT TIME ZONE 'UTC', \
                        'YYYYMMDD\"T\"HH24MISS\"Z\"') AS dt_stamp \
         FROM session_meetings m \
         JOIN class_sessions s ON s.id = m.class_session_id \
         JOIN classes c ON c.id = s.class_id \
         WHERE m.center_id = $1::uuid AND m.deleted_at IS NULL \
           AND ({READ_SCOPE}) \
           AND s.ends_at >= now() \
           AND s.starts_at < now() + interval '90 days' \
         ORDER BY s.starts_at, m.id LIMIT $7"
    )))
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(staff)
    .bind(teacher)
    .bind(student)
    .bind(parent)
    .bind(MAX_ICS_EVENTS)
    .fetch_all(&state.pool)
    .await?;

    let mut body = String::from(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n\
         PRODID:-//LMS Center Platform//Meetings//VI\r\n\
         CALSCALE:GREGORIAN\r\nMETHOD:PUBLISH\r\n",
    );
    for row in &rows {
        let id: String = row.try_get("id")?;
        let class_code: String = row.try_get("class_code")?;
        let class_name: String = row.try_get("class_name")?;
        let topic: Option<String> = row.try_get("session_topic")?;
        let provider: String = row.try_get("provider")?;
        let join_url: String = row.try_get("join_url")?;
        let meeting_code: Option<String> = row.try_get("meeting_code")?;
        let passcode: Option<String> = row.try_get("passcode")?;
        let dt_start: String = row.try_get("dt_start")?;
        let dt_end: String = row.try_get("dt_end")?;
        let dt_stamp: String = row.try_get("dt_stamp")?;
        let summary = match &topic {
            Some(topic) if !topic.trim().is_empty() => {
                format!("{class_code} - {class_name}: {topic}")
            }
            _ => format!("{class_code} - {class_name}"),
        };
        let mut description = format!("Join ({provider}): {join_url}");
        if let Some(code) = &meeting_code {
            let _ = write!(description, "\nMeeting code: {code}");
        }
        if let Some(code) = &passcode {
            let _ = write!(description, "\nPasscode: {code}");
        }
        body.push_str("BEGIN:VEVENT\r\n");
        let _ = write!(body, "UID:{id}@lms-center-platform\r\n");
        let _ = write!(body, "DTSTAMP:{dt_stamp}\r\n");
        let _ = write!(body, "DTSTART:{dt_start}\r\n");
        let _ = write!(body, "DTEND:{dt_end}\r\n");
        let _ = write!(body, "SUMMARY:{}\r\n", ics_escape(&summary));
        let _ = write!(body, "DESCRIPTION:{}\r\n", ics_escape(&description));
        let _ = write!(body, "LOCATION:{}\r\n", ics_escape(&join_url));
        let _ = write!(body, "URL:{join_url}\r\n");
        body.push_str("END:VEVENT\r\n");
    }
    body.push_str("END:VCALENDAR\r\n");

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/calendar; charset=utf-8")
        .header(
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"lms-meetings.ics\"",
        )
        .body(axum::body::Body::from(body))
        .map_err(|_| ApiError::internal())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_url_provider_allowlist() {
        assert!(valid_join_url(
            "zoom",
            "https://us02web.zoom.us/j/123456789"
        ));
        assert!(valid_join_url("zoom", "https://zoom.us/j/123"));
        assert!(!valid_join_url("zoom", "https://zoom.us.evil.example/j/1"));
        assert!(!valid_join_url(
            "zoom",
            "https://meet.google.com/abc-defg-hij"
        ));
        assert!(valid_join_url(
            "google_meet",
            "https://meet.google.com/abc-defg-hij"
        ));
        assert!(valid_join_url(
            "microsoft_teams",
            "https://teams.microsoft.com/l/meetup-join/xyz"
        ));
        assert!(valid_join_url("other", "https://meet.example.com/room/1"));
        assert!(!valid_join_url("other", "http://meet.example.com/room/1"));
        assert!(!valid_join_url("other", "https://192.168.1.10/room"));
        assert!(!valid_join_url("other", "https://localhost/room"));
        assert!(!valid_join_url(
            "other",
            "https://user:pass@meet.example.com/room"
        ));
        assert!(!valid_join_url("zoom", "https://zoom.us/j/1 2"));
    }

    #[test]
    fn ics_text_is_escaped() {
        assert_eq!(
            ics_escape("Lop A, phong 1; tang 2\\3\nDong 2"),
            "Lop A\\, phong 1\\; tang 2\\\\3\\nDong 2"
        );
    }
}
