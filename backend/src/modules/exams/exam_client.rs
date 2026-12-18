//! Secure desktop exam client (phase 9, feature 92, issue
//! #164): exam-client sessions with preflight checks,
//! lock-down state claims, heartbeats and integrity events,
//! plus staff supervision next to the feature-93 board.
//!
//! A student starts a session bound to one quiz (preflight
//! before the exam) or to their own in-progress attempt.
//! The client reports preflight checks (network, audio,
//! font, display); the app version is evaluated by the
//! server against the feature-101 minimum-version policy,
//! and a forced policy refuses an outdated client with
//! `426 APP_VERSION_TOO_OLD`, exactly like device
//! registration. While sitting, the client heartbeats its
//! lock-down claims (fullscreen, and kiosk on the future
//! Tauri client) and reports integrity events (app switch,
//! screenshot attempt, clipboard, shortcut, focus loss);
//! the server derives each event's severity and mirrors
//! events of a live attempt into the `quiz_attempt_events`
//! log so the proctoring board alerts on them.
//!
//! This slice is the server plus the web seam: no Tauri
//! desktop app exists in the repo yet, so OS-level lock-down
//! (really blocking app switching, screenshots, clipboard
//! and system shortcuts) is a later client slice. Every
//! client claim is advisory, like the feature-93 warnings:
//! it never changes a score and never blocks the existing
//! exam flow, and grading trusts only the stored paper and
//! answers. Whether a secure client is mandatory per quiz
//! is an open owner decision; the default is not mandatory.
//!
//! One active session per student, mirroring the one live
//! exam session rule: starting a new session ends the
//! previous active one as abandoned in the same transaction
//! (client crash/restart recovery). A session lives at most
//! 12 hours; heartbeats or events past that end it as
//! expired instead of reviving it. Scope mirrors the other
//! exam slices: the caller's `center_id` scopes every row,
//! students see only their own sessions, `ACADEMIC_MANAGER`
//! and `EXAMINER` supervise the whole center, a `TEACHER`
//! only classes they teach, and anything outside scope
//! answers `EXAM_CLIENT_SESSION_NOT_FOUND`. Session start
//! and end are audit-logged, as is a staff member opening
//! one session or its event log.

use std::cmp::Ordering;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::exams::handler::{
    attempt_not_found, class_not_found, quiz_not_found, require_exams, trimmed_optional,
};
use crate::modules::teacher::handler::{caller_roles, has_role, permission_denied, require_center};

/// Issue role that runs exam-client sessions.
const STUDENT_ROLES: [&str; 1] = ["STUDENT"];
/// Issue roles that supervise sessions (feature 92).
const STAFF_ROLES: [&str; 3] = ["ACADEMIC_MANAGER", "TEACHER", "EXAMINER"];
/// Roles that supervise every class of the center; a plain
/// `TEACHER` is narrowed to classes they teach.
const WHOLE_CENTER_ROLES: [&str; 2] = ["ACADEMIC_MANAGER", "EXAMINER"];
/// Client platforms; `web` is the browser seam until the
/// Tauri client ships, the rest match feature 101.
const PLATFORMS: [&str; 6] = ["windows", "macos", "linux", "android", "ios", "web"];
/// Hard session lifetime cap in hours.
const SESSION_LIFETIME_HOURS: i64 = 12;
/// An active session whose last heartbeat is older than
/// this is flagged stale for supervision (the client is
/// expected to heartbeat roughly every 30 seconds).
const STALE_HEARTBEAT_SECONDS: i64 = 120;
/// Cap on client-reported events per session, so a broken
/// or hostile client cannot flood the integrity log.
const MAX_EVENTS_PER_SESSION: i64 = 500;
const MAX_DETAIL_CHARS: usize = 500;
const MAX_DEVICE_NAME_CHARS: usize = 120;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Preflight snapshot of one session. The booleans are
/// client-reported (`null` = check not run); `versionOk`
/// and `minimumVersion` are evaluated by the server
/// against the feature-101 policy. `status` is `passed`,
/// `warning` (an optional check failed or was skipped, or
/// the version is below a non-forced minimum) or `failed`
/// (network check failed). Advisory: it never blocks the
/// existing exam flow by itself.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ExamClientPreflight {
    pub network_ok: Option<bool>,
    pub network_latency_ms: Option<i64>,
    pub audio_ok: Option<bool>,
    pub font_ok: Option<bool>,
    pub display_ok: Option<bool>,
    pub version_ok: bool,
    pub minimum_version: Option<String>,
    pub status: String,
}

/// One secure exam-client session. Lock-down flags are
/// client claims (advisory); `status` is the effective
/// state, so an active session past its lifetime reads as
/// `expired` even before a heartbeat materializes it.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ExamClientSession {
    pub id: String,
    pub student_id: String,
    pub student_name: String,
    pub quiz_id: String,
    pub quiz_title: String,
    /// `quick`, `midterm` or `final_module`.
    pub quiz_kind: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    /// Bound attempt, when the session runs inside one.
    pub attempt_id: Option<String>,
    /// `windows`, `macos`, `linux`, `android`, `ios` or `web`.
    pub platform: String,
    /// `tauri` (future desktop client) or `web` (browser seam).
    pub client_kind: String,
    pub app_version: String,
    pub device_name: Option<String>,
    pub os_version: Option<String>,
    /// `active`, `ended` or `expired` (effective state).
    pub status: String,
    /// `submitted`, `abandoned` or `expired` once finished.
    pub end_reason: Option<String>,
    pub preflight: ExamClientPreflight,
    /// Lock-down state claimed by the client (advisory).
    pub fullscreen_active: bool,
    pub kiosk_active: bool,
    pub started_at: String,
    pub last_heartbeat_at: String,
    pub heartbeat_count: i64,
    /// True while active but silent past the stale window.
    pub is_stale: bool,
    pub expires_at: String,
    pub ended_at: Option<String>,
    pub event_count: i64,
    pub critical_event_count: i64,
    pub last_event_type: Option<String>,
    pub last_event_at: Option<String>,
}

/// One client-reported integrity event of a session, with
/// the severity the server derived from its type.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ExamClientEvent {
    pub id: String,
    pub session_id: String,
    pub attempt_id: Option<String>,
    pub event_type: String,
    /// `info`, `warning` or `critical` (server-derived).
    pub severity: String,
    pub detail: Option<String>,
    pub occurred_at: String,
}

/// Preflight checks the client ran before the exam;
/// absent fields mean the check was not run.
#[derive(Deserialize, ToSchema, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct PreflightReport {
    pub network_ok: Option<bool>,
    pub network_latency_ms: Option<i64>,
    pub audio_ok: Option<bool>,
    pub font_ok: Option<bool>,
    pub display_ok: Option<bool>,
}

/// Start one exam-client session. Bind it to the caller's
/// own in-progress `attemptId`, or to a published, enrolled
/// `quizId` for a preflight-only session before the attempt
/// exists. Starting ends any previous active session of the
/// student as abandoned.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct StartExamClientSessionRequest {
    pub quiz_id: Option<String>,
    pub attempt_id: Option<String>,
    pub platform: String,
    pub client_kind: String,
    pub app_version: String,
    pub device_name: Option<String>,
    pub os_version: Option<String>,
    pub preflight: Option<PreflightReport>,
    pub fullscreen_active: Option<bool>,
    pub kiosk_active: Option<bool>,
}

/// Heartbeat body: the current lock-down claims. Absent
/// flags keep their previous value.
#[derive(Deserialize, ToSchema, Default)]
#[serde(rename_all = "camelCase")]
pub struct ExamClientHeartbeatRequest {
    pub fullscreen_active: Option<bool>,
    pub kiosk_active: Option<bool>,
}

