//! HTTP handlers for grading-assistant draft suggestions on
//! a submission (phase 6, issue #10, FR-AI-GRD-01) -- the
//! last item of the phase-6 checklist, next to voice-note
//! feedback (FR-AI-GRD-02, `voice_feedback`).
//!
//! A grader asks the assistant to analyse one submission and
//! gets a draft: feedback text, structured findings and a
//! suggested score. The draft is visible only in grading
//! scope. A teacher/TA/examiner then approves it (editing the
//! text/score first if needed) or rejects it; only an
//! approved suggestion reaches the student and a linked
//! parent, and only once grades are published, exactly like
//! the written feedback. Approving never writes the official
//! score and nothing is ever sent automatically: official
//! grading stays the existing grade/rubric flow, which the
//! web UI prefills from the draft.
//!
//! The analysis itself goes through the
//! `crate::grading_assistant` provider adapter. ADR-0011
//! settles a multi-provider AI adapter (Gemini/Claude/custom)
//! but the provider, its cost ceiling and what student code
//! may leave the system are still owner decisions, so the
//! shipped provider is the deterministic local analyser: no
//! external AI API is called and no student data leaves the
//! backend. The draft text says so, so a grader never
//! mistakes surface signals for a correctness judgement.
//!
//! Scope mirrors grading exactly: `ACADEMIC_MANAGER` for the
//! whole center, `TEACHER`/`TA` for classes they teach or
//! assist, `EXAMINER` only for assignments they are assigned
//! to grade. `SUPER_ADMIN`/`CLASS_COORDINATOR` do not grade,
//! so they never see drafts. Anything outside the caller's
//! scope answers the same not-found as a missing record, and
//! a student/parent before grades are published sees an
//! empty list (the score-masking rule), never a hint that a
//! draft exists. A draft is tied to the submission version it
//! analysed: resubmitting makes it stale and unapprovable,
//! and an approved suggestion for old content stops reaching
//! the student.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::ToSchema;

use crate::app::AppState;
use crate::grading_assistant::{
    self, GradingSuggestionProvider, RubricCriterionInput, SuggestionInput,
};
use crate::http::{ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that generate and review drafts in grading scope.
/// The permission alone is not enough: a custom role granted
/// `grading-suggestions:*` without one of the matrix roles
/// still reaches nothing, the same precedence as the other
/// slices.
const GRADER_ROLES: [&str; 4] = ["ACADEMIC_MANAGER", "TEACHER", "TA", "EXAMINER"];
/// Reviewed feedback cap, matching plain grading feedback.
const MAX_REVIEWED_FEEDBACK_CHARS: usize = 2000;
/// Rejection reason cap, mirrored by migration 0043.
const MAX_REJECTION_REASON_CHARS: usize = 1000;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One structured observation in a draft. `code` is stable,
/// `message` is the Vietnamese text shown to the grader.
#[derive(Serialize, Deserialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GradingSuggestionFinding {
    pub code: String,
    /// `info` or `warning`.
    pub severity: String,
    pub message: String,
    /// 1-based line the finding points at, when it has one.
    pub line: Option<i32>,
}

/// One grading-assistant suggestion on a submission. Graders
/// see the full draft and its review; the student and a
/// linked parent only ever receive approved suggestions after
/// grades are published, with the unreviewed draft fields
/// scrubbed (`draftFeedback` then carries the reviewed text,
/// findings and scores are empty/null).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GradingSuggestion {
    pub id: String,
    pub submission_id: String,
    pub assignment_id: String,
    pub class_id: String,
    pub student_id: String,
    /// Adapter that produced the draft (`local-heuristic`
    /// until a real AI provider is chosen).
    pub provider: String,
    /// `draft`, `approved` or `rejected`.
    pub status: String,
    /// Submission version the draft analysed.
    pub submission_version: i32,
    /// True when the student has resubmitted since: the draft
    /// can no longer be approved.
    pub stale: bool,
    /// Suggested score on `maxScore`; null for a link-only
    /// submission the local analyser cannot read.
    pub suggested_score: Option<f64>,
    pub max_score: f64,
    pub draft_feedback: String,
    pub findings: Vec<GradingSuggestionFinding>,
    /// The reviewer's final text/score on approval.
    pub reviewed_feedback: Option<String>,
    pub reviewed_score: Option<f64>,
    pub rejection_reason: Option<String>,
    pub requested_by: String,
    pub requested_by_name: String,
    pub reviewed_by: Option<String>,
    pub reviewed_by_name: Option<String>,
    pub reviewed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Approve one draft, optionally with the reviewer's edits.
/// Omitted fields keep the draft's text and suggested score.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApproveGradingSuggestionRequest {
    /// Final feedback text, 1-2000 characters.
    pub feedback: Option<String>,
    /// Final score the reviewer stands behind, on the
    /// assignment scale. Recorded on the suggestion only;
    /// the official grade is entered through grading.
    pub score: Option<f64>,
}

/// Reject one draft. The reason is optional and stays
/// visible to graders only.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RejectGradingSuggestionRequest {
    /// At most 1000 characters.
    pub reason: Option<String>,
}

