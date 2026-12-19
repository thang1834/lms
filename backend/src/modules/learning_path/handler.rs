//! HTTP handlers for personalized learning paths
//! (phase 4, feature 57): staff build one ordered plan
//! per student whose steps reference a course, subject,
//! assignment or quiz of the same center (or a free-form
//! custom step), track progress per step, and read a
//! deterministic next-step recommendation. The summary
//! rolls paths and step progress up for the whole
//! center.
//!
//! Boundary: backend only, no web UI in this slice. No
//! external AI provider is called and no model
//! generates the plan: staff author the steps and the
//! recommendation is a fixed rule (earliest overdue
//! step, else earliest in-progress, else earliest not
//! started). Completing a step submits no assignment,
//! sits no quiz, changes no grade and enrolls the
//! student nowhere.
//!
//! Assumptions pending the owner's word: the path and
//! step status lists and transitions, one live path
//! title per student, one live step per position and
//! per referenced item in a path, mastery score 0-100,
//! TEACHER reading/managing the whole center for now,
//! STUDENT seeing only their own paths and updating
//! only status/mastery/note on their own steps, and
//! PARENT receiving nothing yet.
//!
//! RBAC: `learning-paths:read` goes to `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER`, `CLASS_COORDINATOR` and `TEACHER`
//! (whole center) plus `STUDENT` (own paths only,
//! narrowed in every handler); `learning-paths:manage`
//! is the four staff roles; `learning-paths:progress`
//! adds `STUDENT` for step progress. Every handler
//! additionally requires a matrix role plus a center
//! scope, so a custom role holding a permission alone
//! and a platform-level account reach nothing. A path
//! or step outside the caller's center -- or another
//! student's, for a student caller -- answers
//! `LEARNING_PATH_NOT_FOUND` /
//! `LEARNING_PATH_STEP_NOT_FOUND`, never leaking
//! existence. Audit metadata carries ids, kind and
//! status only -- never titles, goals or notes.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Staff roles that read every path of the center.
const STAFF_READER_ROLES: [&str; 4] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
];
/// Roles that may read at all; `STUDENT` is narrowed to
/// their own paths in the handlers.
const READER_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "STUDENT",
];
/// Roles that manage paths and steps.
const MANAGER_ROLES: [&str; 4] = STAFF_READER_ROLES;
/// Roles that update step progress; `STUDENT` only on
/// their own steps and only status/mastery/note.
const PROGRESS_ROLES: [&str; 5] = READER_ROLES;
/// Path lifecycle states in display order.
const PATH_STATUSES: [&str; 4] = ["draft", "active", "completed", "archived"];
/// Step kinds; all but `custom` reference a row of the
/// same center.
const STEP_KINDS: [&str; 5] = ["course", "subject", "assignment", "quiz", "custom"];
/// Step lifecycle states in display order.
const STEP_STATUSES: [&str; 4] = ["not_started", "in_progress", "completed", "skipped"];

/// A path move is allowed when it stays, activates a
/// draft, completes or pauses an active path, reopens a
/// completed path, or archives anything not yet
/// archived. `archived` is terminal.
fn valid_path_transition(from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    matches!(
        (from, to),
        ("draft" | "completed", "active" | "archived")
            | ("active", "draft" | "completed" | "archived")
    )
}

/// A step move is allowed when it stays, starts,
/// completes or skips an open step, reopens a completed
/// step to `in_progress`, or un-skips a skipped step.
/// A completed step never goes straight back to
/// `not_started` or `skipped`.
fn valid_step_transition(from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    match from {
        "not_started" => matches!(to, "in_progress" | "completed" | "skipped"),
        "in_progress" => matches!(to, "not_started" | "completed" | "skipped"),
        "completed" => to == "in_progress",
        "skipped" => matches!(to, "not_started" | "in_progress"),
        _ => false,
    }
}

/// Progress in basis points (10000 = 100.00%):
/// completed over the steps that count, where skipped
/// steps count for neither side. No countable step
/// reads as 0, never as complete.
fn progress_bp(completed: i64, total: i64, skipped: i64) -> i64 {
    let countable = total - skipped;
    if countable <= 0 {
        0
    } else {
        completed * 10000 / countable
    }
}

/// One step as the recommendation rule sees it.
struct StepSignal {
    position: i64,
    status: String,
    overdue: bool,
}

/// Deterministic next-step rule, no model involved:
/// the earliest overdue open step first
/// (`review_overdue`), else the earliest in-progress
/// step (`continue`), else the earliest not-started
/// step (`start_next`). A path with no steps reads
/// `no_steps`; one whose steps are all completed or
/// skipped reads `path_completed`. Returns the
/// recommendation code and the chosen position.
fn recommend_next(steps: &[StepSignal]) -> (&'static str, Option<i64>) {
    if steps.is_empty() {
        return ("no_steps", None);
    }
    let open = |step: &&StepSignal| matches!(step.status.as_str(), "not_started" | "in_progress");
    let earliest = |predicate: &dyn Fn(&&StepSignal) -> bool| {
        steps
            .iter()
            .filter(predicate)
            .min_by_key(|step| step.position)
            .map(|step| step.position)
    };
    if let Some(position) = earliest(&|step| open(step) && step.overdue) {
        return ("review_overdue", Some(position));
    }
    if let Some(position) = earliest(&|step| step.status == "in_progress") {
        return ("continue", Some(position));
    }
    if let Some(position) = earliest(&|step| step.status == "not_started") {
        return ("start_next", Some(position));
    }
    ("path_completed", None)
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create one learning path for a student; it always
/// starts as `draft`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateLearningPathRequest {
    /// Active STUDENT account of the caller's center.
    pub student_user_id: String,
    /// Optional subject of the same center.
    pub subject_id: Option<String>,
    /// Title, 1-200 characters; one live title per
    /// student.
    pub title: String,
    /// Optional goal, 1-1000 characters.
    pub goal: Option<String>,
    /// Optional target date `YYYY-MM-DD`.
    pub target_date: Option<String>,
    /// Optional staff note, 1-2000 characters.
    pub note: Option<String>,
}

