//! HTTP handlers for student attendance and session feedback
//! (phase 3, issue #7, student side).
//!
//! Tenant isolation mirrors scheduling: the caller's `center_id`
//! scopes every read and write, another center's session (or a
//! soft-deleted one, or one outside the caller's assignment /
//! enrollment scope) answers the same `SESSION_NOT_FOUND` as a
//! missing record, and platform-level accounts are refused. RBAC
//! matrix section 3.5: `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR` read and mark the whole center,
//! `TEACHER`/`TA` only sessions of classes they teach or assist
//! (TA marking for the assigned class is settled in ADR-0011);
//! `STUDENT` QR self check-in and `PARENT` child read wait for
//! their own slices and are not granted yet.
//!
//! Marking is one bulk upsert for the whole sheet: every entry must
//! name a student actively enrolled in the session's class (or one
//! who already has an attendance row for the session, so history of
//! a since-withdrawn student stays correctable), a cancelled
//! session refuses marking, and the batch is all-or-nothing inside
//! one transaction serialized per session. Feedback is one rating
//! (1-5) plus an optional comment per student per session they
//! attended; staff reads are anonymized (aggregate + comments
//! without student identity), a student only ever sees their own.

use std::collections::HashSet;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::Row;
use utoipa::ToSchema;

use crate::app::AppState;
use crate::http::{ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

const ATTENDANCE_STATUSES: [&str; 4] = ["present", "absent", "excused", "late"];
/// Roles that read/mark attendance for the whole center. TEACHER
/// and TA are narrowed to assigned sessions by the scope check.
const ATTENDANCE_MANAGER_ROLES: [&str; 3] =
    ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
const ATTENDANCE_STAFF_ROLES: [&str; 2] = ["TEACHER", "TA"];
/// One bulk marking covers a full class sheet (capacity cap is 500).
const MAX_ATTENDANCE_ENTRIES: usize = 500;
const MAX_NOTE_CHARS: usize = 500;
const MAX_COMMENT_CHARS: usize = 1000;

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

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One student row of a session attendance sheet. `status` is null
/// until the student is marked; a withdrawn student who already has
/// a row stays listed so the record remains correctable.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AttendanceEntry {
    pub student_user_id: String,
    pub student_name: String,
    pub student_email: String,
    /// `active`, `completed` or `withdrawn` enrollment state.
    pub enrollment_status: String,
    /// `present`, `absent`, `excused` or `late`; null when unmarked.
    pub status: Option<String>,
    pub teacher_note: Option<String>,
    pub coordinator_note: Option<String>,
    pub marked_by_name: Option<String>,
    pub marked_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Serialize, ToSchema, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct AttendanceSummary {
    pub total_students: i64,
    pub present: i64,
    pub absent: i64,
    pub excused: i64,
    pub late: i64,
    pub unmarked: i64,
}

/// The full attendance sheet of one session: every actively
/// enrolled student (plus withdrawn students who already have a
/// row), unpaginated because the sheet is the marking unit and a
/// class holds at most 500 seats.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionAttendance {
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub starts_at: String,
    pub ends_at: String,
    /// `scheduled`, `completed` or `cancelled`.
    pub session_status: String,
    pub topic: Option<String>,
    pub summary: AttendanceSummary,
    pub entries: Vec<AttendanceEntry>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarkAttendanceEntry {
    pub student_user_id: String,
    /// `present`, `absent`, `excused` or `late`.
    pub status: String,
    /// Omit to keep the stored note; explicit `null` or empty clears it.
    #[serde(default, deserialize_with = "double_option")]
    pub teacher_note: Option<Option<String>>,
    /// Omit to keep the stored note; explicit `null` or empty clears it.
    #[serde(default, deserialize_with = "double_option")]
    pub coordinator_note: Option<Option<String>>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarkAttendanceRequest {
    /// 1-500 entries, one per student, applied all-or-nothing.
    pub entries: Vec<MarkAttendanceEntry>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionFeedbackRequest {
    /// Star rating, 1-5.
    pub rating: i32,
    /// Optional comment, at most 1000 characters.
    pub comment: Option<String>,
}

/// The caller's own feedback for a session.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionFeedback {
    pub id: String,
    pub rating: i32,
    pub comment: Option<String>,
    pub created_at: String,
}

/// One anonymized feedback comment for staff reads: rating and text
/// only, never the student identity (RBAC matrix 3.5).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackComment {
    pub rating: i32,
    pub comment: Option<String>,
    pub created_at: String,
}

/// Feedback view of one session. Staff receive the aggregate and
/// anonymized comments (`myFeedback` null); a student receives only
/// their own feedback and attendance status (aggregate null,
/// comments empty).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionFeedbackSummary {
    pub session_id: String,
    pub feedback_count: Option<i64>,
    pub average_rating: Option<f64>,
    pub my_feedback: Option<SessionFeedback>,
    pub my_attendance_status: Option<String>,
    pub comments: Vec<FeedbackComment>,
}