/// Report one integrity event on the caller's own active
/// session. Severity is derived by the server.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportExamClientEventRequest {
    pub event_type: String,
    pub detail: Option<String>,
}

/// End the caller's own session: `submitted` after handing
/// in the paper, `abandoned` when leaving without
/// submitting. `expired` is recorded by the server only.
/// Ending an already finished session returns it unchanged.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EndExamClientSessionRequest {
    pub reason: String,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct OwnExamClientSessionsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `active`, `ended`, `expired` or `all` (default).
    pub status: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct ExamClientSupervisionQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub quiz_id: Option<String>,
    pub class_id: Option<String>,
    /// `active` (default), `ended`, `expired` or `all`.
    pub state: Option<String>,
    /// Free-text match over the student name.
    pub q: Option<String>,
    /// Only sessions with at least one integrity event.
    pub alert_only: Option<bool>,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct ExamClientEventsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

// ---------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------

/// Parses a dotted numeric version (`1`, `1.2`, `1.2.3.4`),
/// the same rule as feature 101.
fn parse_version(raw: &str) -> Option<Vec<u64>> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 32 {
        return None;
    }
    let parts: Vec<&str> = raw.split('.').collect();
    if parts.len() > 4 {
        return None;
    }
    let mut parsed = Vec::with_capacity(parts.len());
    for part in parts {
        if part.is_empty() || part.len() > 6 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        parsed.push(part.parse::<u64>().ok()?);
    }
    Some(parsed)
}

/// Compares two parsed versions, padding the shorter with
/// zeros (`1.2` equals `1.2.0`).
fn compare_versions(left: &[u64], right: &[u64]) -> Ordering {
    for index in 0..left.len().max(right.len()) {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        match a.cmp(&b) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    Ordering::Equal
}

/// Whether `app_version` is below `minimum` (no minimum
/// never blocks, the feature-101 safe default).
fn version_below_minimum(app_version: &str, minimum: Option<&str>) -> bool {
    let Some(minimum) = minimum.and_then(parse_version) else {
        return false;
    };
    let current = parse_version(app_version).unwrap_or_default();
    compare_versions(&current, &minimum) == Ordering::Less
}

/// Evaluates a preflight report into `passed`, `warning`
/// or `failed`. A failed network check fails the
/// preflight; a skipped network check, any optional check
/// failed or skipped, or a version below a non-forced
/// minimum warns; everything green passes. A version below
/// a forced minimum never reaches this evaluation (the
/// start answers `426 APP_VERSION_TOO_OLD` first).
/// Server version evaluation fed into the preflight. An
/// enum instead of a bool so a call site cannot silently
/// invert it (clippy config: no bool params).
#[derive(Clone, Copy, PartialEq, Eq)]
enum VersionGate {
    Ok,
    BelowMinimum,
}

fn evaluate_preflight(report: &PreflightReport, version: VersionGate) -> &'static str {
    if report.network_ok == Some(false) {
        return "failed";
    }
    let optional = [report.audio_ok, report.font_ok, report.display_ok];
    if report.network_ok != Some(true)
        || optional.iter().any(|check| *check != Some(true))
        || version == VersionGate::BelowMinimum
    {
        return "warning";
    }
    "passed"
}

/// Severity the server assigns to one client event type,
/// or `None` for a type the client may not report.
/// Screenshot and app-switch attempts are the signals a
/// lock-down client exists to catch, so they are critical;
/// focus loss and window blur are everyday noise (info).
fn event_severity(event_type: &str) -> Option<&'static str> {
    match event_type {
        "screenshot_attempt" | "app_switch" => Some("critical"),
        "clipboard_copy" | "clipboard_paste" | "shortcut_attempt" | "fullscreen_exit"
        | "tab_hidden" => Some("warning"),
        "focus_loss" | "window_blur" => Some("info"),
        _ => None,
    }
}

/// The `quiz_attempt_events` type an exam-client event
/// mirrors into, so the feature-93 proctoring board alerts
/// on secure-client signals next to tab switches.
fn attempt_event_mirror(event_type: &str) -> Option<&'static str> {
    match event_type {
        "app_switch" => Some("app_switch"),
        "screenshot_attempt" => Some("screenshot_attempt"),
        "shortcut_attempt" => Some("shortcut_attempt"),
        "clipboard_copy" => Some("copy_attempt"),
        "clipboard_paste" => Some("paste_attempt"),
        "fullscreen_exit" => Some("fullscreen_exit"),
        "tab_hidden" => Some("tab_hidden"),
        "focus_loss" | "window_blur" => Some("window_blur"),
        _ => None,
    }
}

/// Validates the client end reason; `expired` is recorded
/// by the server only.
fn validate_end_reason(raw: &str) -> Result<&'static str, ApiError> {
    match raw {
        "submitted" => Ok("submitted"),
        "abandoned" => Ok("abandoned"),
        _ => Err(ApiError::validation(
            "reason must be submitted or abandoned.",
        )),
    }
}

/// Effective session state at `now_epoch`: an active
/// session past its lifetime reads as expired, and an
/// active session silent past the stale window is flagged
/// stale for supervision. Returns `(status, is_stale)`.
fn effective_state(
    stored_status: &str,
    now_epoch: i64,
    expires_epoch: i64,
    last_heartbeat_epoch: i64,
) -> (&'static str, bool) {
    match stored_status {
        "active" if now_epoch > expires_epoch => ("expired", false),
        "active" => (
            "active",
            now_epoch - last_heartbeat_epoch > STALE_HEARTBEAT_SECONDS,
        ),
        "expired" => ("expired", false),
        _ => ("ended", false),
    }
}

/// Maps a list `status`/`state` filter to a stored status;
/// `default_active` picks the supervision default.
/// Which sessions a list shows when no filter is sent. An
/// enum instead of a bool (clippy config: no bool params).
#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusDefault {
    All,
    Active,
}

fn status_filter(
    raw: Option<&str>,
    default: StatusDefault,
) -> Result<Option<&'static str>, ApiError> {
    match raw {
        None if default == StatusDefault::Active => Ok(Some("active")),
        None | Some("all") => Ok(None),
        Some("active") => Ok(Some("active")),
        Some("ended") => Ok(Some("ended")),
        Some("expired") => Ok(Some("expired")),
        Some(_) => Err(ApiError::validation(
            "status must be active, ended, expired or all.",
        )),
    }
}

fn session_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "EXAM_CLIENT_SESSION_NOT_FOUND",
        "Exam client session not found.",
    )
}

fn session_not_active() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "EXAM_CLIENT_SESSION_NOT_ACTIVE",
        "This exam client session has already ended.",
    )
}

fn session_expired() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "EXAM_CLIENT_SESSION_EXPIRED",
        "This exam client session has expired; start a new one.",
    )
}

// ---------------------------------------------------------------------
// Scope and row loading
// ---------------------------------------------------------------------

/// Whether the caller supervises the whole center.
fn whole_center(roles: &[String]) -> bool {
    has_role(roles, &WHOLE_CENTER_ROLES)
}

/// Whether the caller may supervise sessions of a class
/// taught by `class_teacher_id`.
fn staff_scope_allows(roles: &[String], caller_id: &str, class_teacher_id: Option<&str>) -> bool {
    whole_center(roles) || (has_role(roles, &["TEACHER"]) && class_teacher_id == Some(caller_id))
}

