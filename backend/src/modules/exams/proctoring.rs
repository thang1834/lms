//! Real-time exam proctoring (phase 9, feature 93, issue
//! #165): a live board of in-progress quiz attempts by
//! class/quiz with integrity-event alerts, and the proctor
//! actions pause, resume, reassign and force-submit.
//!
//! The board is a read model over `quiz_attempts` plus the
//! integrity log `quiz_attempt_events` (migration 0045);
//! the web page polls it, so no extra WebSocket channel is
//! needed for this slice (the feature-98 socket carries
//! notifications, not proctoring state). Alert levels are
//! derived from the event counts on read and never change
//! a score by themselves.
//!
//! Pause keeps `status = 'in_progress'` with `paused_at`
//! set (migration 0062), so the one-live-session and
//! one-in-progress unique indexes keep holding and the
//! student cannot start a second exam while paused. The
//! effective deadline adds every paused second (see
//! `ATTEMPT_DEADLINE_EXPR`), resuming folds the pause span
//! into `paused_total_seconds`, and a paused attempt never
//! expires and cannot be submitted until resumed.
//!
//! Reassign voids the live attempt with a required reason:
//! the paper and integrity log stay for review, the voided
//! attempt stops counting against `quizzes.max_attempts`,
//! and the student starts a fresh attempt (new randomized
//! paper, clock starts then) through the normal start
//! flow, so enrollment, quiz window, practice-pack credit
//! and exam-OTP rules apply exactly as for any start. The
//! quiz must still be open, otherwise the reassign refuses
//! with `QUIZ_NOT_OPEN` instead of voiding an attempt the
//! student could not replace.
//!
//! Force-submit requires a reason and grades the answers
//! stored on the attempt with the same `grade_paper` rule
//! as a student submit. Answers are only sent at submit
//! time in this slice, so a student who never submitted
//! has no stored answers and force-submits as an empty
//! paper; there is no autosave to recover yet. A proctor
//! may force-submit past the deadline and grace period
//! (the attempt is flagged late), including while paused.
//!
//! Scope mirrors the other exam slices: the caller's
//! `center_id` scopes every row and platform accounts are
//! refused. `ACADEMIC_MANAGER` and `EXAMINER` proctor the
//! whole center; a `TEACHER` is narrowed to classes they
//! teach, and a quiz, class or attempt outside that scope
//! answers the same not-found as a missing one.
//! `SUPER_ADMIN`, `CLASS_COORDINATOR`, `TA`, `STUDENT`,
//! `PARENT` and `PLATFORM_ADMIN` receive neither
//! proctoring permission (issue roles). Every action is
//! audit-logged with its reason in the audit metadata.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::exams::handler::{
    attempt_not_found, class_not_found, grade_paper, quiz_not_found, require_exams,
    trimmed_optional, AttemptAnswer, SnapshotQuestion, ATTEMPT_DEADLINE_EXPR,
};
use crate::modules::teacher::handler::has_role;

/// Issue roles for proctoring (feature 93).
const PROCTOR_ROLES: [&str; 3] = ["ACADEMIC_MANAGER", "TEACHER", "EXAMINER"];
/// Roles that proctor every class of the center; a plain
/// `TEACHER` is narrowed to classes they teach.
const WHOLE_CENTER_ROLES: [&str; 2] = ["ACADEMIC_MANAGER", "EXAMINER"];
/// Reason cap, matching the migration 0062 checks.
const MAX_REASON_CHARS: usize = 500;
/// Integrity events on one live attempt that raise the
/// board alert level from `watch` to `alert`.
const ALERT_EVENT_THRESHOLD: i64 = 5;
/// Tab switches that raise the alert level on their own.
const ALERT_TAB_SWITCH_THRESHOLD: i64 = 3;
/// Window for the summary's recent-integrity-event count.
const RECENT_EVENT_WINDOW_MINUTES: i64 = 15;
/// Quiz/class groups embedded in the summary answer.
const SUMMARY_GROUP_LIMIT: i64 = 100;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Integrity events of one type on one attempt.
#[derive(Serialize, Deserialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ProctoringEventCount {
    pub event_type: String,
    pub count: i64,
}

/// One attempt row of the proctoring board: who is sitting
/// which quiz, how much effective time is left, whether a
/// proctor pause holds it, and its integrity alerts. The
/// paper and answer key are never part of this payload.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ProctoredAttempt {
    pub id: String,
    pub quiz_id: String,
    pub quiz_title: String,
    /// `quick`, `midterm` or `final_module`.
    pub quiz_kind: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub student_id: String,
    pub student_name: String,
    pub attempt_number: i64,
    /// `in_progress`, `submitted`, `expired` or `voided`.
    pub status: String,
    /// True while a proctor pause holds this attempt.
    pub is_paused: bool,
    pub paused_at: Option<String>,
    /// Completed pause time folded into the deadline.
    pub paused_total_seconds: i64,
    pub pause_reason: Option<String>,
    pub started_at: String,
    /// Effective deadline including all paused time; while
    /// paused it is the deadline if resumed right now.
    pub deadline_at: String,
    /// Seconds until the effective deadline; negative once
    /// past it, frozen while paused.
    pub remaining_seconds: i64,
    pub submitted_at: Option<String>,
    pub score: Option<f64>,
    pub max_score: f64,
    pub correct_count: Option<i64>,
    pub total_questions: i64,
    pub submitted_late: bool,
    pub late_seconds: Option<i64>,
    pub voided_at: Option<String>,
    pub void_reason: Option<String>,
    pub force_submit_reason: Option<String>,
    /// Integrity events logged on this attempt.
    pub integrity_event_count: i64,
    /// `tab_hidden` events on this attempt.
    pub tab_switch_count: i64,
    /// Most recent integrity event, if any.
    pub last_integrity_event_type: Option<String>,
    pub last_integrity_event_at: Option<String>,
    pub integrity_events_by_type: Vec<ProctoringEventCount>,
    /// `none`, `watch` (any integrity event) or `alert`
    /// (at least 5 events or 3 tab switches). Advisory
    /// only; it never changes a score.
    pub alert_level: String,
}