// ---------------------------------------------------------------------
// Pure validation and scope decisions
// ---------------------------------------------------------------------

/// How far a staff caller reaches: the whole center, or only
/// sessions of classes they teach or assist.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StaffScope {
    Center,
    Assigned,
}

fn staff_scope(roles: &[String]) -> Option<StaffScope> {
    if roles
        .iter()
        .any(|role| ATTENDANCE_MANAGER_ROLES.contains(&role.as_str()))
    {
        Some(StaffScope::Center)
    } else if roles
        .iter()
        .any(|role| ATTENDANCE_STAFF_ROLES.contains(&role.as_str()))
    {
        Some(StaffScope::Assigned)
    } else {
        None
    }
}

/// Whether the session has started yet, as a two-variant enum
/// instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SessionTiming {
    NotStarted,
    Started,
}

/// One validated bulk-marking entry, notes already normalized.
#[expect(
    clippy::option_option,
    reason = "tri-state note field: keep vs clear vs set"
)]
struct ValidatedEntry {
    student_id: String,
    status: String,
    /// Outer None keeps the stored note; Some(None) clears it.
    teacher_note: Option<Option<String>>,
    coordinator_note: Option<Option<String>>,
}

#[expect(
    clippy::option_option,
    reason = "tri-state note field: keep vs clear vs set"
)]
fn validate_note(
    raw: Option<Option<String>>,
    field: &'static str,
) -> Result<Option<Option<String>>, ApiError> {
    match raw {
        None => Ok(None),
        Some(None) => Ok(Some(None)),
        Some(Some(value)) => {
            let value = value.trim();
            if value.is_empty() {
                return Ok(Some(None));
            }
            if value.chars().count() > MAX_NOTE_CHARS || value.chars().any(char::is_control) {
                return Err(ApiError::validation(field));
            }
            Ok(Some(Some(value.to_string())))
        }
    }
}

/// Validates a bulk marking batch before any database work: batch
/// size, student id shape, status allowlist, note limits and no
/// student twice in one batch.
fn validate_mark_entries(
    entries: Vec<MarkAttendanceEntry>,
) -> Result<Vec<ValidatedEntry>, ApiError> {
    if entries.is_empty() || entries.len() > MAX_ATTENDANCE_ENTRIES {
        return Err(ApiError::validation(
            "entries must contain between 1 and 500 students.",
        ));
    }
    let mut seen = HashSet::with_capacity(entries.len());
    let mut validated = Vec::with_capacity(entries.len());
    for entry in entries {
        let student_id = entry.student_user_id.trim().to_string();
        if uuid::Uuid::parse_str(&student_id).is_err() {
            return Err(ApiError::validation(
                "studentUserId must be a student account id.",
            ));
        }
        if !seen.insert(student_id.clone()) {
            return Err(ApiError::validation("entries must not repeat a student."));
        }
        let status = entry.status.trim().to_lowercase();
        if !ATTENDANCE_STATUSES.contains(&status.as_str()) {
            return Err(ApiError::validation(
                "status must be present, absent, excused or late.",
            ));
        }
        validated.push(ValidatedEntry {
            student_id,
            status,
            teacher_note: validate_note(
                entry.teacher_note,
                "teacherNote must be at most 500 characters.",
            )?,
            coordinator_note: validate_note(
                entry.coordinator_note,
                "coordinatorNote must be at most 500 characters.",
            )?,
        });
    }
    Ok(validated)
}