/// Requires either the student permission (own sessions) or
/// the staff read permission, a center scope and a matching
/// matrix role; returns caller, center id and role codes.
async fn require_reader(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(Authorized, String, Vec<String>), ApiError> {
    let caller = match rbac::require_permission(state, headers, "exam-client:use").await {
        Ok(caller) => caller,
        Err(_) => rbac::require_permission(state, headers, "exam-client:read").await?,
    };
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_role(&roles, &STUDENT_ROLES) && !has_role(&roles, &STAFF_ROLES) {
        return Err(permission_denied());
    }
    Ok((caller, center_id, roles))
}

/// Session row columns (aliases `s`/`z`/`c`/`u`), shared by
/// the lists and the single-session reload.
fn session_columns() -> &'static str {
    "s.id::text AS id, s.student_id::text AS student_id, \
     u.full_name AS student_name, \
     s.quiz_id::text AS quiz_id, z.title AS quiz_title, z.quiz_kind, \
     s.class_id::text AS class_id, c.code AS class_code, \
     c.name AS class_name, c.teacher_id::text AS class_teacher_id, \
     s.attempt_id::text AS attempt_id, \
     s.platform, s.client_kind, s.app_version, s.device_name, \
     s.os_version, s.status, s.end_reason, \
     s.network_ok, s.network_latency_ms, s.audio_ok, s.font_ok, \
     s.display_ok, s.version_ok, s.minimum_version, s.preflight_status, \
     s.fullscreen_active, s.kiosk_active, \
     s.started_at::text AS started_at, \
     s.last_heartbeat_at::text AS last_heartbeat_at, \
     s.heartbeat_count, s.expires_at::text AS expires_at, \
     s.ended_at::text AS ended_at, \
     floor(extract(epoch FROM now()))::bigint AS now_epoch, \
     floor(extract(epoch FROM s.expires_at))::bigint AS expires_epoch, \
     floor(extract(epoch FROM s.last_heartbeat_at))::bigint \
       AS last_heartbeat_epoch, \
     (SELECT count(*) FROM exam_client_events ev \
       WHERE ev.session_id = s.id AND ev.deleted_at IS NULL) \
       AS event_count, \
     (SELECT count(*) FROM exam_client_events ev \
       WHERE ev.session_id = s.id AND ev.deleted_at IS NULL \
         AND ev.severity = 'critical') AS critical_event_count, \
     (SELECT ev.event_type FROM exam_client_events ev \
       WHERE ev.session_id = s.id AND ev.deleted_at IS NULL \
       ORDER BY ev.occurred_at DESC, ev.id DESC LIMIT 1) \
       AS last_event_type, \
     (SELECT ev.occurred_at::text FROM exam_client_events ev \
       WHERE ev.session_id = s.id AND ev.deleted_at IS NULL \
       ORDER BY ev.occurred_at DESC, ev.id DESC LIMIT 1) \
       AS last_event_at"
}

fn session_from_row(row: &sqlx::postgres::PgRow) -> Result<ExamClientSession, ApiError> {
    let stored_status: String = row.try_get("status")?;
    let (status, is_stale) = effective_state(
        &stored_status,
        row.try_get("now_epoch")?,
        row.try_get("expires_epoch")?,
        row.try_get("last_heartbeat_epoch")?,
    );
    // A derived expiry (stored active, past its lifetime)
    // presents the expiry as its end until a heartbeat or
    // end call materializes it.
    let derived_expired = status == "expired" && stored_status == "active";
    let expires_at: String = row.try_get("expires_at")?;
    Ok(ExamClientSession {
        id: row.try_get("id")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        quiz_id: row.try_get("quiz_id")?,
        quiz_title: row.try_get("quiz_title")?,
        quiz_kind: row.try_get("quiz_kind")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        attempt_id: row.try_get("attempt_id")?,
        platform: row.try_get("platform")?,
        client_kind: row.try_get("client_kind")?,
        app_version: row.try_get("app_version")?,
        device_name: row.try_get("device_name")?,
        os_version: row.try_get("os_version")?,
        status: status.to_string(),
        end_reason: if derived_expired {
            Some("expired".to_string())
        } else {
            row.try_get("end_reason")?
        },
        preflight: ExamClientPreflight {
            network_ok: row.try_get("network_ok")?,
            network_latency_ms: row.try_get("network_latency_ms")?,
            audio_ok: row.try_get("audio_ok")?,
            font_ok: row.try_get("font_ok")?,
            display_ok: row.try_get("display_ok")?,
            version_ok: row.try_get("version_ok")?,
            minimum_version: row.try_get("minimum_version")?,
            status: row.try_get("preflight_status")?,
        },
        fullscreen_active: row.try_get("fullscreen_active")?,
        kiosk_active: row.try_get("kiosk_active")?,
        started_at: row.try_get("started_at")?,
        last_heartbeat_at: row.try_get("last_heartbeat_at")?,
        heartbeat_count: row.try_get("heartbeat_count")?,
        is_stale,
        ended_at: if derived_expired {
            Some(expires_at.clone())
        } else {
            row.try_get("ended_at")?
        },
        expires_at,
        event_count: row.try_get("event_count")?,
        critical_event_count: row.try_get("critical_event_count")?,
        last_event_type: row.try_get("last_event_type")?,
        last_event_at: row.try_get("last_event_at")?,
    })
}

/// Reloads one session after a write committed. Scope was
/// already checked by the caller.
async fn load_session(
    state: &AppState,
    center_id: &str,
    session_id: &str,
) -> Result<ExamClientSession, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM exam_client_sessions s \
         JOIN quizzes z ON z.id = s.quiz_id \
         JOIN classes c ON c.id = s.class_id \
         JOIN users u ON u.id = s.student_id \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL",
        session_columns()
    )))
    .bind(session_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(session_not_found());
    };
    session_from_row(&row)
}

/// Loads the scope facts of one session (owner and class
/// teacher) for a reader; a session outside the caller's
/// center answers the same not-found as a missing one.
async fn load_session_scope(
    state: &AppState,
    center_id: &str,
    session_id: &str,
) -> Result<(String, Option<String>), ApiError> {
    if uuid::Uuid::parse_str(session_id).is_err() {
        return Err(session_not_found());
    }
    let row = sqlx::query(
        "SELECT s.student_id::text AS student_id, \
                c.teacher_id::text AS class_teacher_id \
         FROM exam_client_sessions s \
         JOIN classes c ON c.id = s.class_id \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL",
    )
    .bind(session_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(session_not_found());
    };
    Ok((row.try_get("student_id")?, row.try_get("class_teacher_id")?))
}

/// Whether a reader may open one session: the owning
/// student, or staff inside their supervision scope.
/// Returns true when the access is a staff view (audited).
fn reader_access(
    roles: &[String],
    caller_id: &str,
    student_id: &str,
    class_teacher_id: Option<&str>,
) -> Result<bool, ApiError> {
    if has_role(roles, &STUDENT_ROLES) && student_id == caller_id {
        return Ok(false);
    }
    if has_role(roles, &STAFF_ROLES) && staff_scope_allows(roles, caller_id, class_teacher_id) {
        return Ok(true);
    }
    Err(session_not_found())
}