/// One quiz (with its class) row of the proctoring summary.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ProctoringGroupSummary {
    pub quiz_id: String,
    pub quiz_title: String,
    pub quiz_kind: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub live_attempt_count: i64,
    pub paused_attempt_count: i64,
    /// Live attempts with at least one integrity event.
    pub alert_attempt_count: i64,
    pub integrity_event_count: i64,
    pub last_integrity_event_at: Option<String>,
}

/// Live proctoring totals for the caller's scope (and the
/// optional quiz/class filter), plus one row per quiz with
/// live attempts, most alerting first.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProctoringSummary {
    pub live_attempt_count: i64,
    pub running_attempt_count: i64,
    pub paused_attempt_count: i64,
    /// Live attempts with at least one integrity event.
    pub alert_attempt_count: i64,
    /// Integrity events on live attempts.
    pub integrity_event_count: i64,
    /// Integrity events on live attempts in the last
    /// 15 minutes.
    pub recent_integrity_event_count: i64,
    pub quiz_count: i64,
    pub class_count: i64,
    /// Attempts submitted in the last 24 hours in scope.
    pub submitted_last_24h_count: i64,
    pub groups: Vec<ProctoringGroupSummary>,
}

/// Proctor action body. The reason is required for
/// reassign and force-submit, optional for pause/resume;
/// at most 500 characters and always audit-logged.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProctoringActionRequest {
    pub reason: Option<String>,
}

/// Result of a reassign: the voided attempt plus the fresh
/// attempt grant it created for the student.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProctoringReassignment {
    /// The voided attempt, kept for review.
    pub attempt: ProctoredAttempt,
    /// True: the voided attempt no longer counts against
    /// the allowance, so the student may start a fresh
    /// attempt while the quiz is open.
    pub fresh_attempt_granted: bool,
    /// Attempts the student may still start on this quiz.
    pub remaining_attempts: i64,
    pub max_attempts: i64,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct ProctoringBoardQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub quiz_id: Option<String>,
    pub class_id: Option<String>,
    /// `live` (default, in progress), `running`, `paused`,
    /// `submitted`, `expired`, `voided` or `all`.
    pub state: Option<String>,
    /// Free-text match over the student name.
    pub q: Option<String>,
    /// Only attempts with at least one integrity event.
    pub alert_only: Option<bool>,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct ProctoringSummaryQuery {
    pub quiz_id: Option<String>,
    pub class_id: Option<String>,
}

// ---------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------

/// Whether the caller proctors the whole center (academic
/// manager or examiner), as opposed to a teacher narrowed
/// to their own classes.
fn whole_center(roles: &[String]) -> bool {
    has_role(roles, &WHOLE_CENTER_ROLES)
}

/// Whether the caller may proctor attempts of a class
/// taught by `class_teacher_id`.
fn proctor_scope_allows(roles: &[String], caller_id: &str, class_teacher_id: Option<&str>) -> bool {
    whole_center(roles) || (has_role(roles, &["TEACHER"]) && class_teacher_id == Some(caller_id))
}

/// Maps the board `state` filter to a status plus an
/// optional paused flag. The default board is live
/// attempts, paused ones included.
fn board_state_filter(
    state: Option<&str>,
) -> Result<(Option<&'static str>, Option<bool>), ApiError> {
    match state {
        None | Some("live") => Ok((Some("in_progress"), None)),
        Some("running") => Ok((Some("in_progress"), Some(false))),
        Some("paused") => Ok((Some("in_progress"), Some(true))),
        Some("submitted") => Ok((Some("submitted"), None)),
        Some("expired") => Ok((Some("expired"), None)),
        Some("voided") => Ok((Some("voided"), None)),
        Some("all") => Ok((None, None)),
        Some(_) => Err(ApiError::validation(
            "state must be live, running, paused, submitted, expired, voided or all.",
        )),
    }
}

/// Whether a proctor action must carry a reason. An enum
/// instead of a bool so a call site cannot silently drop
/// the reason requirement (clippy config: no bool params).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReasonRequirement {
    Required,
    Optional,
}

/// Validates a proctor action reason: trimmed, capped, and
/// present when the action requires one (reassign and
/// force-submit destroy or finalize a live attempt, so
/// they always carry a reason into the audit log).
fn validate_reason(
    raw: Option<&str>,
    requirement: ReasonRequirement,
) -> Result<Option<String>, ApiError> {
    let reason = trimmed_optional(
        raw,
        MAX_REASON_CHARS,
        "reason must be at most 500 characters.",
    )?;
    if requirement == ReasonRequirement::Required && reason.is_none() {
        return Err(ApiError::validation(
            "reason is required for this proctor action.",
        ));
    }
    Ok(reason)
}

/// Board alert level from the integrity counts. Advisory
/// only: proctors decide, the level never penalizes.
fn alert_level(integrity_event_count: i64, tab_switch_count: i64) -> &'static str {
    if integrity_event_count >= ALERT_EVENT_THRESHOLD
        || tab_switch_count >= ALERT_TAB_SWITCH_THRESHOLD
    {
        "alert"
    } else if integrity_event_count > 0 {
        "watch"
    } else {
        "none"
    }
}

