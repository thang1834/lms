//! HTTP handlers for teacher recruitment and training
//! (phase 9, feature 56, issue #35): managers keep a
//! candidate pipeline per center, record scored
//! interview/demo/document evaluations, and build an
//! onboarding training plan once a candidate is hired.
//! The summary rolls the pipeline, evaluation scores and
//! training progress up for the whole center.
//!
//! Boundary: backend only, no web UI in this slice.
//! Marking a candidate `hired` creates no user account,
//! assigns no class, sets no pay and sends no message;
//! account creation stays in the admin user flow and
//! payroll in its own module. No CV file or identity
//! document is stored, and no external job board is
//! called.
//!
//! Assumptions pending the owner's word: the stage list
//! with forward-only moves (rejected/withdrawn may
//! reopen to `applied`, `hired` is terminal), one live
//! candidate per email per center, evaluation score
//! 0-100, training items only for hired candidates, and
//! the role grants below.
//!
//! RBAC: `teacher-recruitment:read` goes to
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR` (whole center);
//! `teacher-recruitment:manage` is `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER` only, because candidate contact
//! details are hiring data. Every handler additionally
//! requires a matrix role plus a center scope, so a
//! custom role holding a permission alone and a
//! platform-level account reach nothing. A candidate or
//! training item outside the caller's center answers
//! `TEACHER_CANDIDATE_NOT_FOUND` /
//! `TEACHER_TRAINING_ITEM_NOT_FOUND`, never leaking
//! existence. Audit metadata carries ids, stage and
//! status only -- never names, contact details or notes.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that read the pipeline.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that manage candidates, evaluations and training.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Pipeline stages in display order; the first six are
/// the forward path, the last two are exits.
const STAGES: [&str; 8] = [
    "applied",
    "screening",
    "interview",
    "demo_lesson",
    "offer",
    "hired",
    "rejected",
    "withdrawn",
];
/// Roles a candidate is recruited for.
const TARGET_ROLES: [&str; 3] = ["teacher", "teaching_assistant", "examiner"];
/// Where a candidate came from.
const SOURCES: [&str; 6] = [
    "referral",
    "job_board",
    "website",
    "walk_in",
    "agency",
    "other",
];
/// Evaluation kinds.
const EVALUATION_KINDS: [&str; 3] = ["interview", "demo_lesson", "document_review"];
/// Evaluation recommendations.
const RECOMMENDATIONS: [&str; 3] = ["advance", "hold", "reject"];
/// Training item categories.
const TRAINING_CATEGORIES: [&str; 5] = ["onboarding", "pedagogy", "product", "safety", "other"];
/// Training item lifecycle states.
const TRAINING_STATUSES: [&str; 3] = ["open", "completed", "cancelled"];

/// Forward position of a stage on the hiring path;
/// exits have no position.
fn stage_position(stage: &str) -> Option<usize> {
    STAGES[..6].iter().position(|known| *known == stage)
}

/// A stage move is allowed when it stays, moves forward
/// on the hiring path, exits to rejected/withdrawn from
/// a non-terminal stage, or reopens an exited candidate
/// to `applied`. `hired` is terminal.
fn valid_stage_transition(from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    match (from, to) {
        ("rejected" | "withdrawn", "applied") => true,
        ("hired" | "rejected" | "withdrawn", _) => false,
        (_, "rejected" | "withdrawn") => true,
        _ => match (stage_position(from), stage_position(to)) {
            (Some(current), Some(next)) => next > current,
            _ => false,
        },
    }
}

/// Mean score in hundredths (8500 = 85.00), `None` when
/// there is nothing to average yet.
fn average_score_x100(total_score: i64, count: i64) -> Option<i64> {
    if count <= 0 {
        None
    } else {
        Some(total_score * 100 / count)
    }
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create one candidate; the pipeline always starts at
/// `applied`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateTeacherCandidateRequest {
    /// Full name, 1-200 characters.
    pub full_name: String,
    /// Contact email; one live candidate per email per
    /// center.
    pub email: String,
    /// Optional contact phone, 1-32 characters.
    pub phone: Option<String>,
    /// Teaching subject/specialty label, 1-200 characters.
    pub subject: String,
    /// `teacher`, `teaching_assistant` or `examiner`;
    /// defaults to `teacher`.
    pub target_role: Option<String>,
    /// `referral`, `job_board`, `website`, `walk_in`,
    /// `agency` or `other`; defaults to `other`.
    pub source: Option<String>,
    /// Optional manager note, 1-2000 characters.
    pub note: Option<String>,
}

/// Replace one candidate, including its pipeline stage.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateTeacherCandidateRequest {
    pub full_name: String,
    pub email: String,
    pub phone: Option<String>,
    pub subject: String,
    /// Defaults to `teacher` when omitted.
    pub target_role: Option<String>,
    /// Defaults to `other` when omitted.
    pub source: Option<String>,
    /// New stage; forward-only, exits may reopen to
    /// `applied`, `hired` is terminal.
    pub stage: String,
    pub note: Option<String>,
}

/// One teacher candidate.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TeacherCandidate {
    pub id: String,
    pub full_name: String,
    pub email: String,
    pub phone: Option<String>,
    pub subject: String,
    pub target_role: String,
    pub source: String,
    pub stage: String,
    pub note: Option<String>,
    pub evaluation_count: i64,
    /// Mean evaluation score in hundredths; null before
    /// the first evaluation.
    pub average_score_x100: Option<i64>,
    pub training_open_count: i64,
    pub training_completed_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListTeacherCandidatesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional stage filter from the closed stage list.
    pub stage: Option<String>,
    /// Optional target-role filter.
    pub target_role: Option<String>,
    /// Free-text search over name, email and subject.
    pub q: Option<String>,
}

/// Record one scored evaluation of a candidate.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateTeacherCandidateEvaluationRequest {
    /// `interview`, `demo_lesson` or `document_review`.
    pub kind: String,
    /// Whole score, 0-100.
    pub score: i64,
    /// `advance`, `hold` or `reject`.
    pub recommendation: String,
    /// Optional evaluator note, 1-2000 characters.
    pub note: Option<String>,
}

/// One recorded evaluation.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TeacherCandidateEvaluation {
    pub id: String,
    pub candidate_id: String,
    pub kind: String,
    pub score: i64,
    pub recommendation: String,
    pub note: Option<String>,
    pub evaluator_user_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Create one onboarding training item for a hired
/// candidate.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateTeacherTrainingItemRequest {
    /// Title, 1-200 characters.
    pub title: String,
    /// `onboarding`, `pedagogy`, `product`, `safety` or
    /// `other`; defaults to `onboarding`.
    pub category: Option<String>,
    /// Optional due date `YYYY-MM-DD`.
    pub due_date: Option<String>,
    /// Optional note, 1-2000 characters.
    pub note: Option<String>,
}

/// Replace one training item, including its status.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateTeacherTrainingItemRequest {
    pub title: String,
    /// Defaults to `onboarding` when omitted.
    pub category: Option<String>,
    pub due_date: Option<String>,
    /// `open`, `completed` or `cancelled`; completing
    /// stamps who/when, reopening clears the stamp.
    pub status: String,
    pub note: Option<String>,
}

/// One onboarding training item.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TeacherTrainingItem {
    pub id: String,
    pub candidate_id: String,
    pub title: String,
    pub category: String,
    pub due_date: Option<String>,
    pub status: String,
    /// Open and past its due date in `Asia/Ho_Chi_Minh`.
    pub overdue: bool,
    pub completed_by: Option<String>,
    pub completed_at: Option<String>,
    pub note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Count of one pipeline stage.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TeacherRecruitmentStageCount {
    pub stage: String,
    pub count: i64,
}

/// Whole-center recruitment and training roll-up.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TeacherRecruitmentSummary {
    pub total_candidates: i64,
    /// Zero-filled counts for all eight stages.
    pub by_stage: Vec<TeacherRecruitmentStageCount>,
    pub evaluation_count: i64,
    /// Mean evaluation score in hundredths; null before
    /// the first evaluation.
    pub average_score_x100: Option<i64>,
    pub training_open_count: i64,
    pub training_overdue_count: i64,
    pub training_completed_count: i64,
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

/// Deliberately small email shape check: one `@`, a
/// dotted domain, no spaces; deliverability is not
/// claimed and no message is ever sent to it here.
fn validate_email(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim().to_lowercase();
    let valid = value.len() <= 320
        && !value.chars().any(char::is_whitespace)
        && value.matches('@').count() == 1
        && value.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        });
    if valid {
        Ok(value)
    } else {
        Err(ApiError::validation("email must be a valid email address."))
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
fn validate_due_date(raw: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let value = raw.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let message = "dueDate must be a calendar date in YYYY-MM-DD format.";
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

struct ValidatedCandidate {
    full_name: String,
    email: String,
    phone: Option<String>,
    subject: String,
    target_role: String,
    source: String,
    note: Option<String>,
}

fn validate_candidate_fields(
    full_name: &str,
    email: &str,
    phone: Option<String>,
    subject: &str,
    target_role: Option<String>,
    source: Option<String>,
    note: Option<String>,
) -> Result<ValidatedCandidate, ApiError> {
    Ok(ValidatedCandidate {
        full_name: validate_required_text("fullName must be 1-200 characters.", full_name, 200)?,
        email: validate_email(email)?,
        phone: validate_optional_text("phone must be 1-32 characters.", phone, 32)?,
        subject: validate_required_text("subject must be 1-200 characters.", subject, 200)?,
        target_role: validate_choice(
            "targetRole must be teacher, teaching_assistant or examiner.",
            target_role,
            &TARGET_ROLES,
            "teacher",
        )?,
        source: validate_choice(
            "source must be referral, job_board, website, walk_in, agency or other.",
            source,
            &SOURCES,
            "other",
        )?,
        note: validate_optional_text("note must be 1-2000 characters.", note, 2000)?,
    })
}

struct ValidatedEvaluation {
    kind: String,
    score: i64,
    recommendation: String,
    note: Option<String>,
}

fn validate_evaluation(
    request: CreateTeacherCandidateEvaluationRequest,
) -> Result<ValidatedEvaluation, ApiError> {
    if !(0..=100).contains(&request.score) {
        return Err(ApiError::validation("score must be between 0 and 100."));
    }
    Ok(ValidatedEvaluation {
        kind: validate_choice(
            "kind must be interview, demo_lesson or document_review.",
            Some(request.kind),
            &EVALUATION_KINDS,
            "interview",
        )?,
        score: request.score,
        recommendation: validate_choice(
            "recommendation must be advance, hold or reject.",
            Some(request.recommendation),
            &RECOMMENDATIONS,
            "hold",
        )?,
        note: validate_optional_text("note must be 1-2000 characters.", request.note, 2000)?,
    })
}

struct ValidatedTrainingItem {
    title: String,
    category: String,
    due_date: Option<String>,
    note: Option<String>,
}

fn validate_training_fields(
    title: &str,
    category: Option<String>,
    due_date: Option<String>,
    note: Option<String>,
) -> Result<ValidatedTrainingItem, ApiError> {
    Ok(ValidatedTrainingItem {
        title: validate_required_text("title must be 1-200 characters.", title, 200)?,
        category: validate_choice(
            "category must be onboarding, pedagogy, product, safety or other.",
            category,
            &TRAINING_CATEGORIES,
            "onboarding",
        )?,
        due_date: validate_due_date(due_date)?,
        note: validate_optional_text("note must be 1-2000 characters.", note, 2000)?,
    })
}

/// Zero-fills the stage counts so the board renders the
/// same shape whether or not a stage has candidates yet.
fn zero_fill_stages(rows: &[(String, i64)]) -> Vec<TeacherRecruitmentStageCount> {
    STAGES
        .iter()
        .map(|stage| TeacherRecruitmentStageCount {
            stage: (*stage).to_string(),
            count: rows
                .iter()
                .find(|(name, _)| name == stage)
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

fn candidate_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "TEACHER_CANDIDATE_NOT_FOUND",
        "Teacher candidate not found.",
    )
}

fn training_item_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "TEACHER_TRAINING_ITEM_NOT_FOUND",
        "Teacher training item not found.",
    )
}

fn candidate_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "TEACHER_CANDIDATE_EXISTS",
        "A live candidate with this email already exists in this center.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "TEACHER_CANDIDATE_INVALID_TRANSITION",
        "This candidate cannot move to that stage.",
    )
}

fn candidate_not_hired() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "TEACHER_CANDIDATE_NOT_HIRED",
        "Training items can only be planned for a hired candidate.",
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
    })
}

/// Audit row inside the caller's transaction. Metadata
/// carries ids, stage and status only -- never names,
/// contact details or notes.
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

const CANDIDATE_SELECT: &str = "SELECT c.id::text AS id, \
    c.full_name, c.email, c.phone, c.subject, \
    c.target_role, c.source, c.stage, c.note, \
    (SELECT count(*) FROM teacher_candidate_evaluations e \
      WHERE e.candidate_id = c.id AND e.deleted_at IS NULL) \
        AS evaluation_count, \
    (SELECT COALESCE(sum(e.score), 0)::bigint \
       FROM teacher_candidate_evaluations e \
      WHERE e.candidate_id = c.id AND e.deleted_at IS NULL) \
        AS evaluation_score_total, \
    (SELECT count(*) FROM teacher_training_items t \
      WHERE t.candidate_id = c.id AND t.deleted_at IS NULL \
        AND t.status = 'open') AS training_open_count, \
    (SELECT count(*) FROM teacher_training_items t \
      WHERE t.candidate_id = c.id AND t.deleted_at IS NULL \
        AND t.status = 'completed') AS training_completed_count, \
    c.created_at::text AS created_at, \
    c.updated_at::text AS updated_at \
    FROM teacher_candidates c";

fn candidate_from_row(row: &sqlx::postgres::PgRow) -> Result<TeacherCandidate, ApiError> {
    let evaluation_count: i64 = row.try_get("evaluation_count")?;
    let score_total: i64 = row.try_get("evaluation_score_total")?;
    Ok(TeacherCandidate {
        id: row.try_get("id")?,
        full_name: row.try_get("full_name")?,
        email: row.try_get("email")?,
        phone: row.try_get("phone")?,
        subject: row.try_get("subject")?,
        target_role: row.try_get("target_role")?,
        source: row.try_get("source")?,
        stage: row.try_get("stage")?,
        note: row.try_get("note")?,
        evaluation_count,
        average_score_x100: average_score_x100(score_total, evaluation_count),
        training_open_count: row.try_get("training_open_count")?,
        training_completed_count: row.try_get("training_completed_count")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_candidate(
    pool: &sqlx::PgPool,
    center_id: &str,
    candidate_id: &str,
) -> Result<TeacherCandidate, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{CANDIDATE_SELECT} WHERE c.id = $1::uuid \
           AND c.center_id = $2::uuid AND c.deleted_at IS NULL"
    )))
    .bind(candidate_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => candidate_from_row(&row),
        None => Err(candidate_not_found()),
    }
}

const EVALUATION_SELECT: &str = "SELECT e.id::text AS id, \
    e.candidate_id::text AS candidate_id, \
    e.kind, e.score, e.recommendation, e.note, \
    e.evaluator_user_id::text AS evaluator_user_id, \
    e.created_at::text AS created_at, \
    e.updated_at::text AS updated_at \
    FROM teacher_candidate_evaluations e";

fn evaluation_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<TeacherCandidateEvaluation, ApiError> {
    Ok(TeacherCandidateEvaluation {
        id: row.try_get("id")?,
        candidate_id: row.try_get("candidate_id")?,
        kind: row.try_get("kind")?,
        score: i64::from(row.try_get::<i32, _>("score")?),
        recommendation: row.try_get("recommendation")?,
        note: row.try_get("note")?,
        evaluator_user_id: row.try_get("evaluator_user_id")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const TRAINING_SELECT: &str = "SELECT t.id::text AS id, \
    t.candidate_id::text AS candidate_id, \
    t.title, t.category, t.due_date::text AS due_date, \
    t.status, \
    (t.status = 'open' AND t.due_date IS NOT NULL \
      AND t.due_date < (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date) \
        AS overdue, \
    t.completed_by::text AS completed_by, \
    t.completed_at::text AS completed_at, t.note, \
    t.created_at::text AS created_at, \
    t.updated_at::text AS updated_at \
    FROM teacher_training_items t";

fn training_from_row(row: &sqlx::postgres::PgRow) -> Result<TeacherTrainingItem, ApiError> {
    Ok(TeacherTrainingItem {
        id: row.try_get("id")?,
        candidate_id: row.try_get("candidate_id")?,
        title: row.try_get("title")?,
        category: row.try_get("category")?,
        due_date: row.try_get("due_date")?,
        status: row.try_get("status")?,
        overdue: row.try_get("overdue")?,
        completed_by: row.try_get("completed_by")?,
        completed_at: row.try_get("completed_at")?,
        note: row.try_get("note")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_training_item(
    pool: &sqlx::PgPool,
    center_id: &str,
    item_id: &str,
) -> Result<TeacherTrainingItem, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{TRAINING_SELECT} WHERE t.id = $1::uuid \
           AND t.center_id = $2::uuid AND t.deleted_at IS NULL"
    )))
    .bind(item_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => training_from_row(&row),
        None => Err(training_item_not_found()),
    }
}

// ---------------------------------------------------------------------
// Endpoints: candidates
// ---------------------------------------------------------------------

/// `POST /api/v1/teacher-recruitment/candidates` — a
/// manager adds one candidate at stage `applied`.
#[utoipa::path(
    post,
    path = "/api/v1/teacher-recruitment/candidates",
    tag = "teacher-recruitment",
    description = "Create one teacher candidate (phase 9, feature 56) at stage applied: fullName and subject 1-200 characters, a valid contact email (one live candidate per email per center, a duplicate answers 409 TEACHER_CANDIDATE_EXISTS), optional phone, targetRole teacher/teaching_assistant/examiner and source referral/job_board/website/walk_in/agency/other. No account is created and no message is sent. Requires permission teacher-recruitment:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = CreateTeacherCandidateRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created; the candidate", body = Envelope<TeacherCandidate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_teacher_candidate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateTeacherCandidateRequest>,
) -> Result<(StatusCode, Json<Envelope<TeacherCandidate>>), ApiError> {
    let caller = authorize(
        &state,
        &headers,
        "teacher-recruitment:manage",
        &MANAGER_ROLES,
    )
    .await?;
    let candidate = validate_candidate_fields(
        &request.full_name,
        &request.email,
        request.phone,
        &request.subject,
        request.target_role,
        request.source,
        request.note,
    )?;

    let mut tx = state.pool.begin().await?;
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO teacher_candidates \
             (center_id, full_name, email, phone, subject, \
              target_role, source, stage, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, 'applied', $8, \
                 $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&candidate.full_name)
    .bind(&candidate.email)
    .bind(candidate.phone.as_deref())
    .bind(&candidate.subject)
    .bind(&candidate.target_role)
    .bind(&candidate.source)
    .bind(candidate.note.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| map_unique_error(error, candidate_exists))?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "teacher_recruitment.candidate_created",
        "teacher_candidate",
        &id,
        serde_json::json!({ "stage": "applied" }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_candidate(&state.pool, &caller.center_id, &id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/teacher-recruitment/candidates` — the