// ---------------------------------------------------------------------
// Pure validation and scope decisions
// ---------------------------------------------------------------------

/// How the caller relates to one submission for suggestions.
/// Grading scope generates, reads drafts and reviews; the
/// student and a linked parent only read approved ones.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SuggestionViewer {
    Grader,
    Student,
    Parent,
    None,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GradingScope {
    InScope,
    OutOfScope,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OwnSubmission {
    Own,
    NotOwn,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ParentLink {
    Linked,
    NotLinked,
}

/// The caller's relation facts for one submission, loaded by
/// the scope query; the role check happens here so a custom
/// permission grant alone never widens scope.
struct SubmissionRelation {
    grading: GradingScope,
    own: OwnSubmission,
    parent: ParentLink,
}

fn suggestion_viewer(roles: &[String], relation: &SubmissionRelation) -> SuggestionViewer {
    let has = |allowed: &[&str]| roles.iter().any(|role| allowed.contains(&role.as_str()));
    if relation.grading == GradingScope::InScope && has(&GRADER_ROLES) {
        SuggestionViewer::Grader
    } else if relation.own == OwnSubmission::Own && has(&["STUDENT"]) {
        SuggestionViewer::Student
    } else if relation.parent == ParentLink::Linked && has(&["PARENT"]) {
        SuggestionViewer::Parent
    } else {
        SuggestionViewer::None
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GradeVisibility {
    Published,
    Unpublished,
}

/// A grader sees every suggestion immediately; the student
/// and parent see approved ones exactly when they may see
/// the score and written feedback.
fn approved_visible(viewer: SuggestionViewer, visibility: GradeVisibility) -> bool {
    match viewer {
        SuggestionViewer::Grader => true,
        SuggestionViewer::Student | SuggestionViewer::Parent => {
            visibility == GradeVisibility::Published
        }
        SuggestionViewer::None => false,
    }
}

/// Whether one stored suggestion may be shown to this viewer
/// of a submission currently at `current_version`. Students
/// and parents only ever get approved, non-stale suggestions
/// (the caller additionally gates on published grades).
fn suggestion_visible(
    viewer: SuggestionViewer,
    status: &str,
    submission_version: i32,
    current_version: i32,
) -> bool {
    match viewer {
        SuggestionViewer::Grader => true,
        SuggestionViewer::Student | SuggestionViewer::Parent => {
            status == "approved" && submission_version == current_version
        }
        SuggestionViewer::None => false,
    }
}

/// Review outcome for one draft. Only a draft of the current
/// submission version can be approved; rejecting a stale
/// draft stays allowed so graders can clear it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReviewDecision {
    Allowed,
    NotDraft,
    Stale,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReviewAction {
    Approve,
    Reject,
}

fn review_decision(
    status: &str,
    submission_version: i32,
    current_version: i32,
    action: ReviewAction,
) -> ReviewDecision {
    if status != "draft" {
        ReviewDecision::NotDraft
    } else if action == ReviewAction::Approve && submission_version != current_version {
        ReviewDecision::Stale
    } else {
        ReviewDecision::Allowed
    }
}

/// Validates the reviewer's final feedback text: omitted
/// keeps the draft, provided must be 1-2000 characters.
fn validate_reviewed_feedback(
    raw: Option<String>,
    draft_feedback: &str,
) -> Result<String, ApiError> {
    let Some(raw) = raw else {
        return Ok(draft_feedback.to_string());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_REVIEWED_FEEDBACK_CHARS {
        return Err(ApiError::validation(
            "feedback must be between 1 and 2000 characters.",
        ));
    }
    Ok(trimmed.to_string())
}

/// Validates the reviewer's final score against the current
/// assignment scale; omitted keeps the suggested score
/// (which may itself be null for a link-only submission).
fn validate_reviewed_score(
    raw: Option<f64>,
    suggested_score: Option<f64>,
    max_score: f64,
) -> Result<Option<f64>, ApiError> {
    let Some(score) = raw else {
        return Ok(suggested_score);
    };
    if !score.is_finite() || score < 0.0 {
        return Err(ApiError::validation("score must be a finite number."));
    }
    if score > max_score {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "GRADE_OUT_OF_RANGE",
            "Score exceeds the assignment scale.",
        ));
    }
    Ok(Some((score * 100.0).round() / 100.0))
}

/// Validates the optional rejection reason.
fn validate_rejection_reason(raw: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > MAX_REJECTION_REASON_CHARS {
        return Err(ApiError::validation(
            "reason must be at most 1000 characters.",
        ));
    }
    Ok(Some(trimmed.to_string()))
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

fn submission_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SUBMISSION_NOT_FOUND",
        "Submission was not found.",
    )
}

fn suggestion_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "GRADING_SUGGESTION_NOT_FOUND",
        "Grading suggestion was not found.",
    )
}

fn suggestion_not_draft() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "GRADING_SUGGESTION_NOT_DRAFT",
        "This grading suggestion has already been reviewed.",
    )
}