fn not_in_progress() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "QUIZ_ATTEMPT_NOT_IN_PROGRESS",
        "This attempt is no longer in progress.",
    )
}

// ---------------------------------------------------------------------
// Scope and row loading
// ---------------------------------------------------------------------

/// Validates the optional quiz/class filters against the
/// caller's scope: a filter naming a quiz or class of
/// another center, or another teacher's class, answers the
/// same not-found as a missing one.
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
            Some(teacher_id) if proctor_scope_allows(roles, caller_id, teacher_id.as_deref()) => {}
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
            Some(teacher_id) if proctor_scope_allows(roles, caller_id, teacher_id.as_deref()) => {}
            _ => return Err(class_not_found()),
        }
    }
    Ok(())
}

/// Board row columns (aliases `a`/`z`/`c`/`u` like the
/// attempt payload), shared by the board list and the
/// single-attempt reload after an action.
fn board_columns() -> String {
    format!(
        "a.id::text AS id, a.quiz_id::text AS quiz_id, \
         z.title AS quiz_title, z.quiz_kind, \
         a.class_id::text AS class_id, c.code AS class_code, \
         c.name AS class_name, \
         a.student_id::text AS student_id, u.full_name AS student_name, \
         a.attempt_number, a.status, \
         (a.paused_at IS NOT NULL) AS is_paused, \
         a.paused_at::text AS paused_at, \
         a.paused_total_seconds::bigint AS paused_total_seconds, \
         a.pause_reason, a.started_at::text AS started_at, \
         {ATTEMPT_DEADLINE_EXPR}::text AS deadline_at, \
         floor(extract(epoch FROM {ATTEMPT_DEADLINE_EXPR} - now()))::bigint \
           AS remaining_seconds, \
         a.submitted_at::text AS submitted_at, \
         a.score::float8 AS score, a.max_score::float8 AS max_score, \
         a.correct_count, jsonb_array_length(a.paper) AS total_questions, \
         a.submitted_late, a.late_seconds, \
         a.voided_at::text AS voided_at, a.void_reason, \
         a.force_submit_reason, \
         (SELECT count(*) FROM quiz_attempt_events ev \
           WHERE ev.attempt_id = a.id AND ev.deleted_at IS NULL) \
           AS integrity_event_count, \
         (SELECT count(*) FROM quiz_attempt_events ev \
           WHERE ev.attempt_id = a.id AND ev.deleted_at IS NULL \
             AND ev.event_type = 'tab_hidden') \
           AS tab_switch_count, \
         (SELECT ev.event_type FROM quiz_attempt_events ev \
           WHERE ev.attempt_id = a.id AND ev.deleted_at IS NULL \
           ORDER BY ev.occurred_at DESC, ev.id DESC LIMIT 1) \
           AS last_integrity_event_type, \
         (SELECT ev.occurred_at::text FROM quiz_attempt_events ev \
           WHERE ev.attempt_id = a.id AND ev.deleted_at IS NULL \
           ORDER BY ev.occurred_at DESC, ev.id DESC LIMIT 1) \
           AS last_integrity_event_at, \
         (SELECT COALESCE(json_agg(json_build_object( \
              'eventType', grouped.event_type, 'count', grouped.total) \
              ORDER BY grouped.total DESC, grouped.event_type), '[]'::json)::text \
           FROM (SELECT ev.event_type, count(*) AS total \
                   FROM quiz_attempt_events ev \
                  WHERE ev.attempt_id = a.id AND ev.deleted_at IS NULL \
                  GROUP BY ev.event_type) grouped) \
           AS integrity_events_by_type"
    )
}

fn proctored_from_row(row: &sqlx::postgres::PgRow) -> Result<ProctoredAttempt, ApiError> {
    let integrity_event_count: i64 = row.try_get("integrity_event_count")?;
    let tab_switch_count: i64 = row.try_get("tab_switch_count")?;
    Ok(ProctoredAttempt {
        id: row.try_get("id")?,
        quiz_id: row.try_get("quiz_id")?,
        quiz_title: row.try_get("quiz_title")?,
        quiz_kind: row.try_get("quiz_kind")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        attempt_number: row.try_get("attempt_number")?,
        status: row.try_get("status")?,
        is_paused: row.try_get("is_paused")?,
        paused_at: row.try_get("paused_at")?,
        paused_total_seconds: row.try_get("paused_total_seconds")?,
        pause_reason: row.try_get("pause_reason")?,
        started_at: row.try_get("started_at")?,
        deadline_at: row.try_get("deadline_at")?,
        remaining_seconds: row.try_get("remaining_seconds")?,
        submitted_at: row.try_get("submitted_at")?,
        score: row.try_get("score")?,
        max_score: row.try_get("max_score")?,
        correct_count: row.try_get("correct_count")?,
        total_questions: row.try_get("total_questions")?,
        submitted_late: row.try_get("submitted_late")?,
        late_seconds: row.try_get("late_seconds")?,
        voided_at: row.try_get("voided_at")?,
        void_reason: row.try_get("void_reason")?,
        force_submit_reason: row.try_get("force_submit_reason")?,
        integrity_event_count,
        tab_switch_count,
        last_integrity_event_type: row.try_get("last_integrity_event_type")?,
        last_integrity_event_at: row.try_get("last_integrity_event_at")?,
        integrity_events_by_type: serde_json::from_str(
            &row.try_get::<String, _>("integrity_events_by_type")?,
        )
        .map_err(|_| ApiError::internal())?,
        alert_level: alert_level(integrity_event_count, tab_switch_count).to_string(),
    })
}