/// Replace one learning path, including its status.
/// The student cannot change; a plan for another
/// student is a new path.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateLearningPathRequest {
    pub subject_id: Option<String>,
    pub title: String,
    pub goal: Option<String>,
    /// `draft`, `active`, `completed` or `archived`;
    /// see the transition rule in the endpoint
    /// description.
    pub status: String,
    pub target_date: Option<String>,
    pub note: Option<String>,
}

/// One personalized learning path with its step counts.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LearningPath {
    pub id: String,
    pub student_user_id: String,
    pub subject_id: Option<String>,
    pub title: String,
    pub goal: Option<String>,
    pub status: String,
    pub target_date: Option<String>,
    pub note: Option<String>,
    pub step_count: i64,
    pub completed_step_count: i64,
    pub skipped_step_count: i64,
    pub overdue_step_count: i64,
    /// Completed share in basis points, skipped steps
    /// excluded from both sides.
    pub progress_bp: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListLearningPathsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional status filter from the closed list.
    pub status: Option<String>,
    /// Optional student filter; a student caller is
    /// always narrowed to themselves.
    pub student_user_id: Option<String>,
    /// Free-text search over the title.
    pub q: Option<String>,
}

/// Add one ordered step to a path.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateLearningPathStepRequest {
    /// Order in the path, 1-1000; defaults to after the
    /// current last step.
    pub position: Option<i64>,
    /// `course`, `subject`, `assignment`, `quiz` or
    /// `custom`.
    pub kind: String,
    /// Referenced course/subject/assignment/quiz of the
    /// same center; required unless `custom`, forbidden
    /// for `custom`.
    pub reference_id: Option<String>,
    /// Title, 1-200 characters.
    pub title: String,
    /// Optional description, 1-2000 characters.
    pub description: Option<String>,
    /// Optional due date `YYYY-MM-DD`.
    pub due_date: Option<String>,
    /// Optional note, 1-2000 characters.
    pub note: Option<String>,
}

/// Replace one step, including its progress. A student
/// caller may change only `status`, `masteryScore` and
/// `note` on their own step; the remaining fields must
/// match the current step.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateLearningPathStepRequest {
    pub position: i64,
    pub kind: String,
    pub reference_id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    /// `not_started`, `in_progress`, `completed` or
    /// `skipped`.
    pub status: String,
    /// Optional whole mastery score, 0-100.
    pub mastery_score: Option<i64>,
    pub due_date: Option<String>,
    pub note: Option<String>,
}

/// One ordered step of a learning path.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LearningPathStep {
    pub id: String,
    pub path_id: String,
    pub position: i64,
    pub kind: String,
    pub reference_id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub status: String,
    pub mastery_score: Option<i64>,
    pub due_date: Option<String>,
    /// Open and past its due date in `Asia/Ho_Chi_Minh`.
    pub overdue: bool,
    pub completed_by: Option<String>,
    pub completed_at: Option<String>,
    pub note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Deterministic next-step recommendation for one path.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LearningPathNextStep {
    pub path_id: String,
    /// `review_overdue`, `continue`, `start_next`,
    /// `no_steps` or `path_completed`.
    pub recommendation: String,
    /// The recommended step; null for `no_steps` and
    /// `path_completed`.
    pub next_step: Option<LearningPathStep>,
    pub step_count: i64,
    pub completed_step_count: i64,
    pub skipped_step_count: i64,
    pub overdue_step_count: i64,
    /// Completed share in basis points, skipped steps
    /// excluded from both sides.
    pub progress_bp: i64,
    pub generated_at: String,
}

/// Count of one path status.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LearningPathStatusCount {
    pub status: String,
    pub count: i64,
}

/// Whole-center learning path roll-up.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LearningPathSummary {
    pub total_paths: i64,
    /// Zero-filled counts for all four statuses.
    pub by_status: Vec<LearningPathStatusCount>,
    /// Students holding at least one live path.
    pub student_count: i64,
    pub step_count: i64,
    pub completed_step_count: i64,
    pub skipped_step_count: i64,
    pub overdue_step_count: i64,
    /// Completed share over all steps in basis points,
    /// skipped steps excluded from both sides.
    pub progress_bp: i64,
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

fn validate_optional_choice(
    message: &'static str,
    raw: Option<String>,
    allowed: &[&str],
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => Ok(Some(validate_choice(message, Some(value), allowed, "")?)),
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
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => Ok(Some(validate_required_text(message, &value, max_chars)?)),
    }
}

fn validate_uuid(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

fn validate_optional_uuid(
    message: &'static str,
    raw: Option<String>,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => Ok(Some(validate_uuid(message, &value)?)),
    }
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

/// Strict calendar date `YYYY-MM-DD`.
fn validate_date(message: &'static str, raw: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let value = raw.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let bytes = value.as_bytes();
    let shape_ok = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..].iter().all(u8::is_ascii_digit);
    if !shape_ok {
        return Err(ApiError::validation(message));
    }
    let year: i64 = value[..4].parse().unwrap_or(0);
    let month: i64 = value[5..7].parse().unwrap_or(0);
    let day: i64 = value[8..].parse().unwrap_or(0);
    if !(2000..=2100).contains(&year)
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
    {
        return Err(ApiError::validation(message));
    }
    Ok(Some(value.to_string()))
}

struct ValidatedPath {
    subject_id: Option<String>,
    title: String,
    goal: Option<String>,
    target_date: Option<String>,
    note: Option<String>,
}

fn validate_path_fields(
    subject_id: Option<String>,
    title: &str,
    goal: Option<String>,
    target_date: Option<String>,
    note: Option<String>,
) -> Result<ValidatedPath, ApiError> {
    Ok(ValidatedPath {
        subject_id: validate_optional_uuid("subjectId must be a UUID.", subject_id)?,
        title: validate_required_text("title must be 1-200 characters.", title, 200)?,
        goal: validate_optional_text("goal must be 1-1000 characters.", goal, 1000)?,
        target_date: validate_date(
            "targetDate must be a calendar date in YYYY-MM-DD format.",
            target_date,
        )?,
        note: validate_optional_text("note must be 1-2000 characters.", note, 2000)?,
    })
}

struct ValidatedStep {
    position: Option<i64>,
    kind: String,
    reference_id: Option<String>,
    title: String,
    description: Option<String>,
    due_date: Option<String>,
    note: Option<String>,
}