fn suggestion_stale() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "GRADING_SUGGESTION_STALE",
        "The student has resubmitted since this draft was generated. Generate a new draft for the current version.",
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
    entity_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, $3, 'submission_grading_suggestion', $4)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(entity_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// One live submission with everything the suggestion
/// endpoints scope on, plus the content the provider reads.
struct SubmissionScope {
    submission_id: String,
    assignment_id: String,
    class_id: String,
    student_id: String,
    version: i32,
    visibility: GradeVisibility,
    relation: SubmissionRelation,
    assignment_title: String,
    assignment_description: Option<String>,
    max_score: f64,
    content_text: Option<String>,
    content_url: Option<String>,
}

/// Loads one live submission of the center and the caller's
/// relation facts. A missing or other-center submission
/// answers `SUBMISSION_NOT_FOUND`; callers then decide which
/// viewers their endpoint accepts, answering the same
/// not-found for viewers outside it.
async fn load_submission_scope(
    state: &AppState,
    center_id: &str,
    submission_id: &str,
    caller: &Authorized,
    roles: &[String],
) -> Result<SubmissionScope, ApiError> {
    if uuid::Uuid::parse_str(submission_id).is_err() {
        return Err(submission_not_found());
    }
    let row = sqlx::query(
        "SELECT s.id::text AS submission_id, \
             s.assignment_id::text AS assignment_id, \
             s.class_id::text AS class_id, \
             s.student_id::text AS student_id, \
             s.version, s.content_text, s.content_url, \
             a.title AS assignment_title, \
             a.description AS assignment_description, \
             a.max_score::float8 AS max_score, \
             a.grades_published, \
             COALESCE(c.teacher_id = $3::uuid \
                 OR c.assistant_id = $3::uuid, false) \
                 AS caller_assigned, \
             EXISTS( \
                 SELECT 1 FROM assignment_examiners ae \
                 WHERE ae.assignment_id = a.id \
                   AND ae.examiner_user_id = $3::uuid \
                   AND ae.deleted_at IS NULL) \
                 AS caller_examiner_assigned, \
             EXISTS( \
                 SELECT 1 FROM parent_student_links psl \
                 WHERE psl.parent_user_id = $3::uuid \
                   AND psl.student_user_id = s.student_id \
                   AND psl.center_id = $2::uuid \
                   AND psl.deleted_at IS NULL) \
                 AS caller_parent_linked \
         FROM assignment_submissions s \
         JOIN assignments a ON a.id = s.assignment_id \
         JOIN classes c ON c.id = s.class_id \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL AND a.deleted_at IS NULL \
           AND c.deleted_at IS NULL",
    )
    .bind(submission_id)
    .bind(center_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(submission_not_found());
    };
    let student_id: String = row.try_get("student_id")?;
    // Grading scope mirrors the assignments module: an
    // academic manager reaches the whole center, a teacher/TA
    // their assigned class, an examiner their assigned
    // assignment. The role half is checked again in
    // suggestion_viewer so the facts alone never grant access.
    let manager = roles.iter().any(|role| role == "ACADEMIC_MANAGER");
    let assigned: bool = row.try_get("caller_assigned")?;
    let examiner_assigned: bool = row.try_get("caller_examiner_assigned")?;
    let grading = if manager || assigned || examiner_assigned {
        GradingScope::InScope
    } else {
        GradingScope::OutOfScope
    };
    Ok(SubmissionScope {
        submission_id: row.try_get("submission_id")?,
        assignment_id: row.try_get("assignment_id")?,
        class_id: row.try_get("class_id")?,
        student_id: student_id.clone(),
        version: row.try_get("version")?,
        visibility: if row.try_get::<bool, _>("grades_published")? {
            GradeVisibility::Published
        } else {
            GradeVisibility::Unpublished
        },
        relation: SubmissionRelation {
            grading,
            own: if student_id == caller.user_id() {
                OwnSubmission::Own
            } else {
                OwnSubmission::NotOwn
            },
            parent: if row.try_get::<bool, _>("caller_parent_linked")? {
                ParentLink::Linked
            } else {
                ParentLink::NotLinked
            },
        },
        assignment_title: row.try_get("assignment_title")?,
        assignment_description: row.try_get("assignment_description")?,
        max_score: row.try_get("max_score")?,
        content_text: row.try_get("content_text")?,
        content_url: row.try_get("content_url")?,
    })
}

const SUGGESTION_COLUMNS: &str = "g.id::text AS id, \
     g.submission_id::text AS submission_id, \
     g.assignment_id::text AS assignment_id, \
     g.class_id::text AS class_id, \
     g.student_id::text AS student_id, \
     g.provider, g.status, g.submission_version, \
     g.suggested_score::float8 AS suggested_score, \
     g.max_score::float8 AS max_score, \
     g.draft_feedback, g.findings::text AS findings, \
     g.reviewed_feedback, \
     g.reviewed_score::float8 AS reviewed_score, \
     g.rejection_reason, \
     g.requested_by::text AS requested_by, \
     requester.full_name AS requested_by_name, \
     g.reviewed_by::text AS reviewed_by, \
     reviewer.full_name AS reviewed_by_name, \
     g.reviewed_at::text AS reviewed_at, \
     g.created_at::text AS created_at, \
     g.updated_at::text AS updated_at";

fn row_to_suggestion(
    row: &sqlx::postgres::PgRow,
    current_version: i32,
    viewer: SuggestionViewer,
) -> Result<GradingSuggestion, ApiError> {
    let submission_version: i32 = row.try_get("submission_version")?;
    let findings_text: String = row.try_get("findings")?;
    let findings: Vec<GradingSuggestionFinding> =
        serde_json::from_str(&findings_text).unwrap_or_default();
    let mut suggestion = GradingSuggestion {
        id: row.try_get("id")?,
        submission_id: row.try_get("submission_id")?,
        assignment_id: row.try_get("assignment_id")?,
        class_id: row.try_get("class_id")?,
        student_id: row.try_get("student_id")?,
        provider: row.try_get("provider")?,
        status: row.try_get("status")?,
        submission_version,
        stale: submission_version != current_version,
        suggested_score: row.try_get("suggested_score")?,
        max_score: row.try_get("max_score")?,
        draft_feedback: row.try_get("draft_feedback")?,
        findings,
        reviewed_feedback: row.try_get("reviewed_feedback")?,
        reviewed_score: row.try_get("reviewed_score")?,
        rejection_reason: row.try_get("rejection_reason")?,
        requested_by: row.try_get("requested_by")?,
        requested_by_name: row.try_get("requested_by_name")?,
        reviewed_by: row.try_get("reviewed_by")?,
        reviewed_by_name: row.try_get("reviewed_by_name")?,
        reviewed_at: row.try_get("reviewed_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    };
    if viewer != SuggestionViewer::Grader {
        // The student/parent only ever receives the reviewed
        // text: the unreviewed draft, its findings and every
        // suggested/reviewed score stay grader-side, so an
        // edited approval never leaks what the assistant
        // originally proposed.
        suggestion.draft_feedback = suggestion.reviewed_feedback.clone().unwrap_or_default();
        suggestion.findings = Vec::new();
        suggestion.suggested_score = None;
        suggestion.reviewed_score = None;
        suggestion.rejection_reason = None;
    }
    Ok(suggestion)
}

/// Loads one live suggestion in response shape.
async fn load_suggestion(
    state: &AppState,
    center_id: &str,
    suggestion_id: &str,
    current_version: i32,
    viewer: SuggestionViewer,
) -> Result<GradingSuggestion, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SUGGESTION_COLUMNS} \
         FROM submission_grading_suggestions g \
         JOIN users requester ON requester.id = g.requested_by \
         LEFT JOIN users reviewer ON reviewer.id = g.reviewed_by \
         WHERE g.id = $1::uuid AND g.center_id = $2::uuid \
           AND g.deleted_at IS NULL"
    )))
    .bind(suggestion_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(suggestion_not_found());
    };
    row_to_suggestion(&row, current_version, viewer)
}