/// Reloads one board row after an action committed. Scope
/// was already checked inside the action transaction.
async fn load_proctored_attempt(
    state: &AppState,
    center_id: &str,
    attempt_id: &str,
) -> Result<ProctoredAttempt, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM quiz_attempts a \
         JOIN quizzes z ON z.id = a.quiz_id \
         JOIN classes c ON c.id = a.class_id \
         JOIN users u ON u.id = a.student_id \
         WHERE a.id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL",
        board_columns()
    )))
    .bind(attempt_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(attempt_not_found());
    };
    proctored_from_row(&row)
}

/// Audit-logs one proctor action inside the caller's
/// transaction, reason and outcome in the metadata.
async fn audit_proctor_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    action: &str,
    attempt_id: &str,
    metadata: serde_json::Value,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, 'quiz_attempt', $4, $5::jsonb)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(attempt_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Board and summary handlers
// ---------------------------------------------------------------------

#[utoipa::path(
    get,
    path = "/api/v1/exam-proctoring/board",
    tag = "exams",
    description = "Real-time proctoring board (feature 93): attempts of the caller's scope, least effective time remaining first, paginated page/perPage (default 20, max 100). Default state=live lists in-progress attempts (paused included); state also accepts running, paused, submitted, expired, voided and all. Filters quizId, classId, q (student name) and alertOnly (at least one integrity event). Each row carries the effective deadline including paused time, remainingSeconds (frozen while paused), pause state and integrity alerts (counts by type, tab switches, last event, alertLevel none/watch/alert). A quiz/class outside scope answers QUIZ_NOT_FOUND/CLASS_NOT_FOUND. Requires permission exam-proctoring:read (ACADEMIC_MANAGER/EXAMINER whole center, TEACHER own classes).",
    params(ProctoringBoardQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of proctored attempts", body = Envelope<Vec<ProctoredAttempt>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_proctoring_board(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ProctoringBoardQuery>,
) -> Result<Json<Envelope<Vec<ProctoredAttempt>>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "exam-proctoring:read", &PROCTOR_ROLES).await?;
    let (status_filter, paused_filter) = board_state_filter(query.state.as_deref())?;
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
    // class, $6 status, $7 paused, $8 search, $9 alertOnly.
    let scope_where = "a.center_id = $1::uuid AND a.deleted_at IS NULL \
         AND ($2 OR c.teacher_id = $3::uuid) \
         AND ($4::uuid IS NULL OR a.quiz_id = $4::uuid) \
         AND ($5::uuid IS NULL OR a.class_id = $5::uuid) \
         AND ($6::text IS NULL OR a.status = $6) \
         AND ($7::boolean IS NULL OR (a.paused_at IS NOT NULL) = $7) \
         AND ($8::text IS NULL OR strpos(lower(u.full_name), $8) > 0) \
         AND (NOT $9 OR EXISTS (SELECT 1 FROM quiz_attempt_events ev \
               WHERE ev.attempt_id = a.id AND ev.deleted_at IS NULL))";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM quiz_attempts a \
         JOIN classes c ON c.id = a.class_id \
         JOIN users u ON u.id = a.student_id \
         WHERE {scope_where}"
    )))
    .bind(&center_id)
    .bind(whole_center(&roles))
    .bind(caller.user_id())
    .bind(query.quiz_id.as_deref())
    .bind(query.class_id.as_deref())
    .bind(status_filter)
    .bind(paused_filter)
    .bind(search.as_deref())
    .bind(query.alert_only.unwrap_or(false))
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM quiz_attempts a \
         JOIN quizzes z ON z.id = a.quiz_id \
         JOIN classes c ON c.id = a.class_id \
         JOIN users u ON u.id = a.student_id \
         WHERE {scope_where} \
         ORDER BY (a.status = 'in_progress') DESC, \
                  remaining_seconds ASC, a.started_at ASC, a.id ASC \
         LIMIT $10 OFFSET $11",
        board_columns()
    )))
    .bind(&center_id)
    .bind(whole_center(&roles))
    .bind(caller.user_id())
    .bind(query.quiz_id.as_deref())
    .bind(query.class_id.as_deref())
    .bind(status_filter)
    .bind(paused_filter)
    .bind(search.as_deref())
    .bind(query.alert_only.unwrap_or(false))
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut attempts = Vec::with_capacity(rows.len());
    for row in &rows {
        attempts.push(proctored_from_row(row)?);
    }
    Ok(Envelope::paged(attempts, page_meta(page, per_page, total)))
}