/// Audit-logs one exam-client action inside the caller's
/// transaction, outcome in the metadata.
async fn audit_session_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    action: &str,
    session_id: &str,
    metadata: serde_json::Value,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, 'exam_client_session', $4, $5::jsonb)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(session_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Audit-logs a staff view of one session (outside a
/// transaction; the read itself already happened).
async fn audit_staff_view(
    state: &AppState,
    center_id: &str,
    actor_user_id: &str,
    session_id: &str,
    view: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, 'exam_client.session_viewed', \
                 'exam_client_session', $3, $4::jsonb)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(session_id)
    .bind(serde_json::json!({ "view": view }).to_string())
    .execute(&state.pool)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Student handlers
// ---------------------------------------------------------------------

#[utoipa::path(
    post,
    path = "/api/v1/exam-client/sessions",
    tag = "exams",
    description = "Start a secure exam-client session (feature 92) bound to the caller's own in-progress attemptId, or to a published enrolled quizId for a preflight-only session. The client reports preflight checks (network/audio/font/display) and lock-down claims; the server evaluates appVersion against the feature-101 minimum-version policy of the platform and answers 426 APP_VERSION_TOO_OLD below a forced minimum (no session created), while below a non-forced minimum the session starts with versionOk=false and a warning preflight. Starting ends any previous active session of the student as abandoned. Client claims are advisory and never block the existing exam flow. Another student's attempt answers QUIZ_ATTEMPT_NOT_FOUND, an unpublished/unenrolled quiz QUIZ_NOT_FOUND. Requires permission exam-client:use (STUDENT only).",
    request_body = StartExamClientSessionRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Started exam-client session", body = Envelope<ExamClientSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn start_exam_client_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<StartExamClientSessionRequest>,
) -> Result<(StatusCode, Json<Envelope<ExamClientSession>>), ApiError> {
    let (caller, center_id, _roles) =
        require_exams(&state, &headers, "exam-client:use", &STUDENT_ROLES).await?;
    if !PLATFORMS.contains(&body.platform.as_str()) {
        return Err(ApiError::validation(
            "platform must be windows, macos, linux, android, ios or web.",
        ));
    }
    // The web seam runs in a browser; the Tauri client is a
    // native install. A mismatch is a broken client build.
    let kind_matches = (body.platform == "web") == (body.client_kind == "web")
        && ["tauri", "web"].contains(&body.client_kind.as_str());
    if !kind_matches {
        return Err(ApiError::validation(
            "clientKind must be web for the web platform and tauri for native platforms.",
        ));
    }
    if parse_version(&body.app_version).is_none() {
        return Err(ApiError::validation(
            "appVersion must be a dotted numeric version like 1.2.3.",
        ));
    }
    let device_name = trimmed_optional(
        body.device_name.as_deref(),
        MAX_DEVICE_NAME_CHARS,
        "deviceName must be at most 120 characters.",
    )?;
    let os_version = trimmed_optional(
        body.os_version.as_deref(),
        MAX_DEVICE_NAME_CHARS,
        "osVersion must be at most 120 characters.",
    )?;
    let preflight = body.preflight.clone().unwrap_or_default();
    if let Some(latency) = preflight.network_latency_ms {
        if !(0..=600_000).contains(&latency) {
            return Err(ApiError::validation(
                "networkLatencyMs must be between 0 and 600000.",
            ));
        }
    }
    if body.quiz_id.is_none() && body.attempt_id.is_none() {
        return Err(ApiError::validation(
            "quizId or attemptId is required to bind the session.",
        ));
    }

    // Resolve the binding: an attempt pins quiz and class;
    // a quiz-only session must be published and enrolled,
    // the same scope the student quiz list applies.
    let (quiz_id, class_id, attempt_id) = if let Some(attempt_id) = body.attempt_id.as_deref() {
        if uuid::Uuid::parse_str(attempt_id).is_err() {
            return Err(attempt_not_found());
        }
        let row = sqlx::query(
            "SELECT student_id::text AS student_id, status, \
                    quiz_id::text AS quiz_id, class_id::text AS class_id \
             FROM quiz_attempts \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL",
        )
        .bind(attempt_id)
        .bind(&center_id)
        .fetch_optional(&state.pool)
        .await?;
        let Some(row) = row else {
            return Err(attempt_not_found());
        };
        if row.try_get::<String, _>("student_id")? != caller.user_id() {
            return Err(attempt_not_found());
        }
        let quiz_id: String = row.try_get("quiz_id")?;
        if let Some(requested) = body.quiz_id.as_deref() {
            if requested != quiz_id {
                return Err(ApiError::validation(
                    "quizId does not match the attempt's quiz.",
                ));
            }
        }
        if row.try_get::<String, _>("status")? != "in_progress" {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "QUIZ_ATTEMPT_NOT_IN_PROGRESS",
                "This attempt is no longer in progress.",
            ));
        }
        (
            quiz_id,
            row.try_get::<String, _>("class_id")?,
            Some(attempt_id.to_string()),
        )
    } else {
        let quiz_id = body.quiz_id.as_deref().unwrap_or_default();
        if uuid::Uuid::parse_str(quiz_id).is_err() {
            return Err(quiz_not_found());
        }
        let class_id: Option<String> = sqlx::query_scalar(
            "SELECT z.class_id::text FROM quizzes z \
             WHERE z.id = $1::uuid AND z.center_id = $2::uuid \
               AND z.deleted_at IS NULL AND z.status = 'published' \
               AND EXISTS (SELECT 1 FROM enrollments e \
                    WHERE e.class_id = z.class_id \
                      AND e.student_id = $3::uuid \
                      AND e.status = 'active' AND e.deleted_at IS NULL)",
        )
        .bind(quiz_id)
        .bind(&center_id)
        .bind(caller.user_id())
        .fetch_optional(&state.pool)
        .await?;
        let Some(class_id) = class_id else {
            return Err(quiz_not_found());
        };
        (quiz_id.to_string(), class_id, None)
    };

    // Feature-101 minimum-version policy of the platform;
    // the web seam has no policy row and never blocks.
    let policy = if body.platform == "web" {
        None
    } else {
        sqlx::query(
            "SELECT minimum_version, latest_version, force_update, \
                    update_url, message \
             FROM app_version_policies \
             WHERE center_id = $1::uuid AND platform = $2 \
               AND deleted_at IS NULL",
        )
        .bind(&center_id)
        .bind(&body.platform)
        .fetch_optional(&state.pool)
        .await?
    };
    let minimum_version: Option<String> = match &policy {
        Some(row) => row.try_get("minimum_version")?,
        None => None,
    };
    let below_minimum = version_below_minimum(&body.app_version, minimum_version.as_deref());
    let force_update: bool = match &policy {
        Some(row) => row.try_get("force_update")?,
        None => false,
    };
    if below_minimum && force_update {
        let mut error = ApiError::new(
            StatusCode::UPGRADE_REQUIRED,
            "APP_VERSION_TOO_OLD",
            "This app version is too old; update to continue.",
        );
        error.details = Some(serde_json::json!({
            "platform": body.platform,
            "appVersion": body.app_version,
            "minimumVersion": minimum_version,
            "latestVersion": policy
                .as_ref()
                .and_then(|row| row.try_get::<Option<String>, _>("latest_version").ok())
                .flatten(),
            "forceUpdate": true,
            "updateUrl": policy
                .as_ref()
                .and_then(|row| row.try_get::<Option<String>, _>("update_url").ok())
                .flatten(),
            "message": policy
                .as_ref()
                .and_then(|row| row.try_get::<Option<String>, _>("message").ok())
                .flatten(),
        }));
        return Err(error);
    }
    let version_ok = !below_minimum;
    let preflight_status = evaluate_preflight(
        &preflight,
        if version_ok {
            VersionGate::Ok
        } else {
            VersionGate::BelowMinimum
        },
    );

    let mut tx = state.pool.begin().await?;
    // One active session per student: a fresh start ends
    // the previous one as abandoned (crash/restart
    // recovery), audit-logged in the same transaction.
    let previous: Vec<String> = sqlx::query_scalar(
        "SELECT id::text FROM exam_client_sessions \
         WHERE student_id = $1::uuid AND status = 'active' \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(caller.user_id())
    .fetch_all(&mut *tx)
    .await?;
    for previous_id in &previous {
        sqlx::query(
            "UPDATE exam_client_sessions \
             SET status = 'ended', end_reason = 'abandoned', \
                 ended_at = now(), updated_at = now(), \
                 updated_by = $2::uuid \
             WHERE id = $1::uuid",
        )
        .bind(previous_id)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
        audit_session_tx(
            &mut tx,
            &center_id,
            caller.user_id(),
            "exam_client.session_ended",
            previous_id,
            serde_json::json!({ "reason": "abandoned", "superseded": true }),
        )
        .await?;
    }
    let session_id: String = sqlx::query_scalar(
        "INSERT INTO exam_client_sessions \
             (center_id, student_id, quiz_id, class_id, attempt_id, \
              platform, client_kind, app_version, device_name, \
              os_version, network_ok, network_latency_ms, audio_ok, \
              font_ok, display_ok, version_ok, minimum_version, \
              preflight_status, fullscreen_active, kiosk_active, \
              expires_at, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, \
                 $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, \
                 $17, $18, $19, $20, \
                 now() + make_interval(hours => $21), \
                 $2::uuid, $2::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&quiz_id)
    .bind(&class_id)
    .bind(attempt_id.as_deref())
    .bind(&body.platform)
    .bind(&body.client_kind)
    .bind(&body.app_version)
    .bind(device_name.as_deref())
    .bind(os_version.as_deref())
    .bind(preflight.network_ok)
    .bind(preflight.network_latency_ms)
    .bind(preflight.audio_ok)
    .bind(preflight.font_ok)
    .bind(preflight.display_ok)
    .bind(version_ok)
    .bind(minimum_version.as_deref())
    .bind(preflight_status)
    .bind(body.fullscreen_active.unwrap_or(false))
    .bind(body.kiosk_active.unwrap_or(false))
    .bind(SESSION_LIFETIME_HOURS)
    .fetch_one(&mut *tx)
    .await?;
    audit_session_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "exam_client.session_started",
        &session_id,
        serde_json::json!({
            "quizId": quiz_id,
            "attemptId": attempt_id,
            "platform": body.platform,
            "clientKind": body.client_kind,
            "appVersion": body.app_version,
            "preflightStatus": preflight_status,
            "versionOk": version_ok,
        }),
    )
    .await?;
    tx.commit().await?;
    let session = load_session(&state, &center_id, &session_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(session)))
}