/// One live suggestion plus its submission scope, for review.
struct SuggestionScope {
    submission: SubmissionScope,
    status: String,
    submission_version: i32,
    suggested_score: Option<f64>,
    draft_feedback: String,
}

async fn load_suggestion_scope(
    state: &AppState,
    center_id: &str,
    suggestion_id: &str,
    caller: &Authorized,
    roles: &[String],
) -> Result<SuggestionScope, ApiError> {
    if uuid::Uuid::parse_str(suggestion_id).is_err() {
        return Err(suggestion_not_found());
    }
    let row = sqlx::query(
        "SELECT submission_id::text AS submission_id, status, \
             submission_version, \
             suggested_score::float8 AS suggested_score, \
             draft_feedback \
         FROM submission_grading_suggestions \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(suggestion_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(suggestion_not_found());
    };
    let submission_id: String = row.try_get("submission_id")?;
    // A suggestion whose submission was deleted answers the
    // same not-found as a missing suggestion.
    let submission = load_submission_scope(state, center_id, &submission_id, caller, roles)
        .await
        .map_err(|_| suggestion_not_found())?;
    Ok(SuggestionScope {
        submission,
        status: row.try_get("status")?,
        submission_version: row.try_get("submission_version")?,
        suggested_score: row.try_get("suggested_score")?,
        draft_feedback: row.try_get("draft_feedback")?,
    })
}