#[utoipa::path(
    get,
    path = "/api/v1/exam-proctoring/summary",
    tag = "exams",
    description = "Live proctoring totals for the caller's scope (feature 93), optionally filtered by quizId/classId: live/running/paused attempts, attempts with integrity alerts, integrity events on live attempts (total and last 15 minutes), distinct quizzes/classes, submissions in the last 24 hours, and one group row per quiz with live attempts, most alerting first. A quiz/class outside scope answers QUIZ_NOT_FOUND/CLASS_NOT_FOUND. Requires permission exam-proctoring:read (ACADEMIC_MANAGER/EXAMINER whole center, TEACHER own classes).",
    params(ProctoringSummaryQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Proctoring summary", body = Envelope<ProctoringSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_proctoring_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ProctoringSummaryQuery>,
) -> Result<Json<Envelope<ProctoringSummary>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "exam-proctoring:read", &PROCTOR_ROLES).await?;
    validate_filter_scope(
        &state,
        &center_id,
        caller.user_id(),
        &roles,
        query.quiz_id.as_deref(),
        query.class_id.as_deref(),
    )
    .await?;
    // $1 center, $2 whole-center, $3 caller, $4 quiz, $5 class.
    let scoped_live = "SELECT a.id, a.quiz_id, a.class_id, a.paused_at \
         FROM quiz_attempts a JOIN classes c ON c.id = a.class_id \
         WHERE a.center_id = $1::uuid AND a.deleted_at IS NULL \
           AND a.status = 'in_progress' \
           AND ($2 OR c.teacher_id = $3::uuid) \
           AND ($4::uuid IS NULL OR a.quiz_id = $4::uuid) \
           AND ($5::uuid IS NULL OR a.class_id = $5::uuid)";
    let totals = sqlx::query(sqlx::AssertSqlSafe(format!(
        "WITH scoped AS ({scoped_live}) \
         SELECT count(*) AS live_attempt_count, \
           count(*) FILTER (WHERE paused_at IS NULL) AS running_attempt_count, \
           count(*) FILTER (WHERE paused_at IS NOT NULL) AS paused_attempt_count, \
           count(*) FILTER (WHERE EXISTS ( \
               SELECT 1 FROM quiz_attempt_events ev \
                WHERE ev.attempt_id = scoped.id AND ev.deleted_at IS NULL)) \
             AS alert_attempt_count, \
           (SELECT count(*) FROM quiz_attempt_events ev \
             JOIN scoped ON scoped.id = ev.attempt_id \
             WHERE ev.deleted_at IS NULL) AS integrity_event_count, \
           (SELECT count(*) FROM quiz_attempt_events ev \
             JOIN scoped ON scoped.id = ev.attempt_id \
             WHERE ev.deleted_at IS NULL \
               AND ev.occurred_at > now() - make_interval(mins => $6)) \
             AS recent_integrity_event_count, \
           count(DISTINCT quiz_id) AS quiz_count, \
           count(DISTINCT class_id) AS class_count \
         FROM scoped"
    )))
    .bind(&center_id)
    .bind(whole_center(&roles))
    .bind(caller.user_id())
    .bind(query.quiz_id.as_deref())
    .bind(query.class_id.as_deref())
    .bind(RECENT_EVENT_WINDOW_MINUTES)
    .fetch_one(&state.pool)
    .await?;
    let submitted_last_24h_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM quiz_attempts a \
         JOIN classes c ON c.id = a.class_id \
         WHERE a.center_id = $1::uuid AND a.deleted_at IS NULL \
           AND a.status = 'submitted' \
           AND a.submitted_at > now() - interval '24 hours' \
           AND ($2 OR c.teacher_id = $3::uuid) \
           AND ($4::uuid IS NULL OR a.quiz_id = $4::uuid) \
           AND ($5::uuid IS NULL OR a.class_id = $5::uuid)",
    )
    .bind(&center_id)
    .bind(whole_center(&roles))
    .bind(caller.user_id())
    .bind(query.quiz_id.as_deref())
    .bind(query.class_id.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let group_rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "WITH scoped AS ({scoped_live}) \
         SELECT z.id::text AS quiz_id, z.title AS quiz_title, z.quiz_kind, \
           c.id::text AS class_id, c.code AS class_code, c.name AS class_name, \
           count(*) AS live_attempt_count, \
           count(*) FILTER (WHERE scoped.paused_at IS NOT NULL) \
             AS paused_attempt_count, \
           count(*) FILTER (WHERE EXISTS ( \
               SELECT 1 FROM quiz_attempt_events ev \
                WHERE ev.attempt_id = scoped.id AND ev.deleted_at IS NULL)) \
             AS alert_attempt_count, \
           (SELECT count(*) FROM quiz_attempt_events ev \
             JOIN scoped s2 ON s2.id = ev.attempt_id \
             WHERE ev.deleted_at IS NULL AND s2.quiz_id = z.id) \
             AS integrity_event_count, \
           (SELECT max(ev.occurred_at)::text FROM quiz_attempt_events ev \
             JOIN scoped s3 ON s3.id = ev.attempt_id \
             WHERE ev.deleted_at IS NULL AND s3.quiz_id = z.id) \
             AS last_integrity_event_at \
         FROM scoped \
         JOIN quizzes z ON z.id = scoped.quiz_id \
         JOIN classes c ON c.id = scoped.class_id \
         GROUP BY z.id, z.title, z.quiz_kind, c.id, c.code, c.name \
         ORDER BY alert_attempt_count DESC, live_attempt_count DESC, \
                  z.title ASC, z.id ASC \
         LIMIT $6"
    )))
    .bind(&center_id)
    .bind(whole_center(&roles))
    .bind(caller.user_id())
    .bind(query.quiz_id.as_deref())
    .bind(query.class_id.as_deref())
    .bind(SUMMARY_GROUP_LIMIT)
    .fetch_all(&state.pool)
    .await?;
    let mut groups = Vec::with_capacity(group_rows.len());
    for row in &group_rows {
        groups.push(ProctoringGroupSummary {
            quiz_id: row.try_get("quiz_id")?,
            quiz_title: row.try_get("quiz_title")?,
            quiz_kind: row.try_get("quiz_kind")?,
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            live_attempt_count: row.try_get("live_attempt_count")?,
            paused_attempt_count: row.try_get("paused_attempt_count")?,
            alert_attempt_count: row.try_get("alert_attempt_count")?,
            integrity_event_count: row.try_get("integrity_event_count")?,
            last_integrity_event_at: row.try_get("last_integrity_event_at")?,
        });
    }
    Ok(Envelope::ok(ProctoringSummary {
        live_attempt_count: totals.try_get("live_attempt_count")?,
        running_attempt_count: totals.try_get("running_attempt_count")?,
        paused_attempt_count: totals.try_get("paused_attempt_count")?,
        alert_attempt_count: totals.try_get("alert_attempt_count")?,
        integrity_event_count: totals.try_get("integrity_event_count")?,
        recent_integrity_event_count: totals.try_get("recent_integrity_event_count")?,
        quiz_count: totals.try_get("quiz_count")?,
        class_count: totals.try_get("class_count")?,
        submitted_last_24h_count,
        groups,
    }))
}