/// Kind/reference pairing is part of validation: a
/// referenced kind must name its row, a custom step
/// must not.
fn validate_step_fields(
    position: Option<i64>,
    kind: String,
    reference_id: Option<String>,
    title: &str,
    description: Option<String>,
    due_date: Option<String>,
    note: Option<String>,
) -> Result<ValidatedStep, ApiError> {
    if let Some(position) = position {
        if !(1..=1000).contains(&position) {
            return Err(ApiError::validation("position must be between 1 and 1000."));
        }
    }
    let kind = validate_choice(
        "kind must be course, subject, assignment, quiz or custom.",
        Some(kind),
        &STEP_KINDS,
        "custom",
    )?;
    let reference_id = validate_optional_uuid("referenceId must be a UUID.", reference_id)?;
    match (kind.as_str(), &reference_id) {
        ("custom", Some(_)) => {
            return Err(ApiError::validation(
                "referenceId must be omitted for a custom step.",
            ));
        }
        (_, None) if kind != "custom" => {
            return Err(ApiError::validation(
                "referenceId is required unless kind is custom.",
            ));
        }
        _ => {}
    }
    Ok(ValidatedStep {
        position,
        kind,
        reference_id,
        title: validate_required_text("title must be 1-200 characters.", title, 200)?,
        description: validate_optional_text(
            "description must be 1-2000 characters.",
            description,
            2000,
        )?,
        due_date: validate_date(
            "dueDate must be a calendar date in YYYY-MM-DD format.",
            due_date,
        )?,
        note: validate_optional_text("note must be 1-2000 characters.", note, 2000)?,
    })
}

fn validate_mastery_score(raw: Option<i64>) -> Result<Option<i64>, ApiError> {
    match raw {
        Some(score) if !(0..=100).contains(&score) => Err(ApiError::validation(
            "masteryScore must be between 0 and 100.",
        )),
        other => Ok(other),
    }
}

/// Zero-fills the status counts so the board renders
/// the same shape whether or not a status has paths.
fn zero_fill_statuses(rows: &[(String, i64)]) -> Vec<LearningPathStatusCount> {
    PATH_STATUSES
        .iter()
        .map(|status| LearningPathStatusCount {
            status: (*status).to_string(),
            count: rows
                .iter()
                .find(|(name, _)| name == status)
                .map_or(0, |(_, count)| *count),
        })
        .collect()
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

fn path_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "LEARNING_PATH_NOT_FOUND",
        "Learning path not found.",
    )
}

fn step_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "LEARNING_PATH_STEP_NOT_FOUND",
        "Learning path step not found.",
    )
}

fn student_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "STUDENT_NOT_FOUND",
        "Student not found.",
    )
}

fn path_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "LEARNING_PATH_EXISTS",
        "This student already has a live learning path with this title.",
    )
}

fn step_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "LEARNING_PATH_STEP_EXISTS",
        "This path already has a live step at this position or for this item.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "LEARNING_PATH_INVALID_TRANSITION",
        "This learning path or step cannot move to that status.",
    )
}

fn reference_not_found() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "LEARNING_PATH_REFERENCE_NOT_FOUND",
        "The referenced course, subject, assignment or quiz was not found in this center.",
    )
}

/// Maps a live unique-index race to the same 409 the
/// pre-check returns.
fn map_unique_error(error: sqlx::Error, conflict: fn() -> ApiError) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => conflict(),
        other => ApiError::from(other),
    }
}

struct Caller {
    authorized: Authorized,
    center_id: String,
    roles: Vec<String>,
}

impl Caller {
    fn has_role(&self, allowed: &[&str]) -> bool {
        self.roles
            .iter()
            .any(|role| allowed.contains(&role.as_str()))
    }

    /// Staff read the whole center; a student-only
    /// caller is narrowed to their own paths.
    fn own_student_filter(&self) -> Option<String> {
        if self.has_role(&STAFF_READER_ROLES) {
            None
        } else {
            Some(self.authorized.user_id().to_string())
        }
    }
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
    let caller = Caller {
        authorized,
        center_id,
        roles,
    };
    if !caller.has_role(allowed_roles) {
        return Err(permission_denied());
    }
    Ok(caller)
}

/// Audit row inside the caller's transaction. Metadata
/// carries ids, kind and status only -- never titles,
/// goals or notes.
async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    action: &str,
    entity: &str,
    entity_id: &str,
    metadata: serde_json::Value,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::jsonb)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The student must be an active STUDENT account of
/// the caller's center; a missing or other-center
/// account answers `STUDENT_NOT_FOUND`, a same-center
/// account that is not an active student a validation
/// error.
async fn ensure_student(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    student_user_id: &str,
) -> Result<(), ApiError> {
    let row = sqlx::query(
        "SELECT u.status, EXISTS( \
             SELECT 1 FROM user_roles ur \
             JOIN roles r ON r.id = ur.role_id \
             WHERE ur.user_id = u.id AND r.code = 'STUDENT') AS is_student \
         FROM users u \
         WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
         FOR SHARE OF u",
    )
    .bind(student_user_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Err(student_not_found());
    };
    let status: String = row.try_get("status")?;
    let is_student: bool = row.try_get("is_student")?;
    if status != "active" || !is_student {
        return Err(ApiError::validation(
            "studentUserId must be an active student of this center.",
        ));
    }
    Ok(())
}