fn validate_feedback(
    rating: i32,
    comment: Option<String>,
) -> Result<(i32, Option<String>), ApiError> {
    if !(1..=5).contains(&rating) {
        return Err(ApiError::validation("rating must be between 1 and 5."));
    }
    let comment = match comment {
        None => None,
        Some(value) => {
            let value = value.trim();
            if value.is_empty() {
                None
            } else if value.chars().count() > MAX_COMMENT_CHARS
                || value.chars().any(char::is_control)
            {
                return Err(ApiError::validation(
                    "comment must be at most 1000 characters.",
                ));
            } else {
                Some(value.to_string())
            }
        }
    };
    Ok((rating, comment))
}

/// Pure feedback gate: a cancelled session takes no feedback, a
/// session that has not started cannot be rated yet, and a student
/// marked absent/excused did not attend. An unmarked student may
/// still rate (the teacher may not have marked the sheet yet).
fn feedback_gate(
    session_status: &str,
    timing: SessionTiming,
    attendance_status: Option<&str>,
) -> Result<(), ApiError> {
    if session_status == "cancelled" {
        return Err(session_cancelled());
    }
    if timing == SessionTiming::NotStarted {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "SESSION_NOT_STARTED",
            "Session has not started yet.",
        ));
    }
    if matches!(attendance_status, Some("absent" | "excused")) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "FEEDBACK_NOT_ATTENDED",
            "Only students who attended the session can rate it.",
        ));
    }
    Ok(())
}

fn summarize(entries: &[AttendanceEntry]) -> AttendanceSummary {
    let mut summary = AttendanceSummary {
        total_students: i64::try_from(entries.len()).unwrap_or(i64::MAX),
        ..AttendanceSummary::default()
    };
    for entry in entries {
        match entry.status.as_deref() {
            Some("present") => summary.present += 1,
            Some("absent") => summary.absent += 1,
            Some("excused") => summary.excused += 1,
            Some("late") => summary.late += 1,
            _ => summary.unmarked += 1,
        }
    }
    summary
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn require_center(caller: &Authorized) -> Result<String, ApiError> {
    caller.center_id().map(str::to_string).ok_or_else(|| {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "PERMISSION_DENIED",
            "You do not have permission to perform this action.",
        )
    })
}

fn session_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SESSION_NOT_FOUND",
        "Class session was not found.",
    )
}

fn session_cancelled() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "SESSION_CANCELLED",
        "Class session was cancelled.",
    )
}

async fn caller_roles(state: &AppState, caller: &Authorized) -> Result<Vec<String>, ApiError> {
    let roles = sqlx::query_scalar::<_, String>(
        "SELECT r.code FROM user_roles ur \
         JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1::uuid",
    )
    .bind(caller.user_id())
    .fetch_all(&state.pool)
    .await?;
    Ok(roles)
}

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

/// One live session of the center plus the caller's relation to it
/// (assigned staff, actively enrolled student, already started).
struct SessionScope {
    session_id: String,
    class_id: String,
    class_code: String,
    class_name: String,
    starts_at: String,
    ends_at: String,
    status: String,
    topic: Option<String>,
    timing: SessionTiming,
    caller_assigned: bool,
    caller_enrolled: bool,
}