// ---------------------------------------------------------------------
// Proctor actions
// ---------------------------------------------------------------------

/// One live attempt locked for a proctor action, with the
/// fields the four actions decide on.
struct ActionAttempt {
    student_id: String,
    quiz_id: String,
    status: String,
    is_paused: bool,
    max_attempts: i64,
    quiz_open_now: bool,
    paper: String,
    answers: Option<String>,
    /// Seconds past the effective deadline at the pause
    /// moment (or now when running); negative when early.
    late_seconds: i64,
    /// Current pause span in seconds; 0 when running.
    paused_span_seconds: i64,
}

/// Locks the attempt row and applies the proctor scope: an
/// attempt of another center, or another teacher's class,
/// answers the same not-found as a missing one. Locking
/// serializes proctor actions against each other and
/// against a racing student submit (which locks the same
/// row).
async fn lock_attempt_for_action(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    attempt_id: &str,
    caller_id: &str,
    roles: &[String],
) -> Result<ActionAttempt, ApiError> {
    if uuid::Uuid::parse_str(attempt_id).is_err() {
        return Err(attempt_not_found());
    }
    let row = sqlx::query(
        "SELECT a.student_id::text AS student_id, a.status, \
             (a.paused_at IS NOT NULL) AS is_paused, \
             a.quiz_id::text AS quiz_id, \
             c.teacher_id::text AS class_teacher_id, \
             z.max_attempts, \
             (z.status = 'published' \
               AND (z.opens_at IS NULL OR z.opens_at <= now()) \
               AND (z.closes_at IS NULL OR z.closes_at > now())) \
               AS quiz_open_now, \
             a.paper::text AS paper, a.answers::text AS answers, \
             floor(extract(epoch FROM COALESCE(a.paused_at, now()) \
                 - (a.started_at + make_interval( \
                     mins => z.duration_minutes, \
                     secs => a.paused_total_seconds))))::bigint \
               AS late_seconds, \
             CASE WHEN a.paused_at IS NULL THEN 0 \
               ELSE floor(extract(epoch FROM now() - a.paused_at))::bigint \
             END AS paused_span_seconds \
         FROM quiz_attempts a \
         JOIN quizzes z ON z.id = a.quiz_id \
         JOIN classes c ON c.id = a.class_id \
         WHERE a.id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL \
         FOR UPDATE OF a",
    )
    .bind(attempt_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Err(attempt_not_found());
    };
    let class_teacher_id: Option<String> = row.try_get("class_teacher_id")?;
    if !proctor_scope_allows(roles, caller_id, class_teacher_id.as_deref()) {
        return Err(attempt_not_found());
    }
    Ok(ActionAttempt {
        student_id: row.try_get("student_id")?,
        quiz_id: row.try_get("quiz_id")?,
        status: row.try_get("status")?,
        is_paused: row.try_get("is_paused")?,
        max_attempts: row.try_get("max_attempts")?,
        quiz_open_now: row.try_get("quiz_open_now")?,
        paper: row.try_get("paper")?,
        answers: row.try_get("answers")?,
        late_seconds: row.try_get("late_seconds")?,
        paused_span_seconds: row.try_get("paused_span_seconds")?,
    })
}