/// Locks the caller's own session row inside a transaction
/// and checks it can still act: a finished session answers
/// `EXAM_CLIENT_SESSION_NOT_ACTIVE`, one past its lifetime
/// is materialized as expired (audit-logged) and answers
/// `EXAM_CLIENT_SESSION_EXPIRED`. Another student's session
/// answers the same not-found as a missing one.
async fn lock_own_active_session(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    caller_id: &str,
    session_id: &str,
) -> Result<sqlx::postgres::PgRow, ApiError> {
    if uuid::Uuid::parse_str(session_id).is_err() {
        return Err(session_not_found());
    }
    let row = sqlx::query(
        "SELECT student_id::text AS student_id, status, \
                quiz_id::text AS quiz_id, \
                attempt_id::text AS attempt_id, \
                (now() > expires_at) AS past_expiry \
         FROM exam_client_sessions \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(session_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Err(session_not_found());
    };
    if row.try_get::<String, _>("student_id")? != caller_id {
        return Err(session_not_found());
    }
    if row.try_get::<String, _>("status")? != "active" {
        return Err(session_not_active());
    }
    if row.try_get::<bool, _>("past_expiry")? {
        sqlx::query(
            "UPDATE exam_client_sessions \
             SET status = 'expired', end_reason = 'expired', \
                 ended_at = expires_at, updated_at = now(), \
                 updated_by = $2::uuid \
             WHERE id = $1::uuid",
        )
        .bind(session_id)
        .bind(caller_id)
        .execute(&mut **tx)
        .await?;
        audit_session_tx(
            tx,
            center_id,
            caller_id,
            "exam_client.session_ended",
            session_id,
            serde_json::json!({ "reason": "expired" }),
        )
        .await?;
        // The caller commits the transaction on this code so
        // the materialized expiry and its audit row persist.
        return Err(session_expired());
    }
    Ok(row)
}