async fn load_session_scope(
    pool: &sqlx::PgPool,
    center_id: &str,
    session_id: &str,
    caller_user_id: &str,
) -> Result<SessionScope, ApiError> {
    if uuid::Uuid::parse_str(session_id).is_err() {
        return Err(session_not_found());
    }
    let row = sqlx::query(
        "SELECT s.id::text AS session_id, s.class_id::text AS class_id, \
             c.code AS class_code, c.name AS class_name, \
             s.starts_at::text AS starts_at, s.ends_at::text AS ends_at, \
             s.status, s.topic, (s.starts_at <= now()) AS started, \
             COALESCE(s.teacher_id = $3::uuid \
                 OR s.assistant_id = $3::uuid \
                 OR c.teacher_id = $3::uuid \
                 OR c.assistant_id = $3::uuid, false) AS caller_assigned, \
             EXISTS( \
                 SELECT 1 FROM enrollments e \
                 WHERE e.class_id = s.class_id \
                   AND e.student_id = $3::uuid \
                   AND e.status = 'active' AND e.deleted_at IS NULL) \
                 AS caller_enrolled \
         FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL AND c.deleted_at IS NULL",
    )
    .bind(session_id)
    .bind(center_id)
    .bind(caller_user_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(session_not_found());
    };
    Ok(SessionScope {
        session_id: row.try_get("session_id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        starts_at: row.try_get("starts_at")?,
        ends_at: row.try_get("ends_at")?,
        status: row.try_get("status")?,
        topic: row.try_get("topic")?,
        timing: if row.try_get::<bool, _>("started")? {
            SessionTiming::Started
        } else {
            SessionTiming::NotStarted
        },
        caller_assigned: row.try_get("caller_assigned")?,
        caller_enrolled: row.try_get("caller_enrolled")?,
    })
}

/// Staff gate shared by attendance read/mark and feedback read: a
/// center manager reaches every session, TEACHER/TA only assigned
/// ones; anything else answers `SESSION_NOT_FOUND` so probing ids
/// reveals nothing.
fn require_staff_scope(scope: Option<StaffScope>, session: &SessionScope) -> Result<(), ApiError> {
    match scope {
        Some(StaffScope::Center) => Ok(()),
        Some(StaffScope::Assigned) if session.caller_assigned => Ok(()),
        _ => Err(session_not_found()),
    }
}

async fn load_attendance_sheet(
    pool: &sqlx::PgPool,
    center_id: &str,
    session: &SessionScope,
) -> Result<SessionAttendance, ApiError> {
    let rows = sqlx::query(
        "SELECT u.id::text AS student_user_id, u.full_name AS student_name, \
             u.email AS student_email, \
             COALESCE(e.status, 'withdrawn') AS enrollment_status, \
             a.status AS attendance_status, a.teacher_note, \
             a.coordinator_note, m.full_name AS marked_by_name, \
             a.marked_at::text AS marked_at, \
             a.updated_at::text AS updated_at \
         FROM users u \
         LEFT JOIN LATERAL ( \
             SELECT status FROM enrollments \
             WHERE class_id = $1::uuid AND student_id = u.id \
               AND deleted_at IS NULL \
             ORDER BY (status = 'active') DESC, enrolled_at DESC \
             LIMIT 1) e ON true \
         LEFT JOIN student_attendance a \
             ON a.session_id = $2::uuid AND a.student_id = u.id \
            AND a.deleted_at IS NULL \
         LEFT JOIN users m ON m.id = a.marked_by \
         WHERE u.center_id = $3::uuid \
           AND (e.status = 'active' OR a.id IS NOT NULL) \
         ORDER BY u.full_name, u.email",
    )
    .bind(&session.class_id)
    .bind(&session.session_id)
    .bind(center_id)
    .fetch_all(pool)
    .await?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in &rows {
        entries.push(AttendanceEntry {
            student_user_id: row.try_get("student_user_id")?,
            student_name: row.try_get("student_name")?,
            student_email: row.try_get("student_email")?,
            enrollment_status: row.try_get("enrollment_status")?,
            status: row.try_get("attendance_status")?,
            teacher_note: row.try_get("teacher_note")?,
            coordinator_note: row.try_get("coordinator_note")?,
            marked_by_name: row.try_get("marked_by_name")?,
            marked_at: row.try_get("marked_at")?,
            updated_at: row.try_get("updated_at")?,
        });
    }
    Ok(SessionAttendance {
        session_id: session.session_id.clone(),
        class_id: session.class_id.clone(),
        class_code: session.class_code.clone(),
        class_name: session.class_name.clone(),
        starts_at: session.starts_at.clone(),
        ends_at: session.ends_at.clone(),
        session_status: session.status.clone(),
        topic: session.topic.clone(),
        summary: summarize(&entries),
        entries,
    })
}

// ---------------------------------------------------------------------
// Attendance endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/sessions/{id}/attendance` — the attendance sheet of
/// one session; TEACHER/TA only for assigned sessions.
#[utoipa::path(
    get,
    path = "/api/v1/sessions/{id}/attendance",
    tag = "attendance",
    description = "Attendance sheet of one class session: actively enrolled students with their marked status (null when unmarked) and present/absent/excused/late/unmarked summary; TEACHER/TA only see assigned sessions. Requires permission attendance:read.",
    params(("id" = String, Path, description = "Session id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Session attendance sheet", body = Envelope<SessionAttendance>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_session_attendance(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Json<Envelope<SessionAttendance>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "attendance:read").await?;
    let center_id = require_center(&caller)?;
    let session =
        load_session_scope(&state.pool, &center_id, &session_id, caller.user_id()).await?;
    require_staff_scope(staff_scope(&caller_roles(&state, &caller).await?), &session)?;
    Ok(Envelope::ok(
        load_attendance_sheet(&state.pool, &center_id, &session).await?,
    ))
}

/// `PUT /api/v1/sessions/{id}/attendance` — bulk upsert of the
/// attendance sheet, all-or-nothing; TEACHER/TA only for assigned
/// sessions, a cancelled session refuses marking.
#[utoipa::path(
    put,
    path = "/api/v1/sessions/{id}/attendance",
    tag = "attendance",
    description = "Mark student attendance for one class session in bulk (present/absent/excused/late, optional teacher/coordinator notes), all-or-nothing; students must be actively enrolled in the class (ATTENDANCE_STUDENT_NOT_ENROLLED), a cancelled session answers SESSION_CANCELLED, TEACHER/TA only mark assigned sessions. Requires permission attendance:update.",
    params(("id" = String, Path, description = "Session id (UUID)")),
    request_body = MarkAttendanceRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated session attendance sheet", body = Envelope<SessionAttendance>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn mark_session_attendance(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(request): Json<MarkAttendanceRequest>,
) -> Result<Json<Envelope<SessionAttendance>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "attendance:update").await?;
    let center_id = require_center(&caller)?;
    let entries = validate_mark_entries(request.entries)?;
    let session =
        load_session_scope(&state.pool, &center_id, &session_id, caller.user_id()).await?;
    require_staff_scope(staff_scope(&caller_roles(&state, &caller).await?), &session)?;

    let mut tx = state.pool.begin().await?;
    // Serialize marking of one session so the enrollment check and
    // the upserts are atomic against concurrent markers and
    // withdrawals.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("lms-attendance:{}", session.session_id))
        .execute(&mut *tx)
        .await?;
    // Re-read the session status under the lock: it may have been
    // cancelled after the scope load above.
    let live_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM class_sessions \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&session.session_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    match live_status.as_deref() {
        None => return Err(session_not_found()),
        Some("cancelled") => return Err(session_cancelled()),
        Some(_) => {}
    }
    // Markable students: actively enrolled in the class, plus anyone
    // who already has a row for this session (history correction).
    let markable: HashSet<String> = sqlx::query_scalar::<_, String>(
        "SELECT student_id::text FROM enrollments \
         WHERE class_id = $1::uuid AND status = 'active' \
           AND deleted_at IS NULL \
         UNION \
         SELECT student_id::text FROM student_attendance \
         WHERE session_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&session.class_id)
    .bind(&session.session_id)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .collect();
    let not_enrolled: Vec<&str> = entries
        .iter()
        .map(|entry| entry.student_id.as_str())
        .filter(|student_id| !markable.contains(*student_id))
        .collect();
    if !not_enrolled.is_empty() {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ATTENDANCE_STUDENT_NOT_ENROLLED",
            "Every marked student must be actively enrolled in the class.",
        );
        error.details = Some(serde_json::json!({ "studentUserIds": not_enrolled }));
        return Err(error);
    }
    for entry in &entries {
        sqlx::query(
            "INSERT INTO student_attendance ( \
                 center_id, class_id, session_id, student_id, status, \
                 teacher_note, coordinator_note, marked_by, marked_at) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, $7, \
                 $8::uuid, now()) \
             ON CONFLICT (session_id, student_id) WHERE deleted_at IS NULL \
             DO UPDATE SET \
                 status = EXCLUDED.status, \
                 teacher_note = CASE WHEN $9 \
                     THEN EXCLUDED.teacher_note \
                     ELSE student_attendance.teacher_note END, \
                 coordinator_note = CASE WHEN $10 \
                     THEN EXCLUDED.coordinator_note \
                     ELSE student_attendance.coordinator_note END, \
                 marked_by = EXCLUDED.marked_by, \
                 marked_at = now(), updated_at = now()",
        )
        .bind(&center_id)
        .bind(&session.class_id)
        .bind(&session.session_id)
        .bind(&entry.student_id)
        .bind(&entry.status)
        .bind(entry.teacher_note.as_ref().and_then(Option::as_deref))
        .bind(entry.coordinator_note.as_ref().and_then(Option::as_deref))
        .bind(caller.user_id())
        .bind(entry.teacher_note.is_some())
        .bind(entry.coordinator_note.is_some())
        .execute(&mut *tx)
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "attendance.marked",
        "session",
        &session.session_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_attendance_sheet(&state.pool, &center_id, &session).await?,
    ))
}