#[utoipa::path(
    post,
    path = "/api/v1/exam-proctoring/attempts/{id}/pause",
    tag = "exams",
    description = "Pause a live attempt (feature 93): the student cannot submit while paused, the effective deadline freezes and the attempt never expires until resumed; the one-live-session rule keeps holding. Optional reason is stored and audit-logged. An already paused attempt answers 409 QUIZ_ATTEMPT_ALREADY_PAUSED, a finished one 409 QUIZ_ATTEMPT_NOT_IN_PROGRESS, an attempt outside scope QUIZ_ATTEMPT_NOT_FOUND. Requires permission exam-proctoring:manage (ACADEMIC_MANAGER/EXAMINER whole center, TEACHER own classes).",
    params(("id" = String, Path, description = "Quiz attempt id")),
    request_body = ProctoringActionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Paused attempt", body = Envelope<ProctoredAttempt>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn pause_attempt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ProctoringActionRequest>,
) -> Result<Json<Envelope<ProctoredAttempt>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "exam-proctoring:manage", &PROCTOR_ROLES).await?;
    let reason = validate_reason(body.reason.as_deref(), ReasonRequirement::Optional)?;
    let mut tx = state.pool.begin().await?;
    let attempt =
        lock_attempt_for_action(&mut tx, &center_id, &id, caller.user_id(), &roles).await?;
    if attempt.status != "in_progress" {
        return Err(not_in_progress());
    }
    if attempt.is_paused {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "QUIZ_ATTEMPT_ALREADY_PAUSED",
            "This attempt is already paused.",
        ));
    }
    sqlx::query(
        "UPDATE quiz_attempts SET paused_at = now(), pause_reason = $2, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid",
    )
    .bind(&id)
    .bind(reason.as_deref())
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_proctor_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "exam_proctoring.paused",
        &id,
        serde_json::json!({
            "reason": reason,
            "studentId": attempt.student_id,
            "quizId": attempt.quiz_id,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_proctored_attempt(&state, &center_id, &id).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/exam-proctoring/attempts/{id}/resume",
    tag = "exams",
    description = "Resume a proctor-paused attempt (feature 93): the pause span is folded into pausedTotalSeconds, so the effective deadline extends by exactly the paused duration and the student keeps the remaining time they had when paused. Optional reason is audit-logged. An attempt that is not paused answers 409 QUIZ_ATTEMPT_NOT_PAUSED, a finished one 409 QUIZ_ATTEMPT_NOT_IN_PROGRESS, an attempt outside scope QUIZ_ATTEMPT_NOT_FOUND. Requires permission exam-proctoring:manage (ACADEMIC_MANAGER/EXAMINER whole center, TEACHER own classes).",
    params(("id" = String, Path, description = "Quiz attempt id")),
    request_body = ProctoringActionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Resumed attempt", body = Envelope<ProctoredAttempt>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn resume_attempt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ProctoringActionRequest>,
) -> Result<Json<Envelope<ProctoredAttempt>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "exam-proctoring:manage", &PROCTOR_ROLES).await?;
    let reason = validate_reason(body.reason.as_deref(), ReasonRequirement::Optional)?;
    let mut tx = state.pool.begin().await?;
    let attempt =
        lock_attempt_for_action(&mut tx, &center_id, &id, caller.user_id(), &roles).await?;
    if attempt.status != "in_progress" {
        return Err(not_in_progress());
    }
    if !attempt.is_paused {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "QUIZ_ATTEMPT_NOT_PAUSED",
            "This attempt is not paused.",
        ));
    }
    sqlx::query(
        "UPDATE quiz_attempts \
         SET paused_total_seconds = paused_total_seconds \
               + floor(extract(epoch FROM now() - paused_at))::integer, \
             paused_at = NULL, pause_reason = NULL, \
             updated_at = now(), updated_by = $2::uuid \
         WHERE id = $1::uuid",
    )
    .bind(&id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_proctor_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "exam_proctoring.resumed",
        &id,
        serde_json::json!({
            "reason": reason,
            "studentId": attempt.student_id,
            "quizId": attempt.quiz_id,
            "pausedSeconds": attempt.paused_span_seconds,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_proctored_attempt(&state, &center_id, &id).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/exam-proctoring/attempts/{id}/reassign",
    tag = "exams",
    description = "Reassign a live attempt (feature 93): void it with a required reason and grant a fresh attempt. The voided paper and integrity log stay for review, the voided attempt stops counting against maxAttempts, and the student starts a fresh randomized attempt through the normal start flow (enrollment, window, practice-pack and exam-OTP rules apply as usual). The quiz must still be open, otherwise 422 QUIZ_NOT_OPEN and nothing is voided. A finished attempt answers 409 QUIZ_ATTEMPT_NOT_IN_PROGRESS, an attempt outside scope QUIZ_ATTEMPT_NOT_FOUND, a missing reason VALIDATION_FAILED. Audit-logged. Requires permission exam-proctoring:manage (ACADEMIC_MANAGER/EXAMINER whole center, TEACHER own classes).",
    params(("id" = String, Path, description = "Quiz attempt id")),
    request_body = ProctoringActionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Voided attempt and fresh-attempt grant", body = Envelope<ProctoringReassignment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reassign_attempt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ProctoringActionRequest>,
) -> Result<Json<Envelope<ProctoringReassignment>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "exam-proctoring:manage", &PROCTOR_ROLES).await?;
    let reason = validate_reason(body.reason.as_deref(), ReasonRequirement::Required)?;
    let mut tx = state.pool.begin().await?;
    let attempt =
        lock_attempt_for_action(&mut tx, &center_id, &id, caller.user_id(), &roles).await?;
    if attempt.status != "in_progress" {
        return Err(not_in_progress());
    }
    if !attempt.quiz_open_now {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "QUIZ_NOT_OPEN",
            "This quiz is not open right now, so a fresh attempt cannot be granted.",
        ));
    }
    sqlx::query(
        "UPDATE quiz_attempts SET status = 'voided', voided_at = now(), \
             void_reason = $2, paused_at = NULL, pause_reason = NULL, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid",
    )
    .bind(&id)
    .bind(reason.as_deref())
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    let used: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM quiz_attempts \
         WHERE quiz_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL AND status <> 'voided'",
    )
    .bind(&attempt.quiz_id)
    .bind(&attempt.student_id)
    .fetch_one(&mut *tx)
    .await?;
    let remaining_attempts = (attempt.max_attempts - used).max(0);
    audit_proctor_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "exam_proctoring.reassigned",
        &id,
        serde_json::json!({
            "reason": reason,
            "studentId": attempt.student_id,
            "quizId": attempt.quiz_id,
            "remainingAttempts": remaining_attempts,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(ProctoringReassignment {
        attempt: load_proctored_attempt(&state, &center_id, &id).await?,
        fresh_attempt_granted: true,
        remaining_attempts,
        max_attempts: attempt.max_attempts,
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/exam-proctoring/attempts/{id}/force-submit",
    tag = "exams",
    description = "Force-submit a live attempt with a required reason (feature 93): the answers stored on the attempt are graded with the same rule as a student submit (empty when the student never submitted, since answers only arrive at submit time), the score feeds the class gradebook, and forceSubmitReason records why. Allowed while paused and past the deadline/grace period, flagged submittedLate when past the effective deadline. A finished attempt answers 409 QUIZ_ATTEMPT_NOT_IN_PROGRESS, an attempt outside scope QUIZ_ATTEMPT_NOT_FOUND, a missing reason VALIDATION_FAILED. Audit-logged. Requires permission exam-proctoring:manage (ACADEMIC_MANAGER/EXAMINER whole center, TEACHER own classes).",
    params(("id" = String, Path, description = "Quiz attempt id")),
    request_body = ProctoringActionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Force-submitted attempt with its score", body = Envelope<ProctoredAttempt>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn force_submit_attempt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ProctoringActionRequest>,
) -> Result<Json<Envelope<ProctoredAttempt>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "exam-proctoring:manage", &PROCTOR_ROLES).await?;
    let reason = validate_reason(body.reason.as_deref(), ReasonRequirement::Required)?;
    let mut tx = state.pool.begin().await?;
    let attempt =
        lock_attempt_for_action(&mut tx, &center_id, &id, caller.user_id(), &roles).await?;
    if attempt.status != "in_progress" {
        return Err(not_in_progress());
    }
    let paper: Vec<SnapshotQuestion> =
        serde_json::from_str(&attempt.paper).map_err(|_| ApiError::internal())?;
    let answers: Vec<AttemptAnswer> = match attempt.answers.as_deref() {
        Some(text) => serde_json::from_str(text).map_err(|_| ApiError::internal())?,
        None => Vec::new(),
    };
    // Same grading rule as a student submit, never a
    // divergent proctor grader.
    let (score, correct_count) = grade_paper(&paper, &answers);
    let submitted_late = attempt.late_seconds > 0;
    sqlx::query(
        "UPDATE quiz_attempts SET status = 'submitted', \
             answers = COALESCE(answers, '[]'::jsonb), \
             score = $2::numeric, correct_count = $3, \
             submitted_at = now(), submitted_late = $4, \
             late_seconds = CASE WHEN $4 THEN $5::integer END, \
             force_submit_reason = $6, \
             paused_at = NULL, pause_reason = NULL, \
             updated_at = now(), updated_by = $7::uuid \
         WHERE id = $1::uuid",
    )
    .bind(&id)
    .bind(score)
    .bind(correct_count)
    .bind(submitted_late)
    .bind(attempt.late_seconds)
    .bind(reason.as_deref())
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_proctor_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "exam_proctoring.force_submitted",
        &id,
        serde_json::json!({
            "reason": reason,
            "studentId": attempt.student_id,
            "quizId": attempt.quiz_id,
            "score": score,
            "correctCount": correct_count,
            "submittedLate": submitted_late,
            "wasPaused": attempt.is_paused,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_proctored_attempt(&state, &center_id, &id).await?,
    ))
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(|code| (*code).to_string()).collect()
    }

    #[test]
    fn proctor_scope_narrows_teacher_to_own_classes() {
        let teacher = roles(&["TEACHER"]);
        assert!(proctor_scope_allows(&teacher, "t1", Some("t1")));
        assert!(!proctor_scope_allows(&teacher, "t1", Some("t2")));
        assert!(!proctor_scope_allows(&teacher, "t1", None));
        for whole in [roles(&["EXAMINER"]), roles(&["ACADEMIC_MANAGER"])] {
            assert!(proctor_scope_allows(&whole, "anyone", Some("t2")));
            assert!(proctor_scope_allows(&whole, "anyone", None));
        }
        // A teacher who is also an examiner proctors the
        // whole center; roles without proctoring never do.
        assert!(proctor_scope_allows(
            &roles(&["TEACHER", "EXAMINER"]),
            "t1",
            Some("t2")
        ));
        for denied in [
            roles(&["STUDENT"]),
            roles(&["PARENT"]),
            roles(&["TA"]),
            roles(&["SUPER_ADMIN"]),
            roles(&["CLASS_COORDINATOR"]),
        ] {
            assert!(!proctor_scope_allows(&denied, "t1", Some("t1")));
        }
    }

    #[test]
    fn board_state_filter_defaults_to_live() {
        assert_eq!(
            board_state_filter(None).expect("default"),
            (Some("in_progress"), None)
        );
        assert_eq!(
            board_state_filter(Some("live")).expect("live"),
            (Some("in_progress"), None)
        );
        assert_eq!(
            board_state_filter(Some("paused")).expect("paused"),
            (Some("in_progress"), Some(true))
        );
        assert_eq!(
            board_state_filter(Some("running")).expect("running"),
            (Some("in_progress"), Some(false))
        );
        assert_eq!(
            board_state_filter(Some("voided")).expect("voided"),
            (Some("voided"), None)
        );
        assert_eq!(board_state_filter(Some("all")).expect("all"), (None, None));
        assert!(board_state_filter(Some("finished")).is_err());
    }

    #[test]
    fn validate_reason_requires_and_caps() {
        assert_eq!(
            validate_reason(Some("  Máy học viên hỏng  "), ReasonRequirement::Required)
                .expect("reason")
                .as_deref(),
            Some("Máy học viên hỏng")
        );
        assert!(
            validate_reason(None, ReasonRequirement::Required).is_err(),
            "required"
        );
        assert!(
            validate_reason(Some("   "), ReasonRequirement::Required).is_err(),
            "blank required"
        );
        assert_eq!(
            validate_reason(None, ReasonRequirement::Optional).expect("optional"),
            None
        );
        assert_eq!(
            validate_reason(Some(" "), ReasonRequirement::Optional).expect("blank"),
            None
        );
        assert!(
            validate_reason(
                Some(&"x".repeat(MAX_REASON_CHARS + 1)),
                ReasonRequirement::Optional,
            )
            .is_err(),
            "reason cap"
        );
    }

    #[test]
    fn alert_level_thresholds() {
        assert_eq!(alert_level(0, 0), "none");
        assert_eq!(alert_level(1, 0), "watch");
        assert_eq!(alert_level(4, 2), "watch");
        assert_eq!(alert_level(5, 0), "alert");
        assert_eq!(alert_level(3, 3), "alert");
    }
}