/// pipeline, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/teacher-recruitment/candidates",
    tag = "teacher-recruitment",
    description = "List teacher candidates of the caller's center (phase 9, feature 56), newest first, paginated page/perPage (default 20, max 100), with optional stage and targetRole filters from the closed lists and a free-text q search over name, email and subject. Each row carries its evaluation count, mean score in hundredths and open/completed training counts. Requires permission teacher-recruitment:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(ListTeacherCandidatesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of candidates with pagination meta", body = Envelope<Vec<TeacherCandidate>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_teacher_candidates(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListTeacherCandidatesQuery>,
) -> Result<Json<Envelope<Vec<TeacherCandidate>>>, ApiError> {
    let caller = authorize(&state, &headers, "teacher-recruitment:read", &READER_ROLES).await?;
    let stage_filter = validate_optional_choice(
        "stage must be one of the closed pipeline stages.",
        query.stage,
        &STAGES,
    )?;
    let target_role = validate_optional_choice(
        "targetRole must be teacher, teaching_assistant or examiner.",
        query.target_role,
        &TARGET_ROLES,
    )?;
    let search = validate_optional_text("q must be at most 200 characters.", query.q, 200)?
        .map(|text| format!("%{}%", text.to_lowercase()));
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM teacher_candidates c \
         WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
           AND ($2::text IS NULL OR c.stage = $2) \
           AND ($3::text IS NULL OR c.target_role = $3) \
           AND ($4::text IS NULL \
                OR lower(c.full_name) LIKE $4 \
                OR lower(c.email) LIKE $4 \
                OR lower(c.subject) LIKE $4)",
    )
    .bind(&caller.center_id)
    .bind(stage_filter.as_deref())
    .bind(target_role.as_deref())
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{CANDIDATE_SELECT} \
         WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
           AND ($2::text IS NULL OR c.stage = $2) \
           AND ($3::text IS NULL OR c.target_role = $3) \
           AND ($4::text IS NULL \
                OR lower(c.full_name) LIKE $4 \
                OR lower(c.email) LIKE $4 \
                OR lower(c.subject) LIKE $4) \
         ORDER BY c.created_at DESC, c.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&caller.center_id)
    .bind(stage_filter.as_deref())
    .bind(target_role.as_deref())
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let candidates = rows
        .iter()
        .map(candidate_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(
        candidates,
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/teacher-recruitment/candidates/{id}` —
/// one candidate.
#[utoipa::path(
    get,
    path = "/api/v1/teacher-recruitment/candidates/{id}",
    tag = "teacher-recruitment",
    description = "Read one teacher candidate of the caller's center (phase 9, feature 56) with its evaluation and training counts. A candidate of another center answers 404 TEACHER_CANDIDATE_NOT_FOUND. Requires permission teacher-recruitment:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The candidate", body = Envelope<TeacherCandidate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_teacher_candidate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<TeacherCandidate>>, ApiError> {
    let caller = authorize(&state, &headers, "teacher-recruitment:read", &READER_ROLES).await?;
    let candidate_id = validate_uuid("candidate id must be a UUID.", &id)?;
    let candidate = fetch_candidate(&state.pool, &caller.center_id, &candidate_id).await?;
    Ok(Envelope::ok(candidate))
}

/// `PUT /api/v1/teacher-recruitment/candidates/{id}` —
/// replace one candidate and move its stage.
#[utoipa::path(
    put,
    path = "/api/v1/teacher-recruitment/candidates/{id}",
    tag = "teacher-recruitment",
    description = "Replace one teacher candidate (phase 9, feature 56) and move its stage: stages move forward only along applied/screening/interview/demo_lesson/offer/hired, a non-terminal candidate may exit to rejected/withdrawn, an exited candidate may reopen to applied, and hired is terminal -- any other move answers 422 TEACHER_CANDIDATE_INVALID_TRANSITION. Changing the email onto another live candidate answers 409 TEACHER_CANDIDATE_EXISTS; another center's candidate answers 404 TEACHER_CANDIDATE_NOT_FOUND. Marking hired creates no account and sets no pay. Requires permission teacher-recruitment:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = UpdateTeacherCandidateRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated; the candidate", body = Envelope<TeacherCandidate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_teacher_candidate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<UpdateTeacherCandidateRequest>,
) -> Result<Json<Envelope<TeacherCandidate>>, ApiError> {
    let caller = authorize(
        &state,
        &headers,
        "teacher-recruitment:manage",
        &MANAGER_ROLES,
    )
    .await?;
    let candidate_id = validate_uuid("candidate id must be a UUID.", &id)?;
    let next_stage = validate_choice(
        "stage must be one of the closed pipeline stages.",
        Some(request.stage),
        &STAGES,
        "applied",
    )?;
    let candidate = validate_candidate_fields(
        &request.full_name,
        &request.email,
        request.phone,
        &request.subject,
        request.target_role,
        request.source,
        request.note,
    )?;
    let current = fetch_candidate(&state.pool, &caller.center_id, &candidate_id).await?;
    if !valid_stage_transition(&current.stage, &next_stage) {
        return Err(invalid_transition());
    }

    let mut tx = state.pool.begin().await?;
    // Lock the row and re-check the stage inside the
    // transaction so two managers cannot race a move.
    let locked_stage = sqlx::query_scalar::<_, String>(
        "SELECT stage FROM teacher_candidates \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&candidate_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked_stage) = locked_stage else {
        return Err(candidate_not_found());
    };
    if !valid_stage_transition(&locked_stage, &next_stage) {
        return Err(invalid_transition());
    }
    sqlx::query(
        "UPDATE teacher_candidates \
         SET full_name = $3, email = $4, phone = $5, \
             subject = $6, target_role = $7, source = $8, \
             stage = $9, note = $10, \
             updated_by = $11::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&candidate_id)
    .bind(&caller.center_id)
    .bind(&candidate.full_name)
    .bind(&candidate.email)
    .bind(candidate.phone.as_deref())
    .bind(&candidate.subject)
    .bind(&candidate.target_role)
    .bind(&candidate.source)
    .bind(&next_stage)
    .bind(candidate.note.as_deref())
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await
    .map_err(|error| map_unique_error(error, candidate_exists))?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "teacher_recruitment.candidate_updated",
        "teacher_candidate",
        &candidate_id,
        serde_json::json!({ "fromStage": locked_stage, "toStage": next_stage }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_candidate(&state.pool, &caller.center_id, &candidate_id).await?;
    Ok(Envelope::ok(updated))
}

// ---------------------------------------------------------------------
// Endpoints: evaluations
// ---------------------------------------------------------------------

/// `POST /api/v1/teacher-recruitment/candidates/{id}/evaluations`
/// — record one scored evaluation.
#[utoipa::path(
    post,
    path = "/api/v1/teacher-recruitment/candidates/{id}/evaluations",
    tag = "teacher-recruitment",
    description = "Record one scored evaluation of a candidate (phase 9, feature 56): kind interview/demo_lesson/document_review, whole score 0-100, recommendation advance/hold/reject and an optional note; the caller is stamped as evaluator. A hired, rejected or withdrawn candidate can no longer be evaluated (422 TEACHER_CANDIDATE_INVALID_TRANSITION); another center's candidate answers 404 TEACHER_CANDIDATE_NOT_FOUND. The evaluation never moves the stage by itself. Requires permission teacher-recruitment:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = CreateTeacherCandidateEvaluationRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded; the evaluation", body = Envelope<TeacherCandidateEvaluation>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_teacher_candidate_evaluation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<CreateTeacherCandidateEvaluationRequest>,
) -> Result<(StatusCode, Json<Envelope<TeacherCandidateEvaluation>>), ApiError> {
    let caller = authorize(
        &state,
        &headers,
        "teacher-recruitment:manage",
        &MANAGER_ROLES,
    )
    .await?;
    let candidate_id = validate_uuid("candidate id must be a UUID.", &id)?;
    let evaluation = validate_evaluation(request)?;
    let candidate = fetch_candidate(&state.pool, &caller.center_id, &candidate_id).await?;
    if matches!(candidate.stage.as_str(), "hired" | "rejected" | "withdrawn") {
        return Err(invalid_transition());
    }

    let mut tx = state.pool.begin().await?;
    let evaluation_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO teacher_candidate_evaluations \
             (center_id, candidate_id, kind, score, \
              recommendation, note, evaluator_user_id, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7::uuid, $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&candidate_id)
    .bind(&evaluation.kind)
    .bind(evaluation.score)
    .bind(&evaluation.recommendation)
    .bind(evaluation.note.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "teacher_recruitment.evaluation_recorded",
        "teacher_candidate_evaluation",
        &evaluation_id,
        serde_json::json!({
            "candidateId": candidate_id,
            "kind": evaluation.kind,
            "score": evaluation.score,
            "recommendation": evaluation.recommendation,
        }),
    )
    .await?;
    tx.commit().await?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{EVALUATION_SELECT} WHERE e.id = $1::uuid"
    )))
    .bind(&evaluation_id)
    .fetch_one(&state.pool)
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(evaluation_from_row(&row)?),
    ))
}

/// `GET /api/v1/teacher-recruitment/candidates/{id}/evaluations`
/// — one candidate's evaluations, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/teacher-recruitment/candidates/{id}/evaluations",
    tag = "teacher-recruitment",
    description = "List one candidate's evaluations (phase 9, feature 56), newest first, paginated page/perPage (default 20, max 100). Another center's candidate answers 404 TEACHER_CANDIDATE_NOT_FOUND. Requires permission teacher-recruitment:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of evaluations with pagination meta", body = Envelope<Vec<TeacherCandidateEvaluation>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_teacher_candidate_evaluations(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<ListTeacherCandidatesQuery>,
) -> Result<Json<Envelope<Vec<TeacherCandidateEvaluation>>>, ApiError> {
    let caller = authorize(&state, &headers, "teacher-recruitment:read", &READER_ROLES).await?;
    let candidate_id = validate_uuid("candidate id must be a UUID.", &id)?;
    fetch_candidate(&state.pool, &caller.center_id, &candidate_id).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM teacher_candidate_evaluations \
         WHERE center_id = $1::uuid AND candidate_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&caller.center_id)
    .bind(&candidate_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{EVALUATION_SELECT} \
         WHERE e.center_id = $1::uuid AND e.candidate_id = $2::uuid \
           AND e.deleted_at IS NULL \
         ORDER BY e.created_at DESC, e.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(&caller.center_id)
    .bind(&candidate_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let evaluations = rows
        .iter()
        .map(evaluation_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(
        evaluations,
        page_meta(page, per_page, total),
    ))
}

// ---------------------------------------------------------------------
// Endpoints: training plan
// ---------------------------------------------------------------------

/// `POST /api/v1/teacher-recruitment/candidates/{id}/training-items`
/// — plan one onboarding item for a hired candidate.
#[utoipa::path(
    post,
    path = "/api/v1/teacher-recruitment/candidates/{id}/training-items",
    tag = "teacher-recruitment",
    description = "Create one onboarding training item for a hired candidate (phase 9, feature 56): title 1-200 characters, category onboarding/pedagogy/product/safety/other, optional dueDate YYYY-MM-DD and note; the item starts open. A candidate who is not hired yet answers 422 TEACHER_CANDIDATE_NOT_HIRED; another center's candidate answers 404 TEACHER_CANDIDATE_NOT_FOUND. Requires permission teacher-recruitment:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = CreateTeacherTrainingItemRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created; the training item", body = Envelope<TeacherTrainingItem>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_teacher_training_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<CreateTeacherTrainingItemRequest>,
) -> Result<(StatusCode, Json<Envelope<TeacherTrainingItem>>), ApiError> {
    let caller = authorize(
        &state,
        &headers,
        "teacher-recruitment:manage",
        &MANAGER_ROLES,
    )
    .await?;
    let candidate_id = validate_uuid("candidate id must be a UUID.", &id)?;
    let item = validate_training_fields(
        &request.title,
        request.category,
        request.due_date,
        request.note,
    )?;
    let candidate = fetch_candidate(&state.pool, &caller.center_id, &candidate_id).await?;
    if candidate.stage != "hired" {
        return Err(candidate_not_hired());
    }

    let mut tx = state.pool.begin().await?;
    let item_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO teacher_training_items \
             (center_id, candidate_id, title, category, \
              due_date, status, note, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5::date, \
                 'open', $6, $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&candidate_id)
    .bind(&item.title)
    .bind(&item.category)
    .bind(item.due_date.as_deref())
    .bind(item.note.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "teacher_recruitment.training_item_created",
        "teacher_training_item",
        &item_id,
        serde_json::json!({ "candidateId": candidate_id, "category": item.category }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_training_item(&state.pool, &caller.center_id, &item_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/teacher-recruitment/candidates/{id}/training-items`
/// — one candidate's training plan.
#[utoipa::path(
    get,
    path = "/api/v1/teacher-recruitment/candidates/{id}/training-items",
    tag = "teacher-recruitment",
    description = "List one candidate's onboarding training items (phase 9, feature 56), open items first by due date, paginated page/perPage (default 20, max 100); overdue is computed on read in Asia/Ho_Chi_Minh. Another center's candidate answers 404 TEACHER_CANDIDATE_NOT_FOUND. Requires permission teacher-recruitment:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of training items with pagination meta", body = Envelope<Vec<TeacherTrainingItem>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_teacher_training_items(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<ListTeacherCandidatesQuery>,
) -> Result<Json<Envelope<Vec<TeacherTrainingItem>>>, ApiError> {
    let caller = authorize(&state, &headers, "teacher-recruitment:read", &READER_ROLES).await?;
    let candidate_id = validate_uuid("candidate id must be a UUID.", &id)?;
    fetch_candidate(&state.pool, &caller.center_id, &candidate_id).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM teacher_training_items \
         WHERE center_id = $1::uuid AND candidate_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&caller.center_id)
    .bind(&candidate_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{TRAINING_SELECT} \
         WHERE t.center_id = $1::uuid AND t.candidate_id = $2::uuid \
           AND t.deleted_at IS NULL \
         ORDER BY CASE t.status WHEN 'open' THEN 0 \
                                WHEN 'completed' THEN 1 ELSE 2 END, \
                  t.due_date ASC NULLS LAST, t.created_at ASC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(&caller.center_id)
    .bind(&candidate_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let items = rows
        .iter()
        .map(training_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `PUT /api/v1/teacher-recruitment/training-items/{id}`
/// — replace one training item and its status.
#[utoipa::path(
    put,
    path = "/api/v1/teacher-recruitment/training-items/{id}",
    tag = "teacher-recruitment",
    description = "Replace one onboarding training item (phase 9, feature 56): title, category, dueDate, status open/completed/cancelled and note. Completing stamps who/when; reopening or cancelling clears the stamp. Another center's item answers 404 TEACHER_TRAINING_ITEM_NOT_FOUND. Requires permission teacher-recruitment:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = UpdateTeacherTrainingItemRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated; the training item", body = Envelope<TeacherTrainingItem>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_teacher_training_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<UpdateTeacherTrainingItemRequest>,
) -> Result<Json<Envelope<TeacherTrainingItem>>, ApiError> {
    let caller = authorize(
        &state,
        &headers,
        "teacher-recruitment:manage",
        &MANAGER_ROLES,
    )
    .await?;
    let item_id = validate_uuid("training item id must be a UUID.", &id)?;
    let status = validate_choice(
        "status must be open, completed or cancelled.",
        Some(request.status),
        &TRAINING_STATUSES,
        "open",
    )?;
    let item = validate_training_fields(
        &request.title,
        request.category,
        request.due_date,
        request.note,
    )?;
    fetch_training_item(&state.pool, &caller.center_id, &item_id).await?;

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE teacher_training_items \
         SET title = $3, category = $4, due_date = $5::date, \
             status = $6, \
             completed_by = CASE WHEN $6 = 'completed' \
                                 THEN $8::uuid ELSE NULL END, \
             completed_at = CASE WHEN $6 = 'completed' \
                                 THEN now() ELSE NULL END, \
             note = $7, updated_by = $8::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&item_id)
    .bind(&caller.center_id)
    .bind(&item.title)
    .bind(&item.category)
    .bind(item.due_date.as_deref())
    .bind(&status)
    .bind(item.note.as_deref())
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "teacher_recruitment.training_item_updated",
        "teacher_training_item",
        &item_id,
        serde_json::json!({ "status": status }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_training_item(&state.pool, &caller.center_id, &item_id).await?;
    Ok(Envelope::ok(updated))
}

// ---------------------------------------------------------------------
// Endpoints: summary
// ---------------------------------------------------------------------

/// `GET /api/v1/teacher-recruitment/summary` — the
/// whole-center roll-up.
#[utoipa::path(
    get,
    path = "/api/v1/teacher-recruitment/summary",
    tag = "teacher-recruitment",
    description = "Whole-center teacher recruitment summary (phase 9, feature 56): total candidates, zero-filled counts for all eight pipeline stages, evaluation count with mean score in hundredths, and open/overdue/completed onboarding training counts (overdue computed in Asia/Ho_Chi_Minh). Requires permission teacher-recruitment:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The recruitment summary", body = Envelope<TeacherRecruitmentSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn teacher_recruitment_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<TeacherRecruitmentSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "teacher-recruitment:read", &READER_ROLES).await?;

    let stage_rows = sqlx::query(
        "SELECT stage, count(*) AS count FROM teacher_candidates \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
         GROUP BY stage",
    )
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?;
    let mut by_stage_rows: Vec<(String, i64)> = Vec::new();
    let mut total_candidates = 0_i64;
    for row in &stage_rows {
        let count: i64 = row.try_get("count")?;
        total_candidates += count;
        by_stage_rows.push((row.try_get("stage")?, count));
    }

    let evaluation_row = sqlx::query(
        "SELECT count(*) AS evaluation_count, \
                COALESCE(sum(score), 0)::bigint AS score_total \
         FROM teacher_candidate_evaluations \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    let evaluation_count: i64 = evaluation_row.try_get("evaluation_count")?;
    let score_total: i64 = evaluation_row.try_get("score_total")?;

    let training_row = sqlx::query(
        "SELECT \
            count(*) FILTER (WHERE status = 'open') AS open_count, \
            count(*) FILTER (WHERE status = 'open' \
                AND due_date IS NOT NULL \
                AND due_date < (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date) \
                AS overdue_count, \
            count(*) FILTER (WHERE status = 'completed') \
                AS completed_count, \
            now()::text AS generated_at \
         FROM teacher_training_items \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;

    Ok(Envelope::ok(TeacherRecruitmentSummary {
        total_candidates,
        by_stage: zero_fill_stages(&by_stage_rows),
        evaluation_count,
        average_score_x100: average_score_x100(score_total, evaluation_count),
        training_open_count: training_row.try_get("open_count")?,
        training_overdue_count: training_row.try_get("overdue_count")?,
        training_completed_count: training_row.try_get("completed_count")?,
        generated_at: training_row.try_get("generated_at")?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_moves_are_forward_only_with_exits_and_reopen() {
        assert!(valid_stage_transition("applied", "applied"));
        assert!(valid_stage_transition("applied", "interview"));
        assert!(valid_stage_transition("offer", "hired"));
        assert!(valid_stage_transition("screening", "rejected"));
        assert!(valid_stage_transition("interview", "withdrawn"));
        assert!(valid_stage_transition("rejected", "applied"));
        assert!(valid_stage_transition("withdrawn", "applied"));
        assert!(!valid_stage_transition("interview", "applied"));
        assert!(!valid_stage_transition("hired", "applied"));
        assert!(!valid_stage_transition("hired", "rejected"));
        assert!(!valid_stage_transition("rejected", "interview"));
        assert!(!valid_stage_transition("applied", "unknown"));
    }

    #[test]
    fn email_shape_is_checked_and_lowercased() {
        assert_eq!(
            validate_email("  Teacher@Example.COM ").unwrap(),
            "teacher@example.com"
        );
        assert!(validate_email("teacher.example.com").is_err());
        assert!(validate_email("teacher@example").is_err());
        assert!(validate_email("a b@example.com").is_err());
        assert!(validate_email("@example.com").is_err());
    }

    #[test]
    fn due_date_must_be_a_real_calendar_date() {
        assert_eq!(
            validate_due_date(Some("2028-02-29".to_string())).unwrap(),
            Some("2028-02-29".to_string())
        );
        assert_eq!(validate_due_date(None).unwrap(), None);
        assert!(validate_due_date(Some("2027-02-29".to_string())).is_err());
        assert!(validate_due_date(Some("29/02/2028".to_string())).is_err());
    }

    #[test]
    fn evaluation_score_is_bounded() {
        let request = |score: i64| CreateTeacherCandidateEvaluationRequest {
            kind: "demo_lesson".to_string(),
            score,
            recommendation: "advance".to_string(),
            note: None,
        };
        assert!(validate_evaluation(request(0)).is_ok());
        assert!(validate_evaluation(request(100)).is_ok());
        assert!(validate_evaluation(request(-1)).is_err());
        assert!(validate_evaluation(request(101)).is_err());
    }

    #[test]
    fn average_and_stage_counts_zero_fill() {
        assert_eq!(average_score_x100(170, 2), Some(8500));
        assert_eq!(average_score_x100(0, 0), None);
        let counts = zero_fill_stages(&[("applied".to_string(), 3), ("hired".to_string(), 1)]);
        assert_eq!(counts.len(), 8);
        assert_eq!(counts[0].count, 3);
        assert_eq!(counts[1].count, 0);
        assert_eq!(counts[5].stage, "hired");
        assert_eq!(counts[5].count, 1);
    }
}