#[utoipa::path(
    post,
    path = "/api/v1/exam-client/sessions/{id}/heartbeat",
    tag = "exams",
    description = "Heartbeat the caller's own active exam-client session (feature 92, roughly every 30 seconds): refreshes lastHeartbeatAt/heartbeatCount and the fullscreen/kiosk lock-down claims. An ended session answers 409 EXAM_CLIENT_SESSION_NOT_ACTIVE, one past its 12-hour lifetime is ended as expired and answers 409 EXAM_CLIENT_SESSION_EXPIRED, another student's session EXAM_CLIENT_SESSION_NOT_FOUND. Requires permission exam-client:use (STUDENT only).",
    params(("id" = String, Path, description = "Exam client session id")),
    request_body = ExamClientHeartbeatRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Session after the heartbeat", body = Envelope<ExamClientSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn heartbeat_exam_client_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ExamClientHeartbeatRequest>,
) -> Result<Json<Envelope<ExamClientSession>>, ApiError> {
    let (caller, center_id, _roles) =
        require_exams(&state, &headers, "exam-client:use", &STUDENT_ROLES).await?;
    let mut tx = state.pool.begin().await?;
    if let Err(error) = lock_own_active_session(&mut tx, &center_id, caller.user_id(), &id).await {
        if error.code == "EXAM_CLIENT_SESSION_EXPIRED" {
            tx.commit().await?;
        }
        return Err(error);
    }
    sqlx::query(
        "UPDATE exam_client_sessions \
         SET last_heartbeat_at = now(), \
             heartbeat_count = heartbeat_count + 1, \
             fullscreen_active = COALESCE($2, fullscreen_active), \
             kiosk_active = COALESCE($3, kiosk_active), \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid",
    )
    .bind(&id)
    .bind(body.fullscreen_active)
    .bind(body.kiosk_active)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(load_session(&state, &center_id, &id).await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/exam-client/sessions/{id}/events",
    tag = "exams",
    description = "Report one integrity event (app_switch, screenshot_attempt, clipboard_copy, clipboard_paste, shortcut_attempt, focus_loss, fullscreen_exit, tab_hidden, window_blur) on the caller's own active exam-client session (feature 92). The server stamps the receipt time, derives the severity (info/warning/critical) and mirrors the event into the bound attempt's integrity log while that attempt is in progress, so the feature-93 proctoring board alerts on it. Advisory only; it never changes a score. More than 500 events on one session answers 429 RATE_LIMIT_EXCEEDED, an ended session 409 EXAM_CLIENT_SESSION_NOT_ACTIVE, an expired one 409 EXAM_CLIENT_SESSION_EXPIRED, another student's session EXAM_CLIENT_SESSION_NOT_FOUND. Requires permission exam-client:use (STUDENT only).",
    params(("id" = String, Path, description = "Exam client session id")),
    request_body = ReportExamClientEventRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded integrity event", body = Envelope<ExamClientEvent>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn report_exam_client_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ReportExamClientEventRequest>,
) -> Result<(StatusCode, Json<Envelope<ExamClientEvent>>), ApiError> {
    let (caller, center_id, _roles) =
        require_exams(&state, &headers, "exam-client:use", &STUDENT_ROLES).await?;
    let Some(severity) = event_severity(&body.event_type) else {
        return Err(ApiError::validation(
            "eventType must be app_switch, screenshot_attempt, clipboard_copy, clipboard_paste, shortcut_attempt, focus_loss, fullscreen_exit, tab_hidden or window_blur.",
        ));
    };
    let detail = trimmed_optional(
        body.detail.as_deref(),
        MAX_DETAIL_CHARS,
        "detail must be at most 500 characters.",
    )?;
    let mut tx = state.pool.begin().await?;
    let session = match lock_own_active_session(&mut tx, &center_id, caller.user_id(), &id).await {
        Ok(session) => session,
        Err(error) => {
            if error.code == "EXAM_CLIENT_SESSION_EXPIRED" {
                tx.commit().await?;
            }
            return Err(error);
        }
    };
    let quiz_id: String = session.try_get("quiz_id")?;
    let attempt_id: Option<String> = session.try_get("attempt_id")?;
    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM exam_client_events \
         WHERE session_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&id)
    .fetch_one(&mut *tx)
    .await?;
    if event_count >= MAX_EVENTS_PER_SESSION {
        return Err(ApiError::too_many_requests(
            "RATE_LIMIT_EXCEEDED",
            "Too many integrity events reported for this session.",
            60,
        ));
    }
    let event_id: String = sqlx::query_scalar(
        "INSERT INTO exam_client_events \
             (center_id, session_id, student_id, attempt_id, \
              event_type, severity, detail, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, $7, \
                 $3::uuid, $3::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&id)
    .bind(caller.user_id())
    .bind(attempt_id.as_deref())
    .bind(&body.event_type)
    .bind(severity)
    .bind(detail.as_deref())
    .fetch_one(&mut *tx)
    .await?;
    // Mirror into the attempt integrity log while the
    // attempt is live, respecting its own client-event cap,
    // so the proctoring board sees secure-client signals.
    if let (Some(attempt_id), Some(mirror)) = (
        attempt_id.as_deref(),
        attempt_event_mirror(&body.event_type),
    ) {
        sqlx::query(
            "INSERT INTO quiz_attempt_events \
                 (center_id, attempt_id, quiz_id, student_id, \
                  event_type, source, detail, created_by, updated_by) \
             SELECT $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, \
                    'client', $6, $4::uuid, $4::uuid \
             WHERE EXISTS (SELECT 1 FROM quiz_attempts a \
                    WHERE a.id = $2::uuid AND a.status = 'in_progress' \
                      AND a.deleted_at IS NULL) \
               AND (SELECT count(*) FROM quiz_attempt_events ev \
                     WHERE ev.attempt_id = $2::uuid \
                       AND ev.source = 'client' \
                       AND ev.deleted_at IS NULL) < $7",
        )
        .bind(&center_id)
        .bind(attempt_id)
        .bind(&quiz_id)
        .bind(caller.user_id())
        .bind(mirror)
        .bind(detail.as_deref())
        .bind(MAX_EVENTS_PER_SESSION)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    let row = sqlx::query(
        "SELECT id::text AS id, session_id::text AS session_id, \
                attempt_id::text AS attempt_id, event_type, severity, \
                detail, occurred_at::text AS occurred_at \
         FROM exam_client_events WHERE id = $1::uuid",
    )
    .bind(&event_id)
    .fetch_one(&state.pool)
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(ExamClientEvent {
            id: row.try_get("id")?,
            session_id: row.try_get("session_id")?,
            attempt_id: row.try_get("attempt_id")?,
            event_type: row.try_get("event_type")?,
            severity: row.try_get("severity")?,
            detail: row.try_get("detail")?,
            occurred_at: row.try_get("occurred_at")?,
        }),
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/exam-client/sessions/{id}/end",
    tag = "exams",
    description = "End the caller's own exam-client session (feature 92) with reason submitted or abandoned; expired is recorded by the server only. Ending an already finished session returns it unchanged, so client retries are safe; a session past its lifetime ends as expired whatever reason was sent. Audit-logged on the transition. Another student's session answers EXAM_CLIENT_SESSION_NOT_FOUND. Requires permission exam-client:use (STUDENT only).",
    params(("id" = String, Path, description = "Exam client session id")),
    request_body = EndExamClientSessionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Ended session", body = Envelope<ExamClientSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn end_exam_client_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<EndExamClientSessionRequest>,
) -> Result<Json<Envelope<ExamClientSession>>, ApiError> {
    let (caller, center_id, _roles) =
        require_exams(&state, &headers, "exam-client:use", &STUDENT_ROLES).await?;
    let reason = validate_end_reason(&body.reason)?;
    if uuid::Uuid::parse_str(&id).is_err() {
        return Err(session_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let row = sqlx::query(
        "SELECT student_id::text AS student_id, status, \
                (now() > expires_at) AS past_expiry \
         FROM exam_client_sessions \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(&id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(session_not_found());
    };
    if row.try_get::<String, _>("student_id")? != caller.user_id() {
        return Err(session_not_found());
    }
    if row.try_get::<String, _>("status")? == "active" {
        let past_expiry: bool = row.try_get("past_expiry")?;
        let (status, end_reason) = if past_expiry {
            ("expired", "expired")
        } else {
            ("ended", reason)
        };
        sqlx::query(
            "UPDATE exam_client_sessions \
             SET status = $2, end_reason = $3, \
                 ended_at = CASE WHEN $2 = 'expired' \
                                 THEN expires_at ELSE now() END, \
                 updated_at = now(), updated_by = $4::uuid \
             WHERE id = $1::uuid",
        )
        .bind(&id)
        .bind(status)
        .bind(end_reason)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
        audit_session_tx(
            &mut tx,
            &center_id,
            caller.user_id(),
            "exam_client.session_ended",
            &id,
            serde_json::json!({ "reason": end_reason }),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Envelope::ok(load_session(&state, &center_id, &id).await?))
}

#[utoipa::path(
    get,
    path = "/api/v1/exam-client/sessions",
    tag = "exams",
    description = "The caller's own exam-client sessions (feature 92), newest first, paginated page/perPage (default 20, max 100), optionally filtered by status active/ended/expired/all. Requires permission exam-client:use (STUDENT only).",
    params(OwnExamClientSessionsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of own exam-client sessions", body = Envelope<Vec<ExamClientSession>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_own_exam_client_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<OwnExamClientSessionsQuery>,
) -> Result<Json<Envelope<Vec<ExamClientSession>>>, ApiError> {
    let (caller, center_id, _roles) =
        require_exams(&state, &headers, "exam-client:use", &STUDENT_ROLES).await?;
    let status = status_filter(query.status.as_deref(), StatusDefault::All)?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM exam_client_sessions s \
         WHERE s.center_id = $1::uuid AND s.student_id = $2::uuid \
           AND s.deleted_at IS NULL \
           AND ($3::text IS NULL OR s.status = $3)",
    )
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(status)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM exam_client_sessions s \
         JOIN quizzes z ON z.id = s.quiz_id \
         JOIN classes c ON c.id = s.class_id \
         JOIN users u ON u.id = s.student_id \
         WHERE s.center_id = $1::uuid AND s.student_id = $2::uuid \
           AND s.deleted_at IS NULL \
           AND ($3::text IS NULL OR s.status = $3) \
         ORDER BY s.started_at DESC, s.id DESC \
         LIMIT $4 OFFSET $5",
        session_columns()
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(status)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut sessions = Vec::with_capacity(rows.len());
    for row in &rows {
        sessions.push(session_from_row(row)?);
    }
    Ok(Envelope::paged(sessions, page_meta(page, per_page, total)))
}

// ---------------------------------------------------------------------
// Supervision and shared read handlers
// ---------------------------------------------------------------------

/// Validates the optional quiz/class supervision filters
/// against the caller's scope, like the proctoring board.
async fn validate_filter_scope(
    state: &AppState,
    center_id: &str,
    caller_id: &str,
    roles: &[String],
    quiz_id: Option<&str>,
    class_id: Option<&str>,
) -> Result<(), ApiError> {
    if let Some(quiz_id) = quiz_id {
        if uuid::Uuid::parse_str(quiz_id).is_err() {
            return Err(quiz_not_found());
        }
        let teacher_id: Option<Option<String>> = sqlx::query_scalar(
            "SELECT c.teacher_id::text FROM quizzes z \
             JOIN classes c ON c.id = z.class_id \
             WHERE z.id = $1::uuid AND z.center_id = $2::uuid \
               AND z.deleted_at IS NULL AND c.deleted_at IS NULL",
        )
        .bind(quiz_id)
        .bind(center_id)
        .fetch_optional(&state.pool)
        .await?;
        match teacher_id {
            Some(teacher_id) if staff_scope_allows(roles, caller_id, teacher_id.as_deref()) => {}
            _ => return Err(quiz_not_found()),
        }
    }
    if let Some(class_id) = class_id {
        if uuid::Uuid::parse_str(class_id).is_err() {
            return Err(class_not_found());
        }
        let teacher_id: Option<Option<String>> = sqlx::query_scalar(
            "SELECT teacher_id::text FROM classes \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL",
        )
        .bind(class_id)
        .bind(center_id)
        .fetch_optional(&state.pool)
        .await?;
        match teacher_id {
            Some(teacher_id) if staff_scope_allows(roles, caller_id, teacher_id.as_deref()) => {}
            _ => return Err(class_not_found()),
        }
    }
    Ok(())
}

#[utoipa::path(
    get,
    path = "/api/v1/exam-client/supervision",
    tag = "exams",
    description = "Staff supervision of exam-client sessions (feature 92): sessions of the caller's scope, active first then most recent heartbeat, paginated page/perPage (default 20, max 100). Default state=active; state also accepts ended, expired and all. Filters quizId, classId, q (student name) and alertOnly (at least one integrity event). Each row carries the preflight result, lock-down claims, heartbeat staleness and event counts. A quiz/class outside scope answers QUIZ_NOT_FOUND/CLASS_NOT_FOUND. Requires permission exam-client:read (ACADEMIC_MANAGER/EXAMINER whole center, TEACHER own classes).",
    params(ExamClientSupervisionQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of supervised exam-client sessions", body = Envelope<Vec<ExamClientSession>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_exam_client_supervision(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ExamClientSupervisionQuery>,
) -> Result<Json<Envelope<Vec<ExamClientSession>>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "exam-client:read", &STAFF_ROLES).await?;
    let status = status_filter(query.state.as_deref(), StatusDefault::Active)?;
    validate_filter_scope(
        &state,
        &center_id,
        caller.user_id(),
        &roles,
        query.quiz_id.as_deref(),
        query.class_id.as_deref(),
    )
    .await?;
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_lowercase);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    // $1 center, $2 whole-center, $3 caller, $4 quiz, $5
    // class, $6 status, $7 search, $8 alertOnly.
    let scope_where = "s.center_id = $1::uuid AND s.deleted_at IS NULL \
         AND ($2 OR c.teacher_id = $3::uuid) \
         AND ($4::uuid IS NULL OR s.quiz_id = $4::uuid) \
         AND ($5::uuid IS NULL OR s.class_id = $5::uuid) \
         AND ($6::text IS NULL OR s.status = $6) \
         AND ($7::text IS NULL OR strpos(lower(u.full_name), $7) > 0) \
         AND (NOT $8 OR EXISTS (SELECT 1 FROM exam_client_events ev \
               WHERE ev.session_id = s.id AND ev.deleted_at IS NULL))";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM exam_client_sessions s \
         JOIN classes c ON c.id = s.class_id \
         JOIN users u ON u.id = s.student_id \
         WHERE {scope_where}"
    )))
    .bind(&center_id)
    .bind(whole_center(&roles))
    .bind(caller.user_id())
    .bind(query.quiz_id.as_deref())
    .bind(query.class_id.as_deref())
    .bind(status)
    .bind(search.as_deref())
    .bind(query.alert_only.unwrap_or(false))
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM exam_client_sessions s \
         JOIN quizzes z ON z.id = s.quiz_id \
         JOIN classes c ON c.id = s.class_id \
         JOIN users u ON u.id = s.student_id \
         WHERE {scope_where} \
         ORDER BY (s.status = 'active') DESC, \
                  s.last_heartbeat_at DESC, s.id DESC \
         LIMIT $9 OFFSET $10",
        session_columns()
    )))
    .bind(&center_id)
    .bind(whole_center(&roles))
    .bind(caller.user_id())
    .bind(query.quiz_id.as_deref())
    .bind(query.class_id.as_deref())
    .bind(status)
    .bind(search.as_deref())
    .bind(query.alert_only.unwrap_or(false))
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut sessions = Vec::with_capacity(rows.len());
    for row in &rows {
        sessions.push(session_from_row(row)?);
    }
    Ok(Envelope::paged(sessions, page_meta(page, per_page, total)))
}