/// The referenced row must exist live in the caller's
/// center. The table name comes from the closed kind
/// list, never from the request.
async fn ensure_reference(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    kind: &str,
    reference_id: &str,
) -> Result<(), ApiError> {
    let table = match kind {
        "course" => "courses",
        "subject" => "subjects",
        "assignment" => "assignments",
        "quiz" => "quizzes",
        _ => return Err(reference_not_found()),
    };
    let exists = sqlx::query_scalar::<_, bool>(sqlx::AssertSqlSafe(format!(
        "SELECT EXISTS(SELECT 1 FROM {table} \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL)"
    )))
    .bind(reference_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    if exists {
        Ok(())
    } else {
        Err(reference_not_found())
    }
}

const PATH_SELECT: &str = "SELECT p.id::text AS id, \
    p.student_user_id::text AS student_user_id, \
    p.subject_id::text AS subject_id, \
    p.title, p.goal, p.status, \
    p.target_date::text AS target_date, p.note, \
    (SELECT count(*) FROM learning_path_steps s \
      WHERE s.path_id = p.id AND s.deleted_at IS NULL) \
        AS step_count, \
    (SELECT count(*) FROM learning_path_steps s \
      WHERE s.path_id = p.id AND s.deleted_at IS NULL \
        AND s.status = 'completed') AS completed_step_count, \
    (SELECT count(*) FROM learning_path_steps s \
      WHERE s.path_id = p.id AND s.deleted_at IS NULL \
        AND s.status = 'skipped') AS skipped_step_count, \
    (SELECT count(*) FROM learning_path_steps s \
      WHERE s.path_id = p.id AND s.deleted_at IS NULL \
        AND s.status IN ('not_started', 'in_progress') \
        AND s.due_date IS NOT NULL \
        AND s.due_date < (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date) \
        AS overdue_step_count, \
    p.created_at::text AS created_at, \
    p.updated_at::text AS updated_at \
    FROM learning_paths p";

fn path_from_row(row: &sqlx::postgres::PgRow) -> Result<LearningPath, ApiError> {
    let step_count: i64 = row.try_get("step_count")?;
    let completed: i64 = row.try_get("completed_step_count")?;
    let skipped: i64 = row.try_get("skipped_step_count")?;
    Ok(LearningPath {
        id: row.try_get("id")?,
        student_user_id: row.try_get("student_user_id")?,
        subject_id: row.try_get("subject_id")?,
        title: row.try_get("title")?,
        goal: row.try_get("goal")?,
        status: row.try_get("status")?,
        target_date: row.try_get("target_date")?,
        note: row.try_get("note")?,
        step_count,
        completed_step_count: completed,
        skipped_step_count: skipped,
        overdue_step_count: row.try_get("overdue_step_count")?,
        progress_bp: progress_bp(completed, step_count, skipped),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Fetches one path visible to the caller: staff see
/// the whole center, a student only their own.
async fn fetch_path(
    pool: &sqlx::PgPool,
    caller: &Caller,
    path_id: &str,
) -> Result<LearningPath, ApiError> {
    let own = caller.own_student_filter();
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{PATH_SELECT} WHERE p.id = $1::uuid \
           AND p.center_id = $2::uuid AND p.deleted_at IS NULL \
           AND ($3::uuid IS NULL OR p.student_user_id = $3::uuid)"
    )))
    .bind(path_id)
    .bind(&caller.center_id)
    .bind(own.as_deref())
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => path_from_row(&row),
        None => Err(path_not_found()),
    }
}

const STEP_SELECT: &str = "SELECT s.id::text AS id, \
    s.path_id::text AS path_id, s.position, s.kind, \
    s.reference_id::text AS reference_id, \
    s.title, s.description, s.status, s.mastery_score, \
    s.due_date::text AS due_date, \
    (s.status IN ('not_started', 'in_progress') \
      AND s.due_date IS NOT NULL \
      AND s.due_date < (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date) \
        AS overdue, \
    s.completed_by::text AS completed_by, \
    s.completed_at::text AS completed_at, s.note, \
    s.created_at::text AS created_at, \
    s.updated_at::text AS updated_at \
    FROM learning_path_steps s";

fn step_from_row(row: &sqlx::postgres::PgRow) -> Result<LearningPathStep, ApiError> {
    Ok(LearningPathStep {
        id: row.try_get("id")?,
        path_id: row.try_get("path_id")?,
        position: i64::from(row.try_get::<i32, _>("position")?),
        kind: row.try_get("kind")?,
        reference_id: row.try_get("reference_id")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        status: row.try_get("status")?,
        mastery_score: row
            .try_get::<Option<i32>, _>("mastery_score")?
            .map(i64::from),
        due_date: row.try_get("due_date")?,
        overdue: row.try_get("overdue")?,
        completed_by: row.try_get("completed_by")?,
        completed_at: row.try_get("completed_at")?,
        note: row.try_get("note")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_steps(
    pool: &sqlx::PgPool,
    center_id: &str,
    path_id: &str,
) -> Result<Vec<LearningPathStep>, ApiError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{STEP_SELECT} WHERE s.path_id = $1::uuid \
           AND s.center_id = $2::uuid AND s.deleted_at IS NULL \
         ORDER BY s.position ASC, s.id ASC"
    )))
    .bind(path_id)
    .bind(center_id)
    .fetch_all(pool)
    .await?;
    rows.iter().map(step_from_row).collect()
}

async fn fetch_step(
    pool: &sqlx::PgPool,
    center_id: &str,
    step_id: &str,
) -> Result<LearningPathStep, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{STEP_SELECT} WHERE s.id = $1::uuid \
           AND s.center_id = $2::uuid AND s.deleted_at IS NULL"
    )))
    .bind(step_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => step_from_row(&row),
        None => Err(step_not_found()),
    }
}

// ---------------------------------------------------------------------
// Endpoints: paths
// ---------------------------------------------------------------------