// ---------------------------------------------------------------------
// Session feedback endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/sessions/{id}/feedback` — a student rates a
/// session they attended, once.
#[utoipa::path(
    post,
    path = "/api/v1/sessions/{id}/feedback",
    tag = "attendance",
    description = "Rate one class session as an actively enrolled student (rating 1-5, optional comment), once per session; a second rating answers FEEDBACK_ALREADY_SUBMITTED, a cancelled session SESSION_CANCELLED, a session that has not started SESSION_NOT_STARTED, a student marked absent/excused FEEDBACK_NOT_ATTENDED. Requires permission session-feedback:create.",
    params(("id" = String, Path, description = "Session id (UUID)")),
    request_body = CreateSessionFeedbackRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created", body = Envelope<SessionFeedback>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_session_feedback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(request): Json<CreateSessionFeedbackRequest>,
) -> Result<(StatusCode, Json<Envelope<SessionFeedback>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "session-feedback:create").await?;
    let center_id = require_center(&caller)?;
    let (rating, comment) = validate_feedback(request.rating, request.comment)?;
    let session =
        load_session_scope(&state.pool, &center_id, &session_id, caller.user_id()).await?;
    // Only actively enrolled students rate; everyone else sees the
    // same not-found as a missing session.
    if !session.caller_enrolled {
        return Err(session_not_found());
    }
    let attendance_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM student_attendance \
         WHERE session_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&session.session_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    feedback_gate(
        &session.status,
        session.timing,
        attendance_status.as_deref(),
    )?;

    let mut tx = state.pool.begin().await?;
    let feedback_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO session_feedback ( \
             center_id, class_id, session_id, student_id, rating, comment) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&session.class_id)
    .bind(&session.session_id)
    .bind(caller.user_id())
    .bind(rating)
    .bind(comment.as_deref())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        // One live feedback per (session, student) unique index.
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "FEEDBACK_ALREADY_SUBMITTED",
            "You have already rated this session.",
        ),
        _ => ApiError::from(error),
    })?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "session_feedback.created",
        "session_feedback",
        &feedback_id,
    )
    .await?;
    tx.commit().await?;
    let row = sqlx::query(
        "SELECT id::text AS id, rating, comment, created_at::text AS created_at \
         FROM session_feedback WHERE id = $1::uuid",
    )
    .bind(&feedback_id)
    .fetch_one(&state.pool)
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(SessionFeedback {
            id: row.try_get("id")?,
            rating: row.try_get("rating")?,
            comment: row.try_get("comment")?,
            created_at: row.try_get("created_at")?,
        }),
    ))
}