/// Live rubric criteria of the assignment, oldest order
/// first, for the provider input.
async fn load_rubric_input(
    state: &AppState,
    center_id: &str,
    assignment_id: &str,
) -> Result<Vec<RubricCriterionInput>, ApiError> {
    let rows = sqlx::query(
        "SELECT c.title, c.description, \
             c.max_score::float8 AS max_score \
         FROM rubric_criteria c \
         JOIN assignment_rubrics r ON r.id = c.rubric_id \
         WHERE c.assignment_id = $1::uuid \
           AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL AND r.deleted_at IS NULL \
         ORDER BY c.sort_order, c.created_at, c.id",
    )
    .bind(assignment_id)
    .bind(center_id)
    .fetch_all(&state.pool)
    .await?;
    let mut criteria = Vec::with_capacity(rows.len());
    for row in &rows {
        criteria.push(RubricCriterionInput {
            title: row.try_get("title")?,
            description: row.try_get("description")?,
            max_score: row.try_get("max_score")?,
        });
    }
    Ok(criteria)
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/submissions/{id}/grading-suggestions` --
/// generate (or return the live) draft for the submission's
/// current version, in grading scope.
#[utoipa::path(
    post,
    path = "/api/v1/submissions/{id}/grading-suggestions",
    tag = "assignments",
    description = "Generate a grading-assistant draft suggestion (FR-AI-GRD-01) for one submission: draft feedback, structured findings and a suggested score for a grader to approve, edit or reject. The shipped provider is a deterministic local analyser (provider local-heuristic): no external AI API is called and no student data leaves the backend, pending the owner decision on provider, cost ceiling and data rules. Regenerating while a draft for the current submission version is live returns that draft. ACADEMIC_MANAGER whole center, TEACHER/TA assigned classes, EXAMINER assignments they are assigned to grade; anyone else answers 404 SUBMISSION_NOT_FOUND. The draft is never sent to the student automatically. Requires permission grading-suggestions:create.",
    params(("id" = String, Path, description = "Submission id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Draft grading suggestion", body = Envelope<GradingSuggestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_grading_suggestion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(submission_id): Path<String>,
) -> Result<Json<Envelope<GradingSuggestion>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "grading-suggestions:create").await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(&state, &caller).await?;
    let scope = load_submission_scope(&state, &center_id, &submission_id, &caller, &roles).await?;
    if suggestion_viewer(&roles, &scope.relation) != SuggestionViewer::Grader {
        return Err(submission_not_found());
    }
    let rubric = load_rubric_input(&state, &center_id, &scope.assignment_id).await?;
    // The provider input carries no student identity: only
    // the brief, the rubric and the submitted content.
    let provider = grading_assistant::default_provider();
    let draft = provider
        .suggest(&SuggestionInput {
            assignment_title: scope.assignment_title.clone(),
            assignment_description: scope.assignment_description.clone(),
            max_score: scope.max_score,
            rubric,
            content_text: scope.content_text.clone(),
            content_url: scope.content_url.clone(),
        })
        .map_err(|error| {
            tracing::error!(%error, "grading suggestion provider failed");
            ApiError::internal()
        })?;
    let findings: Vec<GradingSuggestionFinding> = draft
        .findings
        .iter()
        .map(|finding| GradingSuggestionFinding {
            code: finding.code.to_string(),
            severity: finding.severity.as_str().to_string(),
            message: finding.message.clone(),
            line: finding.line,
        })
        .collect();
    let findings_json = serde_json::to_string(&findings).unwrap_or_else(|_| "[]".to_string());

    let mut tx = state.pool.begin().await?;
    // Serialize generation per submission so two graders
    // asking at once share one live draft per version.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("grading-suggestion:{}", scope.submission_id))
        .execute(&mut *tx)
        .await?;
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM submission_grading_suggestions \
         WHERE submission_id = $1::uuid AND center_id = $2::uuid \
           AND submission_version = $3 AND status = 'draft' \
           AND deleted_at IS NULL",
    )
    .bind(&scope.submission_id)
    .bind(&center_id)
    .bind(scope.version)
    .fetch_optional(&mut *tx)
    .await?;
    let suggestion_id = if let Some(existing) = existing {
        existing
    } else {
        let suggestion_id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO submission_grading_suggestions ( \
                 id, center_id, class_id, assignment_id, submission_id, \
                 student_id, requested_by, provider, status, \
                 submission_version, suggested_score, max_score, \
                 draft_feedback, findings, created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, \
                     $6::uuid, $7::uuid, $8, 'draft', $9, \
                     $10::numeric, $11::numeric, $12, $13::jsonb, \
                     $7::uuid, $7::uuid)",
        )
        .bind(&suggestion_id)
        .bind(&center_id)
        .bind(&scope.class_id)
        .bind(&scope.assignment_id)
        .bind(&scope.submission_id)
        .bind(&scope.student_id)
        .bind(caller.user_id())
        .bind(provider.provider_name())
        .bind(scope.version)
        .bind(draft.suggested_score)
        .bind(scope.max_score)
        .bind(&draft.draft_feedback)
        .bind(&findings_json)
        .execute(&mut *tx)
        .await?;
        audit_tx(
            &mut tx,
            &center_id,
            caller.user_id(),
            "grading_suggestion.created",
            &suggestion_id,
        )
        .await?;
        suggestion_id
    };
    tx.commit().await?;
    Ok(Envelope::ok(
        load_suggestion(
            &state,
            &center_id,
            &suggestion_id,
            scope.version,
            SuggestionViewer::Grader,
        )
        .await?,
    ))
}

/// `GET /api/v1/submissions/{id}/grading-suggestions` --
/// suggestions of one submission, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/submissions/{id}/grading-suggestions",
    tag = "assignments",
    description = "Grading-assistant suggestions of one submission (FR-AI-GRD-01), newest first. Graders (ACADEMIC_MANAGER whole center, TEACHER/TA assigned classes, EXAMINER assigned assignments) see drafts and reviews immediately; the student and a linked parent only ever receive approved, non-stale suggestions after grades are published, with the unreviewed draft fields scrubbed, and an empty list before publishing like the masked score. Anyone else answers 404 SUBMISSION_NOT_FOUND. Requires permission grading-suggestions:read.",
    params(("id" = String, Path, description = "Submission id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Grading suggestions of the submission", body = Envelope<Vec<GradingSuggestion>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_grading_suggestions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(submission_id): Path<String>,
) -> Result<Json<Envelope<Vec<GradingSuggestion>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "grading-suggestions:read").await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(&state, &caller).await?;
    let scope = load_submission_scope(&state, &center_id, &submission_id, &caller, &roles).await?;
    let viewer = suggestion_viewer(&roles, &scope.relation);
    if viewer == SuggestionViewer::None {
        return Err(submission_not_found());
    }
    if !approved_visible(viewer, scope.visibility) {
        // Score-masking rule: before publishing, the student
        // and parent cannot tell whether a draft exists.
        return Ok(Envelope::ok(Vec::new()));
    }
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SUGGESTION_COLUMNS} \
         FROM submission_grading_suggestions g \
         JOIN users requester ON requester.id = g.requested_by \
         LEFT JOIN users reviewer ON reviewer.id = g.reviewed_by \
         WHERE g.submission_id = $1::uuid AND g.center_id = $2::uuid \
           AND g.deleted_at IS NULL \
         ORDER BY g.created_at DESC, g.id DESC"
    )))
    .bind(&scope.submission_id)
    .bind(&center_id)
    .fetch_all(&state.pool)
    .await?;
    let mut suggestions = Vec::new();
    for row in &rows {
        let status: String = row.try_get("status")?;
        let submission_version: i32 = row.try_get("submission_version")?;
        if suggestion_visible(viewer, &status, submission_version, scope.version) {
            suggestions.push(row_to_suggestion(row, scope.version, viewer)?);
        }
    }
    Ok(Envelope::ok(suggestions))
}

/// `POST /api/v1/grading-suggestions/{id}/approve` -- the
/// reviewer approves a draft, with optional edits.
#[utoipa::path(
    post,
    path = "/api/v1/grading-suggestions/{id}/approve",
    tag = "assignments",
    description = "Approve a grading-assistant draft (FR-AI-GRD-01), optionally editing the feedback text and score first; omitted fields keep the draft. Only a draft of the submission's current version can be approved: an already-reviewed suggestion answers 409 GRADING_SUGGESTION_NOT_DRAFT and a draft written before a resubmission answers 409 GRADING_SUGGESTION_STALE. Approving records the reviewed text/score on the suggestion and makes it visible to the student and a linked parent once grades are published; it never writes the official grade, which stays the existing grading flow. Graders in grading scope only; anyone else answers 404 GRADING_SUGGESTION_NOT_FOUND. Requires permission grading-suggestions:review.",
    params(("id" = String, Path, description = "Grading suggestion id (UUID)")),
    request_body = ApproveGradingSuggestionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Approved grading suggestion", body = Envelope<GradingSuggestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn approve_grading_suggestion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(suggestion_id): Path<String>,
    Json(request): Json<ApproveGradingSuggestionRequest>,
) -> Result<Json<Envelope<GradingSuggestion>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "grading-suggestions:review").await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(&state, &caller).await?;
    let scope = load_suggestion_scope(&state, &center_id, &suggestion_id, &caller, &roles).await?;
    if suggestion_viewer(&roles, &scope.submission.relation) != SuggestionViewer::Grader {
        return Err(suggestion_not_found());
    }
    match review_decision(
        &scope.status,
        scope.submission_version,
        scope.submission.version,
        ReviewAction::Approve,
    ) {
        ReviewDecision::Allowed => {}
        ReviewDecision::NotDraft => return Err(suggestion_not_draft()),
        ReviewDecision::Stale => return Err(suggestion_stale()),
    }
    let reviewed_feedback = validate_reviewed_feedback(request.feedback, &scope.draft_feedback)?;
    let reviewed_score = validate_reviewed_score(
        request.score,
        scope.suggested_score,
        scope.submission.max_score,
    )?;
    let mut tx = state.pool.begin().await?;
    // The status/version guard in the UPDATE keeps two
    // reviewers (or a resubmission) from racing the decision
    // checked above.
    let updated: Option<String> = sqlx::query_scalar(
        "UPDATE submission_grading_suggestions g \
         SET status = 'approved', reviewed_feedback = $3, \
             reviewed_score = $4::numeric, \
             reviewed_by = $5::uuid, reviewed_at = now(), \
             updated_at = now(), updated_by = $5::uuid \
         FROM assignment_submissions s \
         WHERE g.id = $1::uuid AND g.center_id = $2::uuid \
           AND g.status = 'draft' AND g.deleted_at IS NULL \
           AND s.id = g.submission_id \
           AND s.version = g.submission_version \
           AND s.deleted_at IS NULL \
         RETURNING g.id::text",
    )
    .bind(&suggestion_id)
    .bind(&center_id)
    .bind(&reviewed_feedback)
    .bind(reviewed_score)
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    if updated.is_none() {
        return Err(suggestion_not_draft());
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "grading_suggestion.approved",
        &suggestion_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_suggestion(
            &state,
            &center_id,
            &suggestion_id,
            scope.submission.version,
            SuggestionViewer::Grader,
        )
        .await?,
    ))
}

/// `POST /api/v1/grading-suggestions/{id}/reject` -- the
/// reviewer rejects a draft; it never reaches the student.
#[utoipa::path(
    post,
    path = "/api/v1/grading-suggestions/{id}/reject",
    tag = "assignments",
    description = "Reject a grading-assistant draft (FR-AI-GRD-01) with an optional grader-only reason. A rejected suggestion never reaches the student or parent. Rejecting a stale draft (written before a resubmission) stays allowed so graders can clear it; an already-reviewed suggestion answers 409 GRADING_SUGGESTION_NOT_DRAFT. Graders in grading scope only; anyone else answers 404 GRADING_SUGGESTION_NOT_FOUND. Requires permission grading-suggestions:review.",
    params(("id" = String, Path, description = "Grading suggestion id (UUID)")),
    request_body = RejectGradingSuggestionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Rejected grading suggestion", body = Envelope<GradingSuggestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reject_grading_suggestion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(suggestion_id): Path<String>,
    Json(request): Json<RejectGradingSuggestionRequest>,
) -> Result<Json<Envelope<GradingSuggestion>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "grading-suggestions:review").await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(&state, &caller).await?;
    let scope = load_suggestion_scope(&state, &center_id, &suggestion_id, &caller, &roles).await?;
    if suggestion_viewer(&roles, &scope.submission.relation) != SuggestionViewer::Grader {
        return Err(suggestion_not_found());
    }
    match review_decision(
        &scope.status,
        scope.submission_version,
        scope.submission.version,
        ReviewAction::Reject,
    ) {
        ReviewDecision::Allowed => {}
        ReviewDecision::NotDraft => return Err(suggestion_not_draft()),
        ReviewDecision::Stale => return Err(suggestion_stale()),
    }
    let reason = validate_rejection_reason(request.reason)?;
    let mut tx = state.pool.begin().await?;
    let updated: Option<String> = sqlx::query_scalar(
        "UPDATE submission_grading_suggestions \
         SET status = 'rejected', rejection_reason = $3, \
             reviewed_by = $4::uuid, reviewed_at = now(), \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'draft' AND deleted_at IS NULL \
         RETURNING id::text",
    )
    .bind(&suggestion_id)
    .bind(&center_id)
    .bind(reason.as_deref())
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    if updated.is_none() {
        return Err(suggestion_not_draft());
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "grading_suggestion.rejected",
        &suggestion_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_suggestion(
            &state,
            &center_id,
            &suggestion_id,
            scope.submission.version,
            SuggestionViewer::Grader,
        )
        .await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        approved_visible, review_decision, suggestion_viewer, suggestion_visible,
        validate_rejection_reason, validate_reviewed_feedback, validate_reviewed_score,
        GradeVisibility, GradingScope, OwnSubmission, ParentLink, ReviewAction, ReviewDecision,
        SubmissionRelation, SuggestionViewer,
    };

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(ToString::to_string).collect()
    }

    fn relation(
        grading: GradingScope,
        own: OwnSubmission,
        parent: ParentLink,
    ) -> SubmissionRelation {
        SubmissionRelation {
            grading,
            own,
            parent,
        }
    }

    #[test]
    fn viewer_needs_role_and_relation() {
        let grading = relation(
            GradingScope::InScope,
            OwnSubmission::NotOwn,
            ParentLink::NotLinked,
        );
        for code in ["ACADEMIC_MANAGER", "TEACHER", "TA", "EXAMINER"] {
            assert_eq!(
                suggestion_viewer(&roles(&[code]), &grading),
                SuggestionViewer::Grader
            );
        }
        // Managers who do not grade never see drafts, even
        // with a custom permission grant.
        for code in ["SUPER_ADMIN", "CLASS_COORDINATOR", "STUDENT", "PARENT"] {
            assert_eq!(
                suggestion_viewer(&roles(&[code]), &grading),
                SuggestionViewer::None
            );
        }
        let outside = relation(
            GradingScope::OutOfScope,
            OwnSubmission::NotOwn,
            ParentLink::NotLinked,
        );
        assert_eq!(
            suggestion_viewer(&roles(&["TEACHER"]), &outside),
            SuggestionViewer::None
        );
        assert_eq!(
            suggestion_viewer(&roles(&["EXAMINER"]), &outside),
            SuggestionViewer::None
        );
    }

    #[test]
    fn student_and_parent_only_see_approved_current_after_publishing() {
        let own = relation(
            GradingScope::OutOfScope,
            OwnSubmission::Own,
            ParentLink::NotLinked,
        );
        assert_eq!(
            suggestion_viewer(&roles(&["STUDENT"]), &own),
            SuggestionViewer::Student
        );
        let other = relation(
            GradingScope::OutOfScope,
            OwnSubmission::NotOwn,
            ParentLink::NotLinked,
        );
        assert_eq!(
            suggestion_viewer(&roles(&["STUDENT"]), &other),
            SuggestionViewer::None
        );
        let linked = relation(
            GradingScope::OutOfScope,
            OwnSubmission::NotOwn,
            ParentLink::Linked,
        );
        assert_eq!(
            suggestion_viewer(&roles(&["PARENT"]), &linked),
            SuggestionViewer::Parent
        );
        assert_eq!(
            suggestion_viewer(&roles(&["PARENT"]), &other),
            SuggestionViewer::None
        );

        assert!(approved_visible(
            SuggestionViewer::Grader,
            GradeVisibility::Unpublished
        ));
        assert!(!approved_visible(
            SuggestionViewer::Student,
            GradeVisibility::Unpublished
        ));
        assert!(approved_visible(
            SuggestionViewer::Student,
            GradeVisibility::Published
        ));
        assert!(!approved_visible(
            SuggestionViewer::Parent,
            GradeVisibility::Unpublished
        ));
        assert!(!approved_visible(
            SuggestionViewer::None,
            GradeVisibility::Published
        ));

        // Drafts and rejections never reach the student, and
        // neither does an approval written for old content.
        for viewer in [SuggestionViewer::Student, SuggestionViewer::Parent] {
            assert!(suggestion_visible(viewer, "approved", 2, 2));
            assert!(!suggestion_visible(viewer, "draft", 2, 2));
            assert!(!suggestion_visible(viewer, "rejected", 2, 2));
            assert!(!suggestion_visible(viewer, "approved", 1, 2));
        }
        assert!(suggestion_visible(SuggestionViewer::Grader, "draft", 1, 2));
        assert!(!suggestion_visible(
            SuggestionViewer::None,
            "approved",
            2,
            2
        ));
    }

    #[test]
    fn only_current_drafts_can_be_approved() {
        assert_eq!(
            review_decision("draft", 2, 2, ReviewAction::Approve),
            ReviewDecision::Allowed
        );
        assert_eq!(
            review_decision("draft", 1, 2, ReviewAction::Approve),
            ReviewDecision::Stale
        );
        // Rejecting a stale draft stays allowed for cleanup.
        assert_eq!(
            review_decision("draft", 1, 2, ReviewAction::Reject),
            ReviewDecision::Allowed
        );
        assert_eq!(
            review_decision("approved", 2, 2, ReviewAction::Approve),
            ReviewDecision::NotDraft
        );
        assert_eq!(
            review_decision("rejected", 2, 2, ReviewAction::Reject),
            ReviewDecision::NotDraft
        );
    }

    #[test]
    fn reviewed_feedback_defaults_to_the_draft_and_is_capped() {
        assert_eq!(validate_reviewed_feedback(None, "nháp").unwrap(), "nháp");
        assert_eq!(
            validate_reviewed_feedback(Some("  bản sửa  ".to_string()), "nháp").unwrap(),
            "bản sửa"
        );
        assert_eq!(
            validate_reviewed_feedback(Some("   ".to_string()), "nháp")
                .unwrap_err()
                .code,
            "VALIDATION_FAILED"
        );
        assert_eq!(
            validate_reviewed_feedback(Some("x".repeat(2001)), "nháp")
                .unwrap_err()
                .code,
            "VALIDATION_FAILED"
        );
    }

    #[test]
    fn reviewed_score_defaults_to_suggestion_and_stays_on_scale() {
        assert_eq!(
            validate_reviewed_score(None, Some(7.5), 10.0).unwrap(),
            Some(7.5)
        );
        assert_eq!(validate_reviewed_score(None, None, 10.0).unwrap(), None);
        assert_eq!(
            validate_reviewed_score(Some(8.125), Some(7.5), 10.0).unwrap(),
            Some(8.13)
        );
        assert_eq!(
            validate_reviewed_score(Some(10.5), None, 10.0)
                .unwrap_err()
                .code,
            "GRADE_OUT_OF_RANGE"
        );
        assert_eq!(
            validate_reviewed_score(Some(-1.0), None, 10.0)
                .unwrap_err()
                .code,
            "VALIDATION_FAILED"
        );
        assert_eq!(
            validate_reviewed_score(Some(f64::NAN), None, 10.0)
                .unwrap_err()
                .code,
            "VALIDATION_FAILED"
        );
    }

    #[test]
    fn rejection_reason_is_optional_and_capped() {
        assert_eq!(validate_rejection_reason(None).unwrap(), None);
        assert_eq!(
            validate_rejection_reason(Some("  ".to_string())).unwrap(),
            None
        );
        assert_eq!(
            validate_rejection_reason(Some(" chưa đúng ".to_string())).unwrap(),
            Some("chưa đúng".to_string())
        );
        assert_eq!(
            validate_rejection_reason(Some("x".repeat(1001)))
                .unwrap_err()
                .code,
            "VALIDATION_FAILED"
        );
    }
}