/// `POST /api/v1/learning-paths` — staff open one
/// draft path for a student.
#[utoipa::path(
    post,
    path = "/api/v1/learning-paths",
    tag = "learning-paths",
    description = "Create one personalized learning path (phase 4, feature 57) for an active STUDENT of the caller's center, starting as draft: title 1-200 characters (one live title per student, a duplicate answers 409 LEARNING_PATH_EXISTS), optional subject of the same center, goal, targetDate and note. A missing or other-center student answers 404 STUDENT_NOT_FOUND; a subject outside the center answers 422 LEARNING_PATH_REFERENCE_NOT_FOUND. No AI provider generates the plan and no enrollment is created. Requires permission learning-paths:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER).",
    request_body = CreateLearningPathRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created; the learning path", body = Envelope<LearningPath>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_learning_path(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateLearningPathRequest>,
) -> Result<(StatusCode, Json<Envelope<LearningPath>>), ApiError> {
    let caller = authorize(&state, &headers, "learning-paths:manage", &MANAGER_ROLES).await?;
    let student_user_id = validate_uuid("studentUserId must be a UUID.", &request.student_user_id)?;
    let path = validate_path_fields(
        request.subject_id,
        &request.title,
        request.goal,
        request.target_date,
        request.note,
    )?;

    let mut tx = state.pool.begin().await?;
    ensure_student(&mut tx, &caller.center_id, &student_user_id).await?;
    if let Some(subject_id) = &path.subject_id {
        ensure_reference(&mut tx, &caller.center_id, "subject", subject_id).await?;
    }
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO learning_paths \
             (center_id, student_user_id, subject_id, title, \
              goal, status, target_date, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, 'draft', \
                 $6::date, $7, $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&student_user_id)
    .bind(path.subject_id.as_deref())
    .bind(&path.title)
    .bind(path.goal.as_deref())
    .bind(path.target_date.as_deref())
    .bind(path.note.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| map_unique_error(error, path_exists))?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "learning_path.created",
        "learning_path",
        &id,
        serde_json::json!({ "studentUserId": student_user_id, "status": "draft" }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_path(&state.pool, &caller, &id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/learning-paths` — paths visible to the
/// caller, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/learning-paths",
    tag = "learning-paths",
    description = "List personalized learning paths (phase 4, feature 57), newest first, paginated page/perPage (default 20, max 100), with optional status and studentUserId filters and a free-text q search over the title. Staff see the whole center; a STUDENT caller is always narrowed to their own paths. Each row carries step counts, overdue count and progress in basis points (skipped steps excluded). Requires permission learning-paths:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/STUDENT).",
    params(ListLearningPathsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of learning paths with pagination meta", body = Envelope<Vec<LearningPath>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_learning_paths(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListLearningPathsQuery>,
) -> Result<Json<Envelope<Vec<LearningPath>>>, ApiError> {
    let caller = authorize(&state, &headers, "learning-paths:read", &READER_ROLES).await?;
    let status_filter = validate_optional_choice(
        "status must be draft, active, completed or archived.",
        query.status,
        &PATH_STATUSES,
    )?;
    let student_filter = match caller.own_student_filter() {
        // A student caller can never widen past themselves.
        Some(own) => Some(own),
        None => validate_optional_uuid("studentUserId must be a UUID.", query.student_user_id)?,
    };
    let search = validate_optional_text("q must be at most 200 characters.", query.q, 200)?
        .map(|text| format!("%{}%", text.to_lowercase()));
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM learning_paths p \
         WHERE p.center_id = $1::uuid AND p.deleted_at IS NULL \
           AND ($2::text IS NULL OR p.status = $2) \
           AND ($3::uuid IS NULL OR p.student_user_id = $3::uuid) \
           AND ($4::text IS NULL OR lower(p.title) LIKE $4)",
    )
    .bind(&caller.center_id)
    .bind(status_filter.as_deref())
    .bind(student_filter.as_deref())
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{PATH_SELECT} \
         WHERE p.center_id = $1::uuid AND p.deleted_at IS NULL \
           AND ($2::text IS NULL OR p.status = $2) \
           AND ($3::uuid IS NULL OR p.student_user_id = $3::uuid) \
           AND ($4::text IS NULL OR lower(p.title) LIKE $4) \
         ORDER BY p.created_at DESC, p.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&caller.center_id)
    .bind(status_filter.as_deref())
    .bind(student_filter.as_deref())
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let paths = rows
        .iter()
        .map(path_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(paths, page_meta(page, per_page, total)))
}

/// `GET /api/v1/learning-paths/{id}` — one path.
#[utoipa::path(
    get,
    path = "/api/v1/learning-paths/{id}",
    tag = "learning-paths",
    description = "Read one personalized learning path (phase 4, feature 57) with its step counts and progress. A path of another center, or another student's path for a STUDENT caller, answers 404 LEARNING_PATH_NOT_FOUND. Requires permission learning-paths:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/STUDENT).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The learning path", body = Envelope<LearningPath>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_learning_path(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<LearningPath>>, ApiError> {
    let caller = authorize(&state, &headers, "learning-paths:read", &READER_ROLES).await?;
    let path_id = validate_uuid("learning path id must be a UUID.", &id)?;
    let path = fetch_path(&state.pool, &caller, &path_id).await?;
    Ok(Envelope::ok(path))
}

/// `PUT /api/v1/learning-paths/{id}` — replace one path
/// and move its status.
#[utoipa::path(
    put,
    path = "/api/v1/learning-paths/{id}",
    tag = "learning-paths",
    description = "Replace one personalized learning path (phase 4, feature 57) and move its status: draft activates or archives, active completes, pauses back to draft or archives, completed reopens to active or archives, and archived is terminal -- any other move answers 422 LEARNING_PATH_INVALID_TRANSITION. The student cannot change. Renaming onto the student's other live path answers 409 LEARNING_PATH_EXISTS; a subject outside the center answers 422 LEARNING_PATH_REFERENCE_NOT_FOUND; another center's path answers 404 LEARNING_PATH_NOT_FOUND. Requires permission learning-paths:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER).",
    request_body = UpdateLearningPathRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated; the learning path", body = Envelope<LearningPath>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_learning_path(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<UpdateLearningPathRequest>,
) -> Result<Json<Envelope<LearningPath>>, ApiError> {
    let caller = authorize(&state, &headers, "learning-paths:manage", &MANAGER_ROLES).await?;
    let path_id = validate_uuid("learning path id must be a UUID.", &id)?;
    let next_status = validate_choice(
        "status must be draft, active, completed or archived.",
        Some(request.status),
        &PATH_STATUSES,
        "draft",
    )?;
    let path = validate_path_fields(
        request.subject_id,
        &request.title,
        request.goal,
        request.target_date,
        request.note,
    )?;
    let current = fetch_path(&state.pool, &caller, &path_id).await?;
    if !valid_path_transition(&current.status, &next_status) {
        return Err(invalid_transition());
    }

    let mut tx = state.pool.begin().await?;
    if let Some(subject_id) = &path.subject_id {
        ensure_reference(&mut tx, &caller.center_id, "subject", subject_id).await?;
    }
    // Lock the row and re-check the status inside the
    // transaction so two staff cannot race a move.
    let locked_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM learning_paths \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&path_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked_status) = locked_status else {
        return Err(path_not_found());
    };
    if !valid_path_transition(&locked_status, &next_status) {
        return Err(invalid_transition());
    }
    sqlx::query(
        "UPDATE learning_paths \
         SET subject_id = $3::uuid, title = $4, goal = $5, \
             status = $6, target_date = $7::date, note = $8, \
             updated_by = $9::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&path_id)
    .bind(&caller.center_id)
    .bind(path.subject_id.as_deref())
    .bind(&path.title)
    .bind(path.goal.as_deref())
    .bind(&next_status)
    .bind(path.target_date.as_deref())
    .bind(path.note.as_deref())
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await
    .map_err(|error| map_unique_error(error, path_exists))?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "learning_path.updated",
        "learning_path",
        &path_id,
        serde_json::json!({ "fromStatus": locked_status, "toStatus": next_status }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_path(&state.pool, &caller, &path_id).await?;
    Ok(Envelope::ok(updated))
}

// ---------------------------------------------------------------------
// Endpoints: steps
// ---------------------------------------------------------------------

/// `POST /api/v1/learning-paths/{id}/steps` — append
/// or place one ordered step.
#[utoipa::path(
    post,
    path = "/api/v1/learning-paths/{id}/steps",
    tag = "learning-paths",
    description = "Add one ordered step to a learning path (phase 4, feature 57): kind course/subject/assignment/quiz referencing a live row of the same center (referenceId required, an item outside the center answers 422 LEARNING_PATH_REFERENCE_NOT_FOUND), or custom with no referenceId; position 1-1000 defaults to after the current last step. A live step already at that position or for that item answers 409 LEARNING_PATH_STEP_EXISTS; an archived path accepts no new step (422 LEARNING_PATH_INVALID_TRANSITION); another center's path answers 404 LEARNING_PATH_NOT_FOUND. Requires permission learning-paths:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER).",
    request_body = CreateLearningPathStepRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created; the step", body = Envelope<LearningPathStep>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_learning_path_step(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<CreateLearningPathStepRequest>,
) -> Result<(StatusCode, Json<Envelope<LearningPathStep>>), ApiError> {
    let caller = authorize(&state, &headers, "learning-paths:manage", &MANAGER_ROLES).await?;
    let path_id = validate_uuid("learning path id must be a UUID.", &id)?;
    let step = validate_step_fields(
        request.position,
        request.kind,
        request.reference_id,
        &request.title,
        request.description,
        request.due_date,
        request.note,
    )?;
    let path = fetch_path(&state.pool, &caller, &path_id).await?;
    if path.status == "archived" {
        return Err(invalid_transition());
    }

    let mut tx = state.pool.begin().await?;
    // Lock the path so the default position and the
    // archived check cannot race another writer.
    let locked_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM learning_paths \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&path_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked_status) = locked_status else {
        return Err(path_not_found());
    };
    if locked_status == "archived" {
        return Err(invalid_transition());
    }
    if let Some(reference_id) = &step.reference_id {
        ensure_reference(&mut tx, &caller.center_id, &step.kind, reference_id).await?;
    }
    let position = match step.position {
        Some(position) => position,
        None => {
            sqlx::query_scalar::<_, i64>(
                "SELECT COALESCE(max(position), 0)::bigint + 1 \
                 FROM learning_path_steps \
                 WHERE path_id = $1::uuid AND deleted_at IS NULL",
            )
            .bind(&path_id)
            .fetch_one(&mut *tx)
            .await?
        }
    };
    if position > 1000 {
        return Err(ApiError::validation("position must be between 1 and 1000."));
    }
    let step_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO learning_path_steps \
             (center_id, path_id, position, kind, reference_id, \
              title, description, status, due_date, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5::uuid, $6, $7, \
                 'not_started', $8::date, $9, $10::uuid, $10::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&path_id)
    .bind(i32::try_from(position).unwrap_or(1000))
    .bind(&step.kind)
    .bind(step.reference_id.as_deref())
    .bind(&step.title)
    .bind(step.description.as_deref())
    .bind(step.due_date.as_deref())
    .bind(step.note.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| map_unique_error(error, step_exists))?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "learning_path.step_created",
        "learning_path_step",
        &step_id,
        serde_json::json!({ "pathId": path_id, "kind": step.kind, "position": position }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_step(&state.pool, &caller.center_id, &step_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/learning-paths/{id}/steps` — the
/// ordered steps of one path.
#[utoipa::path(
    get,
    path = "/api/v1/learning-paths/{id}/steps",
    tag = "learning-paths",
    description = "List the steps of one learning path (phase 4, feature 57) in position order, each with its status, mastery score and overdue flag derived in Asia/Ho_Chi_Minh. A path of another center, or another student's path for a STUDENT caller, answers 404 LEARNING_PATH_NOT_FOUND. Requires permission learning-paths:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/STUDENT).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The ordered steps", body = Envelope<Vec<LearningPathStep>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_learning_path_steps(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<Vec<LearningPathStep>>>, ApiError> {
    let caller = authorize(&state, &headers, "learning-paths:read", &READER_ROLES).await?;
    let path_id = validate_uuid("learning path id must be a UUID.", &id)?;
    fetch_path(&state.pool, &caller, &path_id).await?;
    let steps = fetch_steps(&state.pool, &caller.center_id, &path_id).await?;
    Ok(Envelope::ok(steps))
}

/// `PUT /api/v1/learning-paths/steps/{id}` — replace
/// one step, including its progress.
#[utoipa::path(
    put,
    path = "/api/v1/learning-paths/steps/{id}",
    tag = "learning-paths",
    description = "Replace one learning path step (phase 4, feature 57) and move its progress: not_started/in_progress may complete or skip, a completed step reopens only to in_progress (completing stamps who/when, reopening clears the stamp), a skipped step un-skips to not_started/in_progress -- any other move answers 422 LEARNING_PATH_INVALID_TRANSITION. Staff may also move/re-reference the step (a live step at that position or for that item answers 409 LEARNING_PATH_STEP_EXISTS; a reference outside the center answers 422 LEARNING_PATH_REFERENCE_NOT_FOUND); a STUDENT caller may change only status, masteryScore and note on their own step, and another student's step answers 404 LEARNING_PATH_STEP_NOT_FOUND. Completing a step submits no assignment, sits no quiz and changes no grade. Requires permission learning-paths:progress (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/STUDENT).",
    request_body = UpdateLearningPathStepRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated; the step", body = Envelope<LearningPathStep>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_learning_path_step(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<UpdateLearningPathStepRequest>,
) -> Result<Json<Envelope<LearningPathStep>>, ApiError> {
    let caller = authorize(&state, &headers, "learning-paths:progress", &PROGRESS_ROLES).await?;
    let step_id = validate_uuid("learning path step id must be a UUID.", &id)?;
    let next_status = validate_choice(
        "status must be not_started, in_progress, completed or skipped.",
        Some(request.status),
        &STEP_STATUSES,
        "not_started",
    )?;
    let mastery_score = validate_mastery_score(request.mastery_score)?;
    let step = validate_step_fields(
        Some(request.position),
        request.kind,
        request.reference_id,
        &request.title,
        request.description,
        request.due_date,
        request.note,
    )?;
    let current = fetch_step(&state.pool, &caller.center_id, &step_id).await?;
    // Visibility: staff see the whole center, a student
    // only steps of their own paths.
    let path = fetch_path(&state.pool, &caller, &current.path_id)
        .await
        .map_err(|_| step_not_found())?;
    if path.status == "archived" {
        return Err(invalid_transition());
    }
    if !caller.has_role(&MANAGER_ROLES) {
        // A student updates progress only: every
        // structural field must match the current step.
        let structural_change = step.position != Some(current.position)
            || step.kind != current.kind
            || step.reference_id != current.reference_id
            || step.title != current.title
            || step.description != current.description
            || step.due_date != current.due_date;
        if structural_change {
            return Err(permission_denied());
        }
    }
    if !valid_step_transition(&current.status, &next_status) {
        return Err(invalid_transition());
    }

    let mut tx = state.pool.begin().await?;
    if let Some(reference_id) = &step.reference_id {
        ensure_reference(&mut tx, &caller.center_id, &step.kind, reference_id).await?;
    }
    // Lock the step and re-check its status inside the
    // transaction so progress cannot race.
    let locked_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM learning_path_steps \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&step_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked_status) = locked_status else {
        return Err(step_not_found());
    };
    if !valid_step_transition(&locked_status, &next_status) {
        return Err(invalid_transition());
    }
    sqlx::query(
        "UPDATE learning_path_steps \
         SET position = $3, kind = $4, reference_id = $5::uuid, \
             title = $6, description = $7, status = $8, \
             mastery_score = $9, due_date = $10::date, note = $11, \
             completed_by = CASE WHEN $8 = 'completed' \
                 THEN $12::uuid ELSE NULL END, \
             completed_at = CASE WHEN $8 = 'completed' \
                 THEN COALESCE(completed_at, now()) ELSE NULL END, \
             updated_by = $12::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&step_id)
    .bind(&caller.center_id)
    .bind(i32::try_from(step.position.unwrap_or(current.position)).unwrap_or(1000))
    .bind(&step.kind)
    .bind(step.reference_id.as_deref())
    .bind(&step.title)
    .bind(step.description.as_deref())
    .bind(&next_status)
    .bind(mastery_score.map(|score| i32::try_from(score).unwrap_or(0)))
    .bind(step.due_date.as_deref())
    .bind(step.note.as_deref())
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await
    .map_err(|error| map_unique_error(error, step_exists))?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "learning_path.step_updated",
        "learning_path_step",
        &step_id,
        serde_json::json!({
            "pathId": current.path_id,
            "fromStatus": locked_status,
            "toStatus": next_status,
        }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_step(&state.pool, &caller.center_id, &step_id).await?;
    Ok(Envelope::ok(updated))
}

// ---------------------------------------------------------------------
// Endpoints: recommendation and summary
// ---------------------------------------------------------------------

/// `GET /api/v1/learning-paths/{id}/next` — the
/// deterministic next-step recommendation.
#[utoipa::path(
    get,
    path = "/api/v1/learning-paths/{id}/next",
    tag = "learning-paths",
    description = "Deterministic next-step recommendation for one learning path (phase 4, feature 57), no AI provider involved: review_overdue picks the earliest overdue open step, else continue the earliest in-progress step, else start_next the earliest not-started step; a path with no steps reads no_steps and one with only completed/skipped steps path_completed, both with a null nextStep. Carries the step counts and progress in basis points (skipped steps excluded). A path of another center, or another student's path for a STUDENT caller, answers 404 LEARNING_PATH_NOT_FOUND. Requires permission learning-paths:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/STUDENT).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The recommendation", body = Envelope<LearningPathNextStep>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn learning_path_next_step(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<LearningPathNextStep>>, ApiError> {
    let caller = authorize(&state, &headers, "learning-paths:read", &READER_ROLES).await?;
    let path_id = validate_uuid("learning path id must be a UUID.", &id)?;
    let path = fetch_path(&state.pool, &caller, &path_id).await?;
    let steps = fetch_steps(&state.pool, &caller.center_id, &path_id).await?;
    let signals: Vec<StepSignal> = steps
        .iter()
        .map(|step| StepSignal {
            position: step.position,
            status: step.status.clone(),
            overdue: step.overdue,
        })
        .collect();
    let (recommendation, position) = recommend_next(&signals);
    let next_step =
        position.and_then(|chosen| steps.into_iter().find(|step| step.position == chosen));
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(LearningPathNextStep {
        path_id: path.id,
        recommendation: recommendation.to_string(),
        next_step,
        step_count: path.step_count,
        completed_step_count: path.completed_step_count,
        skipped_step_count: path.skipped_step_count,
        overdue_step_count: path.overdue_step_count,
        progress_bp: path.progress_bp,
        generated_at,
    }))
}

/// `GET /api/v1/learning-paths/summary` — the
/// whole-center roll-up for staff.
#[utoipa::path(
    get,
    path = "/api/v1/learning-paths/summary",
    tag = "learning-paths",
    description = "Whole-center learning path roll-up (phase 4, feature 57): zero-filled counts for all four path statuses, students holding a live path, step totals with completed/skipped/overdue counts and overall progress in basis points (skipped steps excluded). Staff only; a STUDENT caller reads their own paths instead. Requires permission learning-paths:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The summary", body = Envelope<LearningPathSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn learning_path_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<LearningPathSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "learning-paths:read", &STAFF_READER_ROLES).await?;
    let status_rows = sqlx::query(
        "SELECT status, count(*) AS count FROM learning_paths \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
         GROUP BY status",
    )
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?;
    let mut by_status: Vec<(String, i64)> = Vec::new();
    let mut total_paths: i64 = 0;
    for row in &status_rows {
        let count: i64 = row.try_get("count")?;
        total_paths += count;
        by_status.push((row.try_get("status")?, count));
    }
    let student_count = sqlx::query_scalar::<_, i64>(
        "SELECT count(DISTINCT student_user_id) FROM learning_paths \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    let step_row = sqlx::query(
        "SELECT count(*) AS step_count, \
            count(*) FILTER (WHERE s.status = 'completed') \
                AS completed_step_count, \
            count(*) FILTER (WHERE s.status = 'skipped') \
                AS skipped_step_count, \
            count(*) FILTER ( \
                WHERE s.status IN ('not_started', 'in_progress') \
                  AND s.due_date IS NOT NULL \
                  AND s.due_date \
                      < (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date) \
                AS overdue_step_count \
         FROM learning_path_steps s \
         JOIN learning_paths p ON p.id = s.path_id \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND p.deleted_at IS NULL",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    let step_count: i64 = step_row.try_get("step_count")?;
    let completed: i64 = step_row.try_get("completed_step_count")?;
    let skipped: i64 = step_row.try_get("skipped_step_count")?;
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(LearningPathSummary {
        total_paths,
        by_status: zero_fill_statuses(&by_status),
        student_count,
        step_count,
        completed_step_count: completed,
        skipped_step_count: skipped,
        overdue_step_count: step_row.try_get("overdue_step_count")?,
        progress_bp: progress_bp(completed, step_count, skipped),
        generated_at,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal(position: i64, status: &str) -> StepSignal {
        StepSignal {
            position,
            status: status.to_string(),
            overdue: false,
        }
    }

    fn overdue_signal(position: i64, status: &str) -> StepSignal {
        StepSignal {
            overdue: true,
            ..signal(position, status)
        }
    }

    #[test]
    fn path_moves_follow_the_lifecycle() {
        assert!(valid_path_transition("draft", "active"));
        assert!(valid_path_transition("active", "completed"));
        assert!(valid_path_transition("active", "draft"));
        assert!(valid_path_transition("completed", "active"));
        assert!(valid_path_transition("draft", "archived"));
        assert!(valid_path_transition("active", "active"));
        assert!(!valid_path_transition("draft", "completed"));
        assert!(!valid_path_transition("completed", "draft"));
        assert!(!valid_path_transition("archived", "active"));
        assert!(!valid_path_transition("archived", "draft"));
    }

    #[test]
    fn step_moves_reopen_only_through_in_progress() {
        assert!(valid_step_transition("not_started", "in_progress"));
        assert!(valid_step_transition("not_started", "completed"));
        assert!(valid_step_transition("in_progress", "skipped"));
        assert!(valid_step_transition("completed", "in_progress"));
        assert!(valid_step_transition("skipped", "not_started"));
        assert!(!valid_step_transition("completed", "not_started"));
        assert!(!valid_step_transition("completed", "skipped"));
        assert!(!valid_step_transition("skipped", "completed"));
    }

    #[test]
    fn progress_excludes_skipped_steps() {
        assert_eq!(progress_bp(0, 0, 0), 0);
        assert_eq!(progress_bp(1, 4, 0), 2500);
        assert_eq!(progress_bp(1, 4, 2), 5000);
        assert_eq!(progress_bp(2, 2, 0), 10000);
        assert_eq!(progress_bp(0, 3, 3), 0);
    }

    #[test]
    fn recommendation_is_deterministic() {
        assert_eq!(recommend_next(&[]), ("no_steps", None));
        let done = [signal(1, "completed"), signal(2, "skipped")];
        assert_eq!(recommend_next(&done), ("path_completed", None));
        let fresh = [signal(2, "not_started"), signal(1, "not_started")];
        assert_eq!(recommend_next(&fresh), ("start_next", Some(1)));
        let working = [signal(1, "not_started"), signal(2, "in_progress")];
        assert_eq!(recommend_next(&working), ("continue", Some(2)));
        let late = [
            signal(1, "in_progress"),
            overdue_signal(3, "not_started"),
            overdue_signal(2, "not_started"),
        ];
        assert_eq!(recommend_next(&late), ("review_overdue", Some(2)));
        // A completed step past its due date is not overdue
        // work and never wins the recommendation.
        let settled = [overdue_signal(1, "completed"), signal(2, "not_started")];
        assert_eq!(recommend_next(&settled), ("start_next", Some(2)));
    }

    #[test]
    fn step_kind_and_reference_must_pair() {
        let custom = validate_step_fields(
            None,
            "custom".to_string(),
            None,
            "Read chapter 1",
            None,
            None,
            None,
        );
        assert!(custom.is_ok());
        let custom_with_reference = validate_step_fields(
            None,
            "custom".to_string(),
            Some("00000000-0000-4000-8000-000000000001".to_string()),
            "Read chapter 1",
            None,
            None,
            None,
        );
        assert!(custom_with_reference.is_err());
        let quiz_without_reference = validate_step_fields(
            Some(1),
            "quiz".to_string(),
            None,
            "Unit quiz",
            None,
            None,
            None,
        );
        assert!(quiz_without_reference.is_err());
        let bad_position = validate_step_fields(
            Some(0),
            "custom".to_string(),
            None,
            "Read chapter 1",
            None,
            None,
            None,
        );
        assert!(bad_position.is_err());
    }

    #[test]
    fn dates_and_mastery_scores_are_bounded() {
        assert!(validate_date("d", Some("2026-02-29".to_string())).is_err());
        assert!(validate_date("d", Some("2028-02-29".to_string())).is_ok());
        assert!(validate_date("d", Some("19/12/2026".to_string())).is_err());
        assert_eq!(validate_mastery_score(Some(100)).unwrap(), Some(100));
        assert!(validate_mastery_score(Some(101)).is_err());
        assert!(validate_mastery_score(Some(-1)).is_err());
    }

    #[test]
    fn status_counts_zero_fill() {
        let filled = zero_fill_statuses(&[("active".to_string(), 3)]);
        assert_eq!(filled.len(), 4);
        assert_eq!(filled[0].count, 0);
        assert_eq!(filled[1].count, 3);
    }
}