/// `GET /api/v1/sessions/{id}/feedback` — staff see the anonymized
/// aggregate and comments, a student only their own feedback.
#[utoipa::path(
    get,
    path = "/api/v1/sessions/{id}/feedback",
    tag = "attendance",
    description = "Session feedback view: staff receive feedbackCount, averageRating and anonymized comments (TEACHER/TA only for assigned sessions); an actively enrolled student receives only their own feedback and attendance status. Requires permission session-feedback:read.",
    params(("id" = String, Path, description = "Session id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Session feedback summary", body = Envelope<SessionFeedbackSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_session_feedback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Json<Envelope<SessionFeedbackSummary>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "session-feedback:read").await?;
    let center_id = require_center(&caller)?;
    let session =
        load_session_scope(&state.pool, &center_id, &session_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    // An account holding both staff and student roles gets the
    // staff view; the student view is for pure students.
    if let Some(scope) = staff_scope(&roles) {
        require_staff_scope(Some(scope), &session)?;
        let aggregate = sqlx::query_as::<_, (i64, Option<f64>)>(
            "SELECT count(*), avg(rating)::float8 FROM session_feedback \
             WHERE session_id = $1::uuid AND deleted_at IS NULL",
        )
        .bind(&session.session_id)
        .fetch_one(&state.pool)
        .await?;
        let rows = sqlx::query(
            "SELECT rating, comment, created_at::text AS created_at \
             FROM session_feedback \
             WHERE session_id = $1::uuid AND deleted_at IS NULL \
             ORDER BY created_at DESC LIMIT 100",
        )
        .bind(&session.session_id)
        .fetch_all(&state.pool)
        .await?;
        let mut comments = Vec::with_capacity(rows.len());
        for row in &rows {
            comments.push(FeedbackComment {
                rating: row.try_get("rating")?,
                comment: row.try_get("comment")?,
                created_at: row.try_get("created_at")?,
            });
        }
        return Ok(Envelope::ok(SessionFeedbackSummary {
            session_id: session.session_id.clone(),
            feedback_count: Some(aggregate.0),
            average_rating: aggregate.1,
            my_feedback: None,
            my_attendance_status: None,
            comments,
        }));
    }
    if !roles.iter().any(|role| role == "STUDENT") || !session.caller_enrolled {
        return Err(session_not_found());
    }
    let my_feedback = sqlx::query(
        "SELECT id::text AS id, rating, comment, created_at::text AS created_at \
         FROM session_feedback \
         WHERE session_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&session.session_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?
    .map(|row| -> Result<SessionFeedback, ApiError> {
        Ok(SessionFeedback {
            id: row.try_get("id")?,
            rating: row.try_get("rating")?,
            comment: row.try_get("comment")?,
            created_at: row.try_get("created_at")?,
        })
    })
    .transpose()?;
    let my_attendance_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM student_attendance \
         WHERE session_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&session.session_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    Ok(Envelope::ok(SessionFeedbackSummary {
        session_id: session.session_id.clone(),
        feedback_count: None,
        average_rating: None,
        my_feedback,
        my_attendance_status,
        comments: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(student: &str, status: &str) -> MarkAttendanceEntry {
        MarkAttendanceEntry {
            student_user_id: student.to_string(),
            status: status.to_string(),
            teacher_note: None,
            coordinator_note: None,
        }
    }

    const STUDENT_A: &str = "11111111-1111-4111-8111-111111111111";
    const STUDENT_B: &str = "22222222-2222-4222-8222-222222222222";

    #[test]
    fn mark_entries_are_allowlisted_and_deduplicated() {
        let validated = validate_mark_entries(vec![
            entry(STUDENT_A, " Present "),
            entry(STUDENT_B, "excused"),
        ])
        .unwrap();
        assert_eq!(validated[0].status, "present");
        assert_eq!(validated[1].status, "excused");
        // Empty batch, bad id, unknown status and a repeated student
        // are all plain validation errors before any database work.
        assert!(validate_mark_entries(Vec::new()).is_err());
        assert!(validate_mark_entries(vec![entry("not-a-uuid", "present")]).is_err());
        assert!(validate_mark_entries(vec![entry(STUDENT_A, "sick")]).is_err());
        assert!(
            validate_mark_entries(vec![entry(STUDENT_A, "present"), entry(STUDENT_A, "late")])
                .is_err()
        );
    }

    #[test]
    fn notes_are_tri_state_and_bounded() {
        let mut with_note = entry(STUDENT_A, "late");
        with_note.teacher_note = Some(Some("  Đến muộn 10 phút  ".to_string()));
        with_note.coordinator_note = Some(None);
        let validated = validate_mark_entries(vec![with_note]).unwrap();
        assert_eq!(
            validated[0].teacher_note,
            Some(Some("Đến muộn 10 phút".to_string()))
        );
        assert_eq!(validated[0].coordinator_note, Some(None));
        let mut long_note = entry(STUDENT_A, "present");
        long_note.teacher_note = Some(Some("x".repeat(MAX_NOTE_CHARS + 1)));
        assert!(validate_mark_entries(vec![long_note]).is_err());
        // Omitted note keeps the stored one.
        let validated = validate_mark_entries(vec![entry(STUDENT_A, "present")]).unwrap();
        assert_eq!(validated[0].teacher_note, None);
    }

    #[test]
    fn staff_scope_narrows_teacher_and_ta() {
        let roles = |codes: &[&str]| codes.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            staff_scope(&roles(&["SUPER_ADMIN"])),
            Some(StaffScope::Center)
        );
        assert_eq!(
            staff_scope(&roles(&["CLASS_COORDINATOR"])),
            Some(StaffScope::Center)
        );
        assert_eq!(
            staff_scope(&roles(&["TEACHER"])),
            Some(StaffScope::Assigned)
        );
        assert_eq!(staff_scope(&roles(&["TA"])), Some(StaffScope::Assigned));
        assert_eq!(staff_scope(&roles(&["STUDENT"])), None);
        assert_eq!(staff_scope(&roles(&["PARENT"])), None);
        // A manager role wins over a teaching role on the same account.
        assert_eq!(
            staff_scope(&roles(&["TEACHER", "ACADEMIC_MANAGER"])),
            Some(StaffScope::Center)
        );
    }

    #[test]
    fn feedback_gate_covers_cancelled_future_and_absent() {
        assert!(feedback_gate("scheduled", SessionTiming::Started, Some("present")).is_ok());
        assert!(feedback_gate("completed", SessionTiming::Started, None).is_ok());
        assert_eq!(
            feedback_gate("cancelled", SessionTiming::Started, Some("present"))
                .unwrap_err()
                .code,
            "SESSION_CANCELLED"
        );
        assert_eq!(
            feedback_gate("scheduled", SessionTiming::NotStarted, None)
                .unwrap_err()
                .code,
            "SESSION_NOT_STARTED"
        );
        for status in ["absent", "excused"] {
            assert_eq!(
                feedback_gate("completed", SessionTiming::Started, Some(status))
                    .unwrap_err()
                    .code,
                "FEEDBACK_NOT_ATTENDED"
            );
        }
        assert!(validate_feedback(5, Some("  Buổi học hay  ".to_string())).is_ok());
        assert!(validate_feedback(0, None).is_err());
        assert!(validate_feedback(6, None).is_err());
        assert!(validate_feedback(4, Some("x".repeat(MAX_COMMENT_CHARS + 1))).is_err());
    }

    #[test]
    fn summary_counts_every_status_and_unmarked() {
        let row = |status: Option<&str>| AttendanceEntry {
            student_user_id: STUDENT_A.to_string(),
            student_name: "Học viên".to_string(),
            student_email: "hocvien@example.com".to_string(),
            enrollment_status: "active".to_string(),
            status: status.map(str::to_string),
            teacher_note: None,
            coordinator_note: None,
            marked_by_name: None,
            marked_at: None,
            updated_at: None,
        };
        let summary = summarize(&[
            row(Some("present")),
            row(Some("present")),
            row(Some("absent")),
            row(Some("excused")),
            row(Some("late")),
            row(None),
        ]);
        assert_eq!(summary.total_students, 6);
        assert_eq!(summary.present, 2);
        assert_eq!(summary.absent, 1);
        assert_eq!(summary.excused, 1);
        assert_eq!(summary.late, 1);
        assert_eq!(summary.unmarked, 1);
    }
}