#[utoipa::path(
    get,
    path = "/api/v1/exam-client/sessions/{id}",
    tag = "exams",
    description = "One exam-client session (feature 92) with its preflight result, lock-down claims, heartbeat state and event counts. The owning student (exam-client:use) and staff inside their supervision scope (exam-client:read) may read it; a staff view is audit-logged. Outside scope answers EXAM_CLIENT_SESSION_NOT_FOUND.",
    params(("id" = String, Path, description = "Exam client session id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Exam client session", body = Envelope<ExamClientSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_exam_client_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<ExamClientSession>>, ApiError> {
    let (caller, center_id, roles) = require_reader(&state, &headers).await?;
    let (student_id, class_teacher_id) = load_session_scope(&state, &center_id, &id).await?;
    let staff_view = reader_access(
        &roles,
        caller.user_id(),
        &student_id,
        class_teacher_id.as_deref(),
    )?;
    let session = load_session(&state, &center_id, &id).await?;
    if staff_view {
        audit_staff_view(&state, &center_id, caller.user_id(), &id, "session").await?;
    }
    Ok(Envelope::ok(session))
}

#[utoipa::path(
    get,
    path = "/api/v1/exam-client/sessions/{id}/events",
    tag = "exams",
    description = "Integrity events of one exam-client session (feature 92) in chronological order, paginated page/perPage (default 20, max 100), each with its server-derived severity. The owning student (exam-client:use) and staff inside their supervision scope (exam-client:read) may read the log; a staff view is audit-logged. Outside scope answers EXAM_CLIENT_SESSION_NOT_FOUND.",
    params(("id" = String, Path, description = "Exam client session id"), ExamClientEventsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of exam-client integrity events", body = Envelope<Vec<ExamClientEvent>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_exam_client_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<ExamClientEventsQuery>,
) -> Result<Json<Envelope<Vec<ExamClientEvent>>>, ApiError> {
    let (caller, center_id, roles) = require_reader(&state, &headers).await?;
    let (student_id, class_teacher_id) = load_session_scope(&state, &center_id, &id).await?;
    let staff_view = reader_access(
        &roles,
        caller.user_id(),
        &student_id,
        class_teacher_id.as_deref(),
    )?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM exam_client_events \
         WHERE session_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&id)
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(
        "SELECT id::text AS id, session_id::text AS session_id, \
                attempt_id::text AS attempt_id, event_type, severity, \
                detail, occurred_at::text AS occurred_at \
         FROM exam_client_events \
         WHERE session_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         ORDER BY occurred_at ASC, id ASC \
         LIMIT $3 OFFSET $4",
    )
    .bind(&id)
    .bind(&center_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut events = Vec::with_capacity(rows.len());
    for row in &rows {
        events.push(ExamClientEvent {
            id: row.try_get("id")?,
            session_id: row.try_get("session_id")?,
            attempt_id: row.try_get("attempt_id")?,
            event_type: row.try_get("event_type")?,
            severity: row.try_get("severity")?,
            detail: row.try_get("detail")?,
            occurred_at: row.try_get("occurred_at")?,
        });
    }
    if staff_view {
        audit_staff_view(&state, &center_id, caller.user_id(), &id, "events").await?;
    }
    Ok(Envelope::paged(events, page_meta(page, per_page, total)))
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn report(
        network: Option<bool>,
        audio: Option<bool>,
        font: Option<bool>,
        display: Option<bool>,
    ) -> PreflightReport {
        PreflightReport {
            network_ok: network,
            network_latency_ms: None,
            audio_ok: audio,
            font_ok: font,
            display_ok: display,
        }
    }

    #[test]
    fn preflight_passes_only_when_every_check_is_green() {
        let green = report(Some(true), Some(true), Some(true), Some(true));
        assert_eq!(evaluate_preflight(&green, VersionGate::Ok), "passed");
        // A version below a non-forced minimum only warns.
        assert_eq!(
            evaluate_preflight(&green, VersionGate::BelowMinimum),
            "warning"
        );
    }

    #[test]
    fn preflight_network_failure_fails_and_gaps_warn() {
        let offline = report(Some(false), Some(true), Some(true), Some(true));
        assert_eq!(evaluate_preflight(&offline, VersionGate::Ok), "failed");
        // Skipped checks never pass silently.
        let skipped = report(None, None, None, None);
        assert_eq!(evaluate_preflight(&skipped, VersionGate::Ok), "warning");
        let no_audio = report(Some(true), Some(false), Some(true), Some(true));
        assert_eq!(evaluate_preflight(&no_audio, VersionGate::Ok), "warning");
        let no_network_check = report(None, Some(true), Some(true), Some(true));
        assert_eq!(
            evaluate_preflight(&no_network_check, VersionGate::Ok),
            "warning"
        );
    }

    #[test]
    fn version_policy_comparison_matches_feature_101() {
        assert!(!version_below_minimum("1.2.0", None));
        assert!(!version_below_minimum("1.2", Some("1.2.0")));
        assert!(version_below_minimum("1.2", Some("1.10")));
        assert!(!version_below_minimum("2.0", Some("1.9.9")));
        assert!(parse_version("1.2-beta").is_none());
        assert!(parse_version("").is_none());
        assert!(parse_version("1.2.3.4.5").is_none());
    }

    #[test]
    fn event_severity_is_server_derived() {
        assert_eq!(event_severity("screenshot_attempt"), Some("critical"));
        assert_eq!(event_severity("app_switch"), Some("critical"));
        assert_eq!(event_severity("clipboard_copy"), Some("warning"));
        assert_eq!(event_severity("clipboard_paste"), Some("warning"));
        assert_eq!(event_severity("shortcut_attempt"), Some("warning"));
        assert_eq!(event_severity("fullscreen_exit"), Some("warning"));
        assert_eq!(event_severity("tab_hidden"), Some("warning"));
        assert_eq!(event_severity("focus_loss"), Some("info"));
        assert_eq!(event_severity("window_blur"), Some("info"));
        // Server-only and unknown types are refused.
        assert_eq!(event_severity("late_submission"), None);
        assert_eq!(event_severity("camera_off"), None);
    }

    #[test]
    fn every_client_event_mirrors_into_the_attempt_log() {
        for event_type in [
            "app_switch",
            "screenshot_attempt",
            "clipboard_copy",
            "clipboard_paste",
            "shortcut_attempt",
            "focus_loss",
            "fullscreen_exit",
            "tab_hidden",
            "window_blur",
        ] {
            assert!(event_severity(event_type).is_some(), "{event_type}");
            assert!(attempt_event_mirror(event_type).is_some(), "{event_type}");
        }
        assert_eq!(attempt_event_mirror("clipboard_copy"), Some("copy_attempt"));
        assert_eq!(attempt_event_mirror("focus_loss"), Some("window_blur"));
        assert_eq!(attempt_event_mirror("app_switch"), Some("app_switch"));
    }

    #[test]
    fn end_reason_is_submitted_or_abandoned_only() {
        assert_eq!(validate_end_reason("submitted").unwrap(), "submitted");
        assert_eq!(validate_end_reason("abandoned").unwrap(), "abandoned");
        // Expiry is recorded by the server, never claimed.
        assert!(validate_end_reason("expired").is_err());
        assert!(validate_end_reason("").is_err());
    }

    #[test]
    fn effective_state_expires_and_flags_stale_sessions() {
        // Fresh active session.
        assert_eq!(
            effective_state("active", 1_000, 2_000, 990),
            ("active", false)
        );
        // Silent past the stale window but inside lifetime.
        assert_eq!(
            effective_state("active", 1_000, 2_000, 800),
            ("active", true)
        );
        // Past the lifetime cap reads as expired.
        assert_eq!(
            effective_state("active", 2_001, 2_000, 1_990),
            ("expired", false)
        );
        // Finished sessions keep their state, never stale.
        assert_eq!(effective_state("ended", 9_999, 2_000, 0), ("ended", false));
        assert_eq!(
            effective_state("expired", 9_999, 2_000, 0),
            ("expired", false)
        );
    }

    #[test]
    fn status_filter_defaults_differ_for_own_and_supervision() {
        assert_eq!(status_filter(None, StatusDefault::All).unwrap(), None);
        assert_eq!(
            status_filter(None, StatusDefault::Active).unwrap(),
            Some("active")
        );
        assert_eq!(
            status_filter(Some("all"), StatusDefault::Active).unwrap(),
            None
        );
        assert_eq!(
            status_filter(Some("ended"), StatusDefault::All).unwrap(),
            Some("ended")
        );
        assert!(status_filter(Some("live"), StatusDefault::Active).is_err());
    }

    #[test]
    fn staff_scope_narrows_teachers_to_their_classes() {
        let teacher = vec!["TEACHER".to_string()];
        assert!(staff_scope_allows(&teacher, "t1", Some("t1")));
        assert!(!staff_scope_allows(&teacher, "t1", Some("t2")));
        assert!(!staff_scope_allows(&teacher, "t1", None));
        let examiner = vec!["EXAMINER".to_string()];
        assert!(staff_scope_allows(&examiner, "e1", Some("t2")));
        let student = vec!["STUDENT".to_string()];
        assert!(!staff_scope_allows(&student, "s1", Some("s1")));
    }

    #[test]
    fn reader_access_separates_own_and_staff_views() {
        let student = vec!["STUDENT".to_string()];
        assert!(!reader_access(&student, "s1", "s1", Some("t1")).unwrap());
        assert!(reader_access(&student, "s1", "s2", Some("t1")).is_err());
        let teacher = vec!["TEACHER".to_string()];
        assert!(reader_access(&teacher, "t1", "s1", Some("t1")).unwrap());
        assert!(reader_access(&teacher, "t1", "s1", Some("t2")).is_err());
    }
}
