//! HTTP handlers for class assignments, submissions, grading and the
//! minimal gradebook (phase 4, issue #8).
//!
//! Tenant isolation mirrors attendance/scheduling: the caller's
//! `center_id` scopes every read and write, another center's class
//! or assignment (or a soft-deleted one, or one outside the
//! caller's assignment/enrollment scope) answers the same
//! `CLASS_NOT_FOUND`/`ASSIGNMENT_NOT_FOUND` as a missing record,
//! and platform-level accounts are refused. RBAC matrix section
//! 3.6: `SUPER_ADMIN`, `ACADEMIC_MANAGER` and `CLASS_COORDINATOR`
//! read the whole center, `TEACHER`/`TA` only classes they teach or
//! assist, `STUDENT` only classes they are actively enrolled in.
//! Creating/updating assignments is `SUPER_ADMIN`/`ACADEMIC_MANAGER`
//! (whole center) and `TEACHER` (own classes); the TA
//! draft-proposal flow waits for its slice. Grading is
//! `ACADEMIC_MANAGER`/`TEACHER`/`TA` (TA grading the assisted class
//! is settled in ADR-0011), publishing grades stays
//! `ACADEMIC_MANAGER`/`TEACHER`, so a TA grades but never
//! publishes. `PARENT` child scope and `EXAMINER` assigned scope
//! wait for their own slices and are not granted yet.
//!
//! A student submits text and/or a link (file upload and the code
//! editor are later slices). One live submission per
//! (assignment, student): resubmitting updates the row, increments
//! `version`, refreshes the late flag from the deadline and clears
//! any previous grade, so a stale score never survives new content;
//! the audit log keeps the submit/resubmit/grade history. A score
//! above the assignment's `maxScore` is refused, and an unpublished
//! score/feedback is never returned to the student — staff always
//! see it, the student sees it only after `grades:publish`.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that read assignments/gradebook for the whole center.
/// TEACHER/TA are narrowed to assigned classes, STUDENT to enrolled
/// classes, by the scope check.
const ASSIGNMENT_MANAGER_ROLES: [&str; 3] =
    ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
const ASSIGNMENT_STAFF_ROLES: [&str; 2] = ["TEACHER", "TA"];
const MAX_TITLE_CHARS: usize = 200;
const MAX_DESCRIPTION_CHARS: usize = 5000;
const MAX_CONTENT_CHARS: usize = 20000;
const MAX_URL_CHARS: usize = 2048;
const MAX_FEEDBACK_CHARS: usize = 2000;
const DEFAULT_MAX_SCORE: f64 = 10.0;
const MAX_MAX_SCORE: f64 = 1000.0;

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

/// The caller's own submission, embedded in the assignment list for
/// a student. `score`/`feedback` stay null until the grades are
/// published, even when staff already graded the work.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MySubmission {
    pub id: String,
    pub content_text: Option<String>,
    pub content_url: Option<String>,
    /// 1 for the first submission, incremented on every resubmit.
    pub version: i32,
    /// Submitted after the assignment deadline.
    pub is_late: bool,
    pub submitted_at: String,
    /// Published score; null before publishing or before grading.
    pub score: Option<f64>,
    /// Published grader feedback; null before publishing.
    pub feedback: Option<String>,
    pub graded_at: Option<String>,
}

/// One class assignment. Staff receive submission/graded counts and
/// `mySubmission` null; a student receives their own submission and
/// zero counts, and only ever sees `published` assignments.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Assignment {
    pub id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub title: String,
    pub description: Option<String>,
    /// `draft` (staff only) or `published` (visible to students).
    pub status: String,
    /// Score scale: a grade must be between 0 and this value.
    pub max_score: f64,
    pub due_at: Option<String>,
    /// Whether submitting after `dueAt` is accepted (flagged late).
    pub allow_late: bool,
    /// Whether scores are visible to students yet.
    pub grades_published: bool,
    pub grades_published_at: Option<String>,
    pub submission_count: i64,
    pub graded_count: i64,
    pub my_submission: Option<MySubmission>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateAssignmentRequest {
    pub title: String,
    pub description: Option<String>,
    /// Score scale, greater than 0 and at most 1000; default 10.
    pub max_score: Option<f64>,
    /// Deadline as an ISO-8601 timestamp with offset; omit for none.
    pub due_at: Option<String>,
    /// Accept late submissions (flagged); default true.
    pub allow_late: Option<bool>,
    /// `draft` or `published`; default `published`.
    pub status: Option<String>,
}

/// Partial update: omit a field to keep it; explicit `null` clears
/// `description`/`dueAt`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAssignmentRequest {
    pub title: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub description: Option<Option<String>>,
    pub max_score: Option<f64>,
    #[serde(default, deserialize_with = "double_option")]
    pub due_at: Option<Option<String>>,
    pub allow_late: Option<bool>,
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListAssignmentsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// Student submission: text and/or a link, at least one of them.
/// Resubmitting replaces the content, increments `version` and
/// clears any previous grade.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubmitAssignmentRequest {
    pub content_text: Option<String>,
    /// `http://` or `https://` link to the work.
    pub content_url: Option<String>,
}

/// One student row of an assignment's submission sheet. Students
/// who have not submitted yet appear with the submission fields
/// null, so staff see who is missing instead of only who submitted.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SubmissionEntry {
    pub submission_id: Option<String>,
    pub student_user_id: String,
    pub student_name: String,
    pub student_email: String,
    /// `active`, `completed` or `withdrawn` enrollment state.
    pub enrollment_status: String,
    pub content_text: Option<String>,
    pub content_url: Option<String>,
    pub version: Option<i32>,
    pub is_late: Option<bool>,
    pub submitted_at: Option<String>,
    pub score: Option<f64>,
    pub feedback: Option<String>,
    pub graded_by_name: Option<String>,
    pub graded_at: Option<String>,
}

/// The submission sheet of one assignment: every actively enrolled
/// student (plus withdrawn students who already submitted),
/// unpaginated because the sheet is the grading unit and a class
/// holds at most 500 seats.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AssignmentSubmissions {
    pub assignment_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub title: String,
    pub status: String,
    pub max_score: f64,
    pub due_at: Option<String>,
    pub grades_published: bool,
    pub total_students: i64,
    pub submitted_count: i64,
    pub graded_count: i64,
    pub late_count: i64,
    pub entries: Vec<SubmissionEntry>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GradeSubmissionRequest {
    /// Score between 0 and the assignment's `maxScore`, two decimals.
    pub score: f64,
    /// Grader feedback; omit or empty clears the previous feedback.
    pub feedback: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublishGradesRequest {
    /// True publishes scores to students, false hides them again.
    pub published: bool,
}

/// One assignment column of the gradebook.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GradebookAssignment {
    pub id: String,
    pub title: String,
    pub max_score: f64,
    pub due_at: Option<String>,
    pub grades_published: bool,
}

/// One score cell. For a student an unpublished score reads as null
/// (submitted still shows), exactly like an ungraded submission.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GradebookCell {
    pub assignment_id: String,
    pub submitted: bool,
    pub is_late: Option<bool>,
    pub score: Option<f64>,
}

/// One student row of the gradebook. A student only ever receives
/// their own row; staff receive every actively enrolled student
/// (plus withdrawn students who submitted something).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GradebookRow {
    pub student_user_id: String,
    pub student_name: String,
    pub student_email: String,
    pub cells: Vec<GradebookCell>,
    /// Mean of score/maxScore over visible graded cells, percent
    /// with two decimals; null when nothing visible is graded.
    pub average_percent: Option<f64>,
}

/// Minimal class gradebook: published assignments as columns,
/// students as rows. Draft assignments never appear here.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ClassGradebook {
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub assignments: Vec<GradebookAssignment>,
    pub rows: Vec<GradebookRow>,
}

// ---------------------------------------------------------------------
// Pure validation and scope decisions
// ---------------------------------------------------------------------

/// How far a caller reaches into one class.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ClassReach {
    /// Manager role: the whole center.
    Center,
    /// TEACHER/TA assigned to the class.
    Assigned,
    /// STUDENT actively enrolled in the class.
    Enrolled,
}

/// Whether the caller is assigned to the class, as a two-variant
/// enum instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallerAssignment {
    Assigned,
    NotAssigned,
}

/// Whether the caller is actively enrolled, as a two-variant enum.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallerEnrollment {
    Enrolled,
    NotEnrolled,
}

fn class_reach(
    roles: &[String],
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
) -> Option<ClassReach> {
    if roles
        .iter()
        .any(|role| ASSIGNMENT_MANAGER_ROLES.contains(&role.as_str()))
    {
        Some(ClassReach::Center)
    } else if assignment == CallerAssignment::Assigned
        && roles
            .iter()
            .any(|role| ASSIGNMENT_STAFF_ROLES.contains(&role.as_str()))
    {
        Some(ClassReach::Assigned)
    } else if enrollment == CallerEnrollment::Enrolled && roles.iter().any(|role| role == "STUDENT")
    {
        Some(ClassReach::Enrolled)
    } else {
        None
    }
}

/// Staff reach (center or assigned) for writes and submission
/// sheets; a student reach never qualifies, even when the account
/// also holds a staff role without the class assignment.
fn staff_reach(reach: Option<ClassReach>) -> Option<ClassReach> {
    match reach {
        Some(ClassReach::Center | ClassReach::Assigned) => reach,
        _ => None,
    }
}

fn clean_text(
    raw: Option<String>,
    max_chars: usize,
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) => {
            let value = value.trim();
            if value.is_empty() {
                Ok(None)
            } else if value.chars().count() > max_chars {
                Err(ApiError::validation(field))
            } else {
                Ok(Some(value.to_string()))
            }
        }
    }
}

fn validate_title(raw: &str) -> Result<String, ApiError> {
    let title = raw.trim();
    if title.is_empty()
        || title.chars().count() > MAX_TITLE_CHARS
        || title.chars().any(char::is_control)
    {
        return Err(ApiError::validation(
            "title must be between 1 and 200 characters.",
        ));
    }
    Ok(title.to_string())
}

fn validate_max_score(raw: Option<f64>) -> Result<f64, ApiError> {
    let max_score = raw.unwrap_or(DEFAULT_MAX_SCORE);
    if !max_score.is_finite() || max_score <= 0.0 || max_score > MAX_MAX_SCORE {
        return Err(ApiError::validation(
            "maxScore must be greater than 0 and at most 1000.",
        ));
    }
    Ok(round_two_decimals(max_score))
}

fn validate_status(raw: Option<&str>) -> Result<String, ApiError> {
    match raw.map(str::trim) {
        None | Some("published") => Ok("published".to_string()),
        Some("draft") => Ok("draft".to_string()),
        Some(_) => Err(ApiError::validation("status must be draft or published.")),
    }
}

/// Shape check for an ISO-8601 timestamp with offset
/// (`2026-12-20T23:59:00+07:00` or `...Z`). PostgreSQL parses the
/// value for storage and deadline math; this only rejects shapes
/// that cannot be a deadline before they reach the database cast.
fn validate_due_at(raw: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(value) = clean_text(raw, 40, "dueAt must be an ISO-8601 timestamp.")? else {
        return Ok(None);
    };
    if !is_iso_timestamp(&value) {
        return Err(ApiError::validation(
            "dueAt must be an ISO-8601 timestamp with offset.",
        ));
    }
    Ok(Some(value))
}

fn is_iso_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    // YYYY-MM-DDTHH:MM with optional :SS, then Z or +HH:MM / -HH:MM.
    if bytes.len() < 17 {
        return false;
    }
    let digit = |index: usize| bytes.get(index).is_some_and(u8::is_ascii_digit);
    let shape = digit(0)
        && digit(1)
        && digit(2)
        && digit(3)
        && bytes.get(4) == Some(&b'-')
        && digit(5)
        && digit(6)
        && bytes.get(7) == Some(&b'-')
        && digit(8)
        && digit(9)
        && bytes.get(10) == Some(&b'T')
        && digit(11)
        && digit(12)
        && bytes.get(13) == Some(&b':')
        && digit(14)
        && digit(15);
    if !shape {
        return false;
    }
    let rest = &value[16..];
    let rest = rest.strip_prefix(':').map_or(rest, |after_colon| {
        // Optional seconds: exactly two digits before the offset.
        if after_colon.len() >= 2 && after_colon.as_bytes()[..2].iter().all(u8::is_ascii_digit) {
            &after_colon[2..]
        } else {
            rest
        }
    });
    if rest == "Z" {
        return true;
    }
    let offset = rest.as_bytes();
    offset.len() == 6
        && matches!(offset.first(), Some(b'+' | b'-'))
        && offset.get(1).is_some_and(u8::is_ascii_digit)
        && offset.get(2).is_some_and(u8::is_ascii_digit)
        && offset.get(3) == Some(&b':')
        && offset.get(4).is_some_and(u8::is_ascii_digit)
        && offset.get(5).is_some_and(u8::is_ascii_digit)
}

fn round_two_decimals(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// One validated assignment payload, ready to store.
struct ValidatedAssignment {
    title: String,
    description: Option<String>,
    max_score: f64,
    due_at: Option<String>,
    allow_late: bool,
    status: String,
}

fn validate_create_assignment(
    request: CreateAssignmentRequest,
) -> Result<ValidatedAssignment, ApiError> {
    Ok(ValidatedAssignment {
        title: validate_title(&request.title)?,
        description: clean_text(
            request.description,
            MAX_DESCRIPTION_CHARS,
            "description must be at most 5000 characters.",
        )?,
        max_score: validate_max_score(request.max_score)?,
        due_at: validate_due_at(request.due_at)?,
        allow_late: request.allow_late.unwrap_or(true),
        status: validate_status(request.status.as_deref())?,
    })
}

/// One validated submission payload: text and/or link, at least one.
struct ValidatedSubmission {
    content_text: Option<String>,
    content_url: Option<String>,
}

fn validate_submission(request: SubmitAssignmentRequest) -> Result<ValidatedSubmission, ApiError> {
    let content_text = clean_text(
        request.content_text,
        MAX_CONTENT_CHARS,
        "contentText must be at most 20000 characters.",
    )?;
    let content_url = clean_text(
        request.content_url,
        MAX_URL_CHARS,
        "contentUrl must be at most 2048 characters.",
    )?;
    if let Some(url) = &content_url {
        let valid_scheme = url.starts_with("http://") || url.starts_with("https://");
        if !valid_scheme || url.chars().any(char::is_control) || url.contains(char::is_whitespace) {
            return Err(ApiError::validation(
                "contentUrl must be an http:// or https:// link.",
            ));
        }
    }
    if content_text.is_none() && content_url.is_none() {
        return Err(ApiError::validation(
            "contentText or contentUrl is required.",
        ));
    }
    Ok(ValidatedSubmission {
        content_text,
        content_url,
    })
}

/// Late assessment at submit time: no deadline is never late,
/// submitting at or before the deadline is on time, afterwards the
/// submission is late (accepted only when the assignment allows
/// late work, enforced by `submission_gate`).
fn is_late_submission(seconds_after_due: Option<i64>) -> bool {
    matches!(seconds_after_due, Some(seconds) if seconds > 0)
}

/// Whether late work is accepted, as a two-variant enum.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LatePolicy {
    Allowed,
    Refused,
}

/// Pure submission gate once scope is settled: a draft assignment
/// takes no submissions (students never see it, so this also reads
/// as not-found for them), a cancelled class takes none either, and
/// past-deadline work is refused when late submissions are off.
fn submission_gate(
    assignment_status: &str,
    class_status: &str,
    late_policy: LatePolicy,
    seconds_after_due: Option<i64>,
) -> Result<(), ApiError> {
    if assignment_status != "published" {
        return Err(assignment_not_found());
    }
    if class_status == "cancelled" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Class was cancelled.",
        ));
    }
    if late_policy == LatePolicy::Refused && is_late_submission(seconds_after_due) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ASSIGNMENT_DEADLINE_PASSED",
            "The assignment deadline has passed and late submissions are closed.",
        ));
    }
    Ok(())
}

/// Score gate: finite, at least 0, at most the assignment scale.
/// Stored with two decimals like the NUMERIC(6,2) column.
fn validate_score(score: f64, max_score: f64) -> Result<f64, ApiError> {
    if !score.is_finite() || score < 0.0 {
        return Err(ApiError::validation("score must be at least 0."));
    }
    let score = round_two_decimals(score);
    if score > max_score {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "GRADE_OUT_OF_RANGE",
            "Score must not exceed the assignment max score.",
        ));
    }
    Ok(score)
}

/// Whether grades are published to students, as a two-variant enum.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GradeVisibility {
    Published,
    Unpublished,
}

/// The score a viewer may see: staff always, a student only after
/// publishing. This is the single masking rule every student-facing
/// read goes through.
fn visible_score(
    reach: ClassReach,
    visibility: GradeVisibility,
    score: Option<f64>,
) -> Option<f64> {
    match (reach, visibility) {
        (ClassReach::Enrolled, GradeVisibility::Unpublished) => None,
        _ => score,
    }
}

/// Mean percentage over visible graded cells (score / maxScore),
/// two decimals; null when no visible cell is graded.
fn average_percent(cells: &[(f64, f64)]) -> Option<f64> {
    if cells.is_empty() {
        return None;
    }
    let total: f64 = cells
        .iter()
        .map(|(score, max_score)| score / max_score * 100.0)
        .sum();
    let count = f64::from(u32::try_from(cells.len()).unwrap_or(u32::MAX));
    Some(round_two_decimals(total / count))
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

fn class_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CLASS_NOT_FOUND",
        "Class was not found.",
    )
}

fn assignment_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "ASSIGNMENT_NOT_FOUND",
        "Assignment was not found.",
    )
}

fn submission_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SUBMISSION_NOT_FOUND",
        "Submission was not found.",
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

/// One live class of the center plus the caller's relation to it.
struct ClassScope {
    class_id: String,
    class_code: String,
    class_name: String,
    status: String,
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
}

async fn load_class_scope(
    pool: &sqlx::PgPool,
    center_id: &str,
    class_id: &str,
    caller_user_id: &str,
) -> Result<ClassScope, ApiError> {
    if uuid::Uuid::parse_str(class_id).is_err() {
        return Err(class_not_found());
    }
    let row = sqlx::query(
        "SELECT c.id::text AS class_id, c.code AS class_code, \
             c.name AS class_name, c.status, \
             COALESCE(c.teacher_id = $3::uuid \
                 OR c.assistant_id = $3::uuid, false) AS caller_assigned, \
             EXISTS( \
                 SELECT 1 FROM enrollments e \
                 WHERE e.class_id = c.id AND e.student_id = $3::uuid \
                   AND e.status = 'active' AND e.deleted_at IS NULL) \
                 AS caller_enrolled \
         FROM classes c \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL",
    )
    .bind(class_id)
    .bind(center_id)
    .bind(caller_user_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(class_not_found());
    };
    Ok(ClassScope {
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        status: row.try_get("status")?,
        assignment: if row.try_get::<bool, _>("caller_assigned")? {
            CallerAssignment::Assigned
        } else {
            CallerAssignment::NotAssigned
        },
        enrollment: if row.try_get::<bool, _>("caller_enrolled")? {
            CallerEnrollment::Enrolled
        } else {
            CallerEnrollment::NotEnrolled
        },
    })
}

/// One live assignment with its class and the caller's relation to
/// that class, plus the deadline distance for the submission gate.
struct AssignmentScope {
    assignment_id: String,
    class_id: String,
    class_code: String,
    class_name: String,
    class_status: String,
    title: String,
    status: String,
    max_score: f64,
    due_at: Option<String>,
    allow_late: bool,
    grades_published: bool,
    seconds_after_due: Option<i64>,
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
}

async fn load_assignment_scope(
    pool: &sqlx::PgPool,
    center_id: &str,
    assignment_id: &str,
    caller_user_id: &str,
) -> Result<AssignmentScope, ApiError> {
    if uuid::Uuid::parse_str(assignment_id).is_err() {
        return Err(assignment_not_found());
    }
    let row = sqlx::query(
        "SELECT a.id::text AS assignment_id, a.class_id::text AS class_id, \
             c.code AS class_code, c.name AS class_name, \
             c.status AS class_status, a.title, a.status, \
             a.max_score::float8 AS max_score, a.due_at::text AS due_at, \
             a.allow_late, a.grades_published, \
             CASE WHEN a.due_at IS NULL THEN NULL \
                  ELSE floor(extract(epoch FROM (now() - a.due_at)))::bigint \
             END AS seconds_after_due, \
             COALESCE(c.teacher_id = $3::uuid \
                 OR c.assistant_id = $3::uuid, false) AS caller_assigned, \
             EXISTS( \
                 SELECT 1 FROM enrollments e \
                 WHERE e.class_id = c.id AND e.student_id = $3::uuid \
                   AND e.status = 'active' AND e.deleted_at IS NULL) \
                 AS caller_enrolled \
         FROM assignments a \
         JOIN classes c ON c.id = a.class_id \
         WHERE a.id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL AND c.deleted_at IS NULL",
    )
    .bind(assignment_id)
    .bind(center_id)
    .bind(caller_user_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(assignment_not_found());
    };
    Ok(AssignmentScope {
        assignment_id: row.try_get("assignment_id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        class_status: row.try_get("class_status")?,
        title: row.try_get("title")?,
        status: row.try_get("status")?,
        max_score: row.try_get("max_score")?,
        due_at: row.try_get("due_at")?,
        allow_late: row.try_get("allow_late")?,
        grades_published: row.try_get("grades_published")?,
        seconds_after_due: row.try_get("seconds_after_due")?,
        assignment: if row.try_get::<bool, _>("caller_assigned")? {
            CallerAssignment::Assigned
        } else {
            CallerAssignment::NotAssigned
        },
        enrollment: if row.try_get::<bool, _>("caller_enrolled")? {
            CallerEnrollment::Enrolled
        } else {
            CallerEnrollment::NotEnrolled
        },
    })
}

impl AssignmentScope {
    fn reach(&self, roles: &[String]) -> Option<ClassReach> {
        class_reach(roles, self.assignment, self.enrollment)
    }
}

/// Reads one assignment row in list shape, masking the caller's own
/// score/feedback while grades are unpublished.
async fn load_assignment(
    pool: &sqlx::PgPool,
    center_id: &str,
    assignment_id: &str,
    caller_user_id: &str,
    reach: ClassReach,
) -> Result<Assignment, ApiError> {
    let row = sqlx::query(
        "SELECT a.id::text AS id, a.class_id::text AS class_id, \
             c.code AS class_code, c.name AS class_name, a.title, \
             a.description, a.status, a.max_score::float8 AS max_score, \
             a.due_at::text AS due_at, a.allow_late, a.grades_published, \
             a.grades_published_at::text AS grades_published_at, \
             (SELECT count(*) FROM assignment_submissions s \
              WHERE s.assignment_id = a.id AND s.deleted_at IS NULL) \
                 AS submission_count, \
             (SELECT count(*) FROM assignment_submissions s \
              WHERE s.assignment_id = a.id AND s.deleted_at IS NULL \
                AND s.score IS NOT NULL) AS graded_count, \
             u.full_name AS created_by_name, \
             a.created_at::text AS created_at, \
             a.updated_at::text AS updated_at, \
             m.id::text AS my_id, m.content_text AS my_content_text, \
             m.content_url AS my_content_url, m.version AS my_version, \
             m.is_late AS my_is_late, m.submitted_at::text AS my_submitted_at, \
             m.score::float8 AS my_score, m.feedback AS my_feedback, \
             m.graded_at::text AS my_graded_at \
         FROM assignments a \
         JOIN classes c ON c.id = a.class_id \
         LEFT JOIN users u ON u.id = a.created_by \
         LEFT JOIN assignment_submissions m \
             ON m.assignment_id = a.id AND m.student_id = $3::uuid \
            AND m.deleted_at IS NULL \
         WHERE a.id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL AND c.deleted_at IS NULL",
    )
    .bind(assignment_id)
    .bind(center_id)
    .bind(caller_user_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(assignment_not_found());
    };
    assignment_from_row(&row, reach)
}

fn assignment_from_row(
    row: &sqlx::postgres::PgRow,
    reach: ClassReach,
) -> Result<Assignment, ApiError> {
    let grades_published: bool = row.try_get("grades_published")?;
    let visibility = if grades_published {
        GradeVisibility::Published
    } else {
        GradeVisibility::Unpublished
    };
    let my_submission = match row.try_get::<Option<String>, _>("my_id")? {
        None => None,
        Some(id) => {
            let score = visible_score(reach, visibility, row.try_get("my_score")?);
            Some(MySubmission {
                id,
                content_text: row.try_get("my_content_text")?,
                content_url: row.try_get("my_content_url")?,
                version: row.try_get("my_version")?,
                is_late: row.try_get("my_is_late")?,
                submitted_at: row.try_get("my_submitted_at")?,
                score,
                // Feedback follows the score's visibility exactly.
                feedback: if reach != ClassReach::Enrolled
                    || visibility == GradeVisibility::Published
                {
                    row.try_get("my_feedback")?
                } else {
                    None
                },
                graded_at: if visibility == GradeVisibility::Published
                    || reach != ClassReach::Enrolled
                {
                    row.try_get("my_graded_at")?
                } else {
                    None
                },
            })
        }
    };
    let staff = reach != ClassReach::Enrolled;
    Ok(Assignment {
        id: row.try_get("id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        status: row.try_get("status")?,
        max_score: row.try_get("max_score")?,
        due_at: row.try_get("due_at")?,
        allow_late: row.try_get("allow_late")?,
        grades_published,
        grades_published_at: row.try_get("grades_published_at")?,
        // Counts are staff information; a student sees zeroes.
        submission_count: if staff {
            row.try_get("submission_count")?
        } else {
            0
        },
        graded_count: if staff {
            row.try_get("graded_count")?
        } else {
            0
        },
        my_submission,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

// ---------------------------------------------------------------------
// Assignment endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/classes/{id}/assignments` — assignments of one
/// class; a student only sees published ones with their own
/// submission embedded.
#[utoipa::path(
    get,
    path = "/api/v1/classes/{id}/assignments",
    tag = "assignments",
    description = "Assignments of one class, newest deadline first; TEACHER/TA only assigned classes, STUDENT only enrolled classes and published assignments with their own submission (score hidden until grades are published). Requires permission assignments:read.",
    params(("id" = String, Path, description = "Class id (UUID)"), ListAssignmentsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of class assignments", body = Envelope<Vec<Assignment>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_assignments(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Query(query): Query<ListAssignmentsQuery>,
) -> Result<Json<Envelope<Vec<Assignment>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "assignments:read").await?;
    let center_id = require_center(&caller)?;
    let class = load_class_scope(&state.pool, &center_id, &class_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    let Some(reach) = class_reach(&roles, class.assignment, class.enrollment) else {
        return Err(class_not_found());
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let student_only = reach == ClassReach::Enrolled;
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM assignments a \
         WHERE a.class_id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL \
           AND (NOT $3 OR a.status = 'published')",
    )
    .bind(&class.class_id)
    .bind(&center_id)
    .bind(student_only)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(
        "SELECT a.id::text AS id, a.class_id::text AS class_id, \
             c.code AS class_code, c.name AS class_name, a.title, \
             a.description, a.status, a.max_score::float8 AS max_score, \
             a.due_at::text AS due_at, a.allow_late, a.grades_published, \
             a.grades_published_at::text AS grades_published_at, \
             (SELECT count(*) FROM assignment_submissions s \
              WHERE s.assignment_id = a.id AND s.deleted_at IS NULL) \
                 AS submission_count, \
             (SELECT count(*) FROM assignment_submissions s \
              WHERE s.assignment_id = a.id AND s.deleted_at IS NULL \
                AND s.score IS NOT NULL) AS graded_count, \
             u.full_name AS created_by_name, \
             a.created_at::text AS created_at, \
             a.updated_at::text AS updated_at, \
             m.id::text AS my_id, m.content_text AS my_content_text, \
             m.content_url AS my_content_url, m.version AS my_version, \
             m.is_late AS my_is_late, m.submitted_at::text AS my_submitted_at, \
             m.score::float8 AS my_score, m.feedback AS my_feedback, \
             m.graded_at::text AS my_graded_at \
         FROM assignments a \
         JOIN classes c ON c.id = a.class_id \
         LEFT JOIN users u ON u.id = a.created_by \
         LEFT JOIN assignment_submissions m \
             ON m.assignment_id = a.id AND m.student_id = $4::uuid \
            AND m.deleted_at IS NULL \
         WHERE a.class_id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL \
           AND (NOT $3 OR a.status = 'published') \
         ORDER BY a.due_at DESC NULLS LAST, a.created_at DESC \
         LIMIT $5 OFFSET $6",
    )
    .bind(&class.class_id)
    .bind(&center_id)
    .bind(student_only)
    .bind(caller.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(assignment_from_row(row, reach)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `POST /api/v1/classes/{id}/assignments` — create an assignment
/// for one class; TEACHER only own classes.
#[utoipa::path(
    post,
    path = "/api/v1/classes/{id}/assignments",
    tag = "assignments",
    description = "Create an assignment for one class with title, optional description, max score scale (default 10), optional deadline, late policy and draft/published status; TEACHER only own classes, a cancelled class refuses. Requires permission assignments:create.",
    params(("id" = String, Path, description = "Class id (UUID)")),
    request_body = CreateAssignmentRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Created assignment", body = Envelope<Assignment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_assignment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Json(request): Json<CreateAssignmentRequest>,
) -> Result<Json<Envelope<Assignment>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "assignments:create").await?;
    let center_id = require_center(&caller)?;
    let validated = validate_create_assignment(request)?;
    let class = load_class_scope(&state.pool, &center_id, &class_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    let Some(reach) = staff_reach(class_reach(&roles, class.assignment, class.enrollment)) else {
        return Err(class_not_found());
    };
    if class.status == "cancelled" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Class was cancelled.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    let assignment_id: String = sqlx::query_scalar(
        "INSERT INTO assignments \
             (center_id, class_id, title, description, status, max_score, \
              due_at, allow_late, created_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::numeric, \
                 $7::timestamptz, $8, $9::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&class.class_id)
    .bind(&validated.title)
    .bind(validated.description.as_deref())
    .bind(&validated.status)
    .bind(validated.max_score)
    .bind(validated.due_at.as_deref())
    .bind(validated.allow_late)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "assignment.created",
        "assignment",
        &assignment_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_assignment(
            &state.pool,
            &center_id,
            &assignment_id,
            caller.user_id(),
            reach,
        )
        .await?,
    ))
}

/// `PUT /api/v1/assignments/{id}` — partial update of one
/// assignment; TEACHER only own classes. Lowering `maxScore` below
/// an existing grade is refused so stored scores stay in scale.
#[utoipa::path(
    put,
    path = "/api/v1/assignments/{id}",
    tag = "assignments",
    description = "Partially update an assignment (title, description, max score, deadline, late policy, draft/published); TEACHER only own classes, lowering maxScore below an existing grade is refused. Requires permission assignments:update.",
    params(("id" = String, Path, description = "Assignment id (UUID)")),
    request_body = UpdateAssignmentRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated assignment", body = Envelope<Assignment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_assignment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(assignment_id): Path<String>,
    Json(request): Json<UpdateAssignmentRequest>,
) -> Result<Json<Envelope<Assignment>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "assignments:update").await?;
    let center_id = require_center(&caller)?;
    let scope =
        load_assignment_scope(&state.pool, &center_id, &assignment_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    let Some(reach) = staff_reach(scope.reach(&roles)) else {
        return Err(assignment_not_found());
    };
    // Merge the patch over the stored row.
    let current = load_assignment(
        &state.pool,
        &center_id,
        &scope.assignment_id,
        caller.user_id(),
        reach,
    )
    .await?;
    let title = match &request.title {
        None => current.title.clone(),
        Some(raw) => validate_title(raw)?,
    };
    let description = match request.description {
        None => current.description.clone(),
        Some(raw) => clean_text(
            raw,
            MAX_DESCRIPTION_CHARS,
            "description must be at most 5000 characters.",
        )?,
    };
    let max_score = match request.max_score {
        None => current.max_score,
        Some(raw) => validate_max_score(Some(raw))?,
    };
    let due_at = match request.due_at {
        None => current.due_at.clone(),
        Some(raw) => validate_due_at(raw)?,
    };
    let allow_late = request.allow_late.unwrap_or(current.allow_late);
    let status = match request.status {
        None => current.status.clone(),
        Some(raw) => validate_status(Some(&raw))?,
    };
    let mut tx = state.pool.begin().await?;
    // Serialize against grading so the scale check and the update
    // cannot interleave with a grade written on the old scale.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("assignment:{}", scope.assignment_id))
        .execute(&mut *tx)
        .await?;
    let highest_grade: Option<f64> = sqlx::query_scalar(
        "SELECT max(score)::float8 FROM assignment_submissions \
         WHERE assignment_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&scope.assignment_id)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(highest) = highest_grade {
        if max_score < highest {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "GRADE_OUT_OF_RANGE",
                "maxScore must not be lower than an existing grade.",
            ));
        }
    }
    sqlx::query(
        "UPDATE assignments SET title = $3, description = $4, status = $5, \
             max_score = $6::numeric, due_at = $7::timestamptz, \
             allow_late = $8, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&scope.assignment_id)
    .bind(&center_id)
    .bind(&title)
    .bind(description.as_deref())
    .bind(&status)
    .bind(max_score)
    .bind(due_at.as_deref())
    .bind(allow_late)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "assignment.updated",
        "assignment",
        &scope.assignment_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_assignment(
            &state.pool,
            &center_id,
            &scope.assignment_id,
            caller.user_id(),
            reach,
        )
        .await?,
    ))
}

// ---------------------------------------------------------------------
// Submission and grading endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/assignments/{id}/submissions` — the caller submits
/// or resubmits their own work; there is no student id field, so
/// submitting for a classmate is impossible by construction.
#[utoipa::path(
    post,
    path = "/api/v1/assignments/{id}/submissions",
    tag = "assignments",
    description = "Submit or resubmit the caller's own work (text and/or link) for a published assignment of a class they are actively enrolled in; resubmitting increments version, refreshes the late flag and clears any previous grade. Past-deadline work is flagged late or refused when late submissions are closed. Requires permission submissions:create.",
    params(("id" = String, Path, description = "Assignment id (UUID)")),
    request_body = SubmitAssignmentRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Assignment with the caller's submission", body = Envelope<Assignment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn submit_assignment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(assignment_id): Path<String>,
    Json(request): Json<SubmitAssignmentRequest>,
) -> Result<Json<Envelope<Assignment>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "submissions:create").await?;
    let center_id = require_center(&caller)?;
    let validated = validate_submission(request)?;
    let scope =
        load_assignment_scope(&state.pool, &center_id, &assignment_id, caller.user_id()).await?;
    // Only an actively enrolled student submits; staff and students
    // of other classes see the same not-found as a missing record.
    if scope.enrollment != CallerEnrollment::Enrolled {
        return Err(assignment_not_found());
    }
    submission_gate(
        &scope.status,
        &scope.class_status,
        if scope.allow_late {
            LatePolicy::Allowed
        } else {
            LatePolicy::Refused
        },
        scope.seconds_after_due,
    )?;
    let is_late = is_late_submission(scope.seconds_after_due);
    let mut tx = state.pool.begin().await?;
    // Serialize concurrent submits of the same student so the
    // version counter and the unique live row stay consistent.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!(
            "submission:{}:{}",
            scope.assignment_id,
            caller.user_id()
        ))
        .execute(&mut *tx)
        .await?;
    let existing_version: Option<i32> = sqlx::query_scalar(
        "SELECT version FROM assignment_submissions \
         WHERE assignment_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&scope.assignment_id)
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    let submission_id: String = sqlx::query_scalar(
        "INSERT INTO assignment_submissions \
             (center_id, class_id, assignment_id, student_id, \
              content_text, content_url, is_late) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, $7) \
         ON CONFLICT (assignment_id, student_id) WHERE deleted_at IS NULL \
         DO UPDATE SET content_text = EXCLUDED.content_text, \
             content_url = EXCLUDED.content_url, \
             version = assignment_submissions.version + 1, \
             is_late = EXCLUDED.is_late, submitted_at = now(), \
             score = NULL, feedback = NULL, graded_by = NULL, \
             graded_at = NULL, updated_at = now() \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&scope.class_id)
    .bind(&scope.assignment_id)
    .bind(caller.user_id())
    .bind(validated.content_text.as_deref())
    .bind(validated.content_url.as_deref())
    .bind(is_late)
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        if existing_version.is_some() {
            "submission.resubmitted"
        } else {
            "submission.submitted"
        },
        "assignment_submission",
        &submission_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_assignment(
            &state.pool,
            &center_id,
            &scope.assignment_id,
            caller.user_id(),
            ClassReach::Enrolled,
        )
        .await?,
    ))
}

/// `GET /api/v1/assignments/{id}/submissions` — the submission
/// sheet for staff; TEACHER/TA only assigned classes.
#[utoipa::path(
    get,
    path = "/api/v1/assignments/{id}/submissions",
    tag = "assignments",
    description = "Submission sheet of one assignment: actively enrolled students with their submission, late flag and grade (null fields when not submitted), plus submitted/graded/late counts; TEACHER/TA only assigned classes. Requires permission submissions:read.",
    params(("id" = String, Path, description = "Assignment id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Assignment submission sheet", body = Envelope<AssignmentSubmissions>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_submissions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(assignment_id): Path<String>,
) -> Result<Json<Envelope<AssignmentSubmissions>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "submissions:read").await?;
    let center_id = require_center(&caller)?;
    let scope =
        load_assignment_scope(&state.pool, &center_id, &assignment_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if staff_reach(scope.reach(&roles)).is_none() {
        return Err(assignment_not_found());
    }
    let rows = sqlx::query(
        "SELECT u.id::text AS student_user_id, u.full_name AS student_name, \
             u.email AS student_email, \
             COALESCE(e.status, 'withdrawn') AS enrollment_status, \
             s.id::text AS submission_id, s.content_text, s.content_url, \
             s.version, s.is_late, s.submitted_at::text AS submitted_at, \
             s.score::float8 AS score, s.feedback, \
             g.full_name AS graded_by_name, \
             s.graded_at::text AS graded_at \
         FROM users u \
         LEFT JOIN LATERAL ( \
             SELECT status FROM enrollments \
             WHERE class_id = $1::uuid AND student_id = u.id \
               AND deleted_at IS NULL \
             ORDER BY (status = 'active') DESC, enrolled_at DESC \
             LIMIT 1) e ON true \
         LEFT JOIN assignment_submissions s \
             ON s.assignment_id = $2::uuid AND s.student_id = u.id \
            AND s.deleted_at IS NULL \
         LEFT JOIN users g ON g.id = s.graded_by \
         WHERE u.center_id = $3::uuid \
           AND (e.status = 'active' OR s.id IS NOT NULL) \
         ORDER BY u.full_name, u.email",
    )
    .bind(&scope.class_id)
    .bind(&scope.assignment_id)
    .bind(&center_id)
    .fetch_all(&state.pool)
    .await?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in &rows {
        entries.push(SubmissionEntry {
            submission_id: row.try_get("submission_id")?,
            student_user_id: row.try_get("student_user_id")?,
            student_name: row.try_get("student_name")?,
            student_email: row.try_get("student_email")?,
            enrollment_status: row.try_get("enrollment_status")?,
            content_text: row.try_get("content_text")?,
            content_url: row.try_get("content_url")?,
            version: row.try_get("version")?,
            is_late: row.try_get("is_late")?,
            submitted_at: row.try_get("submitted_at")?,
            score: row.try_get("score")?,
            feedback: row.try_get("feedback")?,
            graded_by_name: row.try_get("graded_by_name")?,
            graded_at: row.try_get("graded_at")?,
        });
    }
    let count = |predicate: &dyn Fn(&SubmissionEntry) -> bool| {
        i64::try_from(entries.iter().filter(|entry| predicate(entry)).count()).unwrap_or(i64::MAX)
    };
    Ok(Envelope::ok(AssignmentSubmissions {
        assignment_id: scope.assignment_id,
        class_id: scope.class_id,
        class_code: scope.class_code,
        class_name: scope.class_name,
        title: scope.title,
        status: scope.status,
        max_score: scope.max_score,
        due_at: scope.due_at,
        grades_published: scope.grades_published,
        total_students: i64::try_from(entries.len()).unwrap_or(i64::MAX),
        submitted_count: count(&|entry| entry.submission_id.is_some()),
        graded_count: count(&|entry| entry.score.is_some()),
        late_count: count(&|entry| entry.is_late == Some(true)),
        entries,
    }))
}

/// `PUT /api/v1/submissions/{id}/grade` — grade one submission;
/// TEACHER/TA only assigned classes, score within the scale.
#[utoipa::path(
    put,
    path = "/api/v1/submissions/{id}/grade",
    tag = "assignments",
    description = "Grade one submission with a score between 0 and the assignment maxScore plus optional feedback; TEACHER/TA only assigned classes. The student sees the grade only after grades are published. Requires permission grades:update.",
    params(("id" = String, Path, description = "Submission id (UUID)")),
    request_body = GradeSubmissionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Graded submission entry", body = Envelope<SubmissionEntry>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn grade_submission(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(submission_id): Path<String>,
    Json(request): Json<GradeSubmissionRequest>,
) -> Result<Json<Envelope<SubmissionEntry>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "grades:update").await?;
    let center_id = require_center(&caller)?;
    if uuid::Uuid::parse_str(&submission_id).is_err() {
        return Err(submission_not_found());
    }
    let feedback = clean_text(
        request.feedback,
        MAX_FEEDBACK_CHARS,
        "feedback must be at most 2000 characters.",
    )?;
    // Resolve the submission's assignment first so the class scope
    // check runs before any score validation leaks the scale.
    let assignment_id: Option<String> = sqlx::query_scalar(
        "SELECT assignment_id::text FROM assignment_submissions \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&submission_id)
    .bind(&center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(assignment_id) = assignment_id else {
        return Err(submission_not_found());
    };
    let scope =
        load_assignment_scope(&state.pool, &center_id, &assignment_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if staff_reach(scope.reach(&roles)).is_none() {
        return Err(submission_not_found());
    }
    let graded_score = validate_score(request.score, scope.max_score)?;
    let mut tx = state.pool.begin().await?;
    // Same advisory lock as assignment update, so a grade and a
    // maxScore change cannot interleave into an out-of-scale score.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("assignment:{}", scope.assignment_id))
        .execute(&mut *tx)
        .await?;
    let updated: Option<String> = sqlx::query_scalar(
        "UPDATE assignment_submissions \
         SET score = $3::numeric, feedback = $4, \
             graded_by = $5::uuid, graded_at = now(), updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL \
         RETURNING id::text",
    )
    .bind(&submission_id)
    .bind(&center_id)
    .bind(graded_score)
    .bind(feedback.as_deref())
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    if updated.is_none() {
        return Err(submission_not_found());
    }
    let row = sqlx::query(
        "SELECT s.id::text AS submission_id, \
             u.id::text AS student_user_id, u.full_name AS student_name, \
             u.email AS student_email, \
             COALESCE(e.status, 'withdrawn') AS enrollment_status, \
             s.content_text, s.content_url, s.version, s.is_late, \
             s.submitted_at::text AS submitted_at, \
             s.score::float8 AS score, s.feedback, \
             g.full_name AS graded_by_name, \
             s.graded_at::text AS graded_at \
         FROM assignment_submissions s \
         JOIN users u ON u.id = s.student_id \
         LEFT JOIN LATERAL ( \
             SELECT status FROM enrollments \
             WHERE class_id = s.class_id AND student_id = s.student_id \
               AND deleted_at IS NULL \
             ORDER BY (status = 'active') DESC, enrolled_at DESC \
             LIMIT 1) e ON true \
         LEFT JOIN users g ON g.id = s.graded_by \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL",
    )
    .bind(&submission_id)
    .bind(&center_id)
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "submission.graded",
        "assignment_submission",
        &submission_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(SubmissionEntry {
        submission_id: row.try_get("submission_id")?,
        student_user_id: row.try_get("student_user_id")?,
        student_name: row.try_get("student_name")?,
        student_email: row.try_get("student_email")?,
        enrollment_status: row.try_get("enrollment_status")?,
        content_text: row.try_get("content_text")?,
        content_url: row.try_get("content_url")?,
        version: row.try_get("version")?,
        is_late: row.try_get("is_late")?,
        submitted_at: row.try_get("submitted_at")?,
        score: row.try_get("score")?,
        feedback: row.try_get("feedback")?,
        graded_by_name: row.try_get("graded_by_name")?,
        graded_at: row.try_get("graded_at")?,
    }))
}

/// `POST /api/v1/assignments/{id}/publish-grades` — publish or hide
/// the grades of one assignment; TEACHER only own classes, TA
/// grades but never publishes (RBAC matrix 3.6).
#[utoipa::path(
    post,
    path = "/api/v1/assignments/{id}/publish-grades",
    tag = "assignments",
    description = "Publish or unpublish the grades of one assignment; students see scores and feedback only while published. TEACHER only own classes. Requires permission grades:publish.",
    params(("id" = String, Path, description = "Assignment id (UUID)")),
    request_body = PublishGradesRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Assignment with the new publish state", body = Envelope<Assignment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn publish_grades(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(assignment_id): Path<String>,
    Json(request): Json<PublishGradesRequest>,
) -> Result<Json<Envelope<Assignment>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "grades:publish").await?;
    let center_id = require_center(&caller)?;
    let scope =
        load_assignment_scope(&state.pool, &center_id, &assignment_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    let Some(reach) = staff_reach(scope.reach(&roles)) else {
        return Err(assignment_not_found());
    };
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE assignments \
         SET grades_published = $3, \
             grades_published_at = CASE WHEN $3 THEN now() ELSE NULL END, \
             updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&scope.assignment_id)
    .bind(&center_id)
    .bind(request.published)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        if request.published {
            "assignment.grades_published"
        } else {
            "assignment.grades_unpublished"
        },
        "assignment",
        &scope.assignment_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_assignment(
            &state.pool,
            &center_id,
            &scope.assignment_id,
            caller.user_id(),
            reach,
        )
        .await?,
    ))
}

/// `GET /api/v1/classes/{id}/gradebook` — minimal gradebook of one
/// class; a student receives only their own row with published
/// scores.
#[utoipa::path(
    get,
    path = "/api/v1/classes/{id}/gradebook",
    tag = "assignments",
    description = "Minimal gradebook of one class: published assignments as columns, students as rows with submitted/late/score cells and average percent over visible graded cells. TEACHER/TA only assigned classes; STUDENT only their own row and published scores. Requires permission gradebook:read.",
    params(("id" = String, Path, description = "Class id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Class gradebook", body = Envelope<ClassGradebook>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_gradebook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
) -> Result<Json<Envelope<ClassGradebook>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "gradebook:read").await?;
    let center_id = require_center(&caller)?;
    let class = load_class_scope(&state.pool, &center_id, &class_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    let Some(reach) = class_reach(&roles, class.assignment, class.enrollment) else {
        return Err(class_not_found());
    };
    let assignment_rows = sqlx::query(
        "SELECT id::text AS id, title, max_score::float8 AS max_score, \
             due_at::text AS due_at, grades_published \
         FROM assignments \
         WHERE class_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL AND status = 'published' \
         ORDER BY due_at ASC NULLS LAST, created_at ASC",
    )
    .bind(&class.class_id)
    .bind(&center_id)
    .fetch_all(&state.pool)
    .await?;
    let mut assignments = Vec::with_capacity(assignment_rows.len());
    for row in &assignment_rows {
        assignments.push(GradebookAssignment {
            id: row.try_get("id")?,
            title: row.try_get("title")?,
            max_score: row.try_get("max_score")?,
            due_at: row.try_get("due_at")?,
            grades_published: row.try_get("grades_published")?,
        });
    }
    // A student row set is exactly themselves; staff get the roster.
    let student_rows = sqlx::query(
        "SELECT u.id::text AS student_user_id, u.full_name AS student_name, \
             u.email AS student_email \
         FROM users u \
         LEFT JOIN LATERAL ( \
             SELECT status FROM enrollments \
             WHERE class_id = $1::uuid AND student_id = u.id \
               AND deleted_at IS NULL \
             ORDER BY (status = 'active') DESC, enrolled_at DESC \
             LIMIT 1) e ON true \
         WHERE u.center_id = $2::uuid \
           AND (CASE WHEN $3::uuid IS NULL \
                     THEN e.status = 'active' \
                          OR EXISTS( \
                              SELECT 1 FROM assignment_submissions s \
                              JOIN assignments a ON a.id = s.assignment_id \
                              WHERE s.class_id = $1::uuid \
                                AND s.student_id = u.id \
                                AND s.deleted_at IS NULL \
                                AND a.deleted_at IS NULL \
                                AND a.status = 'published') \
                     ELSE u.id = $3::uuid END) \
         ORDER BY u.full_name, u.email",
    )
    .bind(&class.class_id)
    .bind(&center_id)
    .bind(if reach == ClassReach::Enrolled {
        Some(caller.user_id())
    } else {
        None
    })
    .fetch_all(&state.pool)
    .await?;
    let submission_rows = sqlx::query(
        "SELECT s.assignment_id::text AS assignment_id, \
             s.student_id::text AS student_user_id, s.is_late, \
             s.score::float8 AS score \
         FROM assignment_submissions s \
         JOIN assignments a ON a.id = s.assignment_id \
         WHERE s.class_id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL AND a.deleted_at IS NULL \
           AND a.status = 'published'",
    )
    .bind(&class.class_id)
    .bind(&center_id)
    .fetch_all(&state.pool)
    .await?;
    // (assignment, student) -> (is_late, score); one live row each.
    let mut cells_by_key: std::collections::HashMap<(String, String), (bool, Option<f64>)> =
        std::collections::HashMap::with_capacity(submission_rows.len());
    for row in &submission_rows {
        cells_by_key.insert(
            (
                row.try_get::<String, _>("assignment_id")?,
                row.try_get::<String, _>("student_user_id")?,
            ),
            (row.try_get("is_late")?, row.try_get("score")?),
        );
    }
    let mut rows = Vec::with_capacity(student_rows.len());
    for student in &student_rows {
        let student_user_id: String = student.try_get("student_user_id")?;
        let mut cells = Vec::with_capacity(assignments.len());
        let mut graded: Vec<(f64, f64)> = Vec::new();
        for assignment in &assignments {
            let found = cells_by_key.get(&(assignment.id.clone(), student_user_id.clone()));
            let visibility = if assignment.grades_published {
                GradeVisibility::Published
            } else {
                GradeVisibility::Unpublished
            };
            let score = visible_score(reach, visibility, found.and_then(|cell| cell.1));
            if let Some(score) = score {
                graded.push((score, assignment.max_score));
            }
            cells.push(GradebookCell {
                assignment_id: assignment.id.clone(),
                submitted: found.is_some(),
                is_late: found.map(|cell| cell.0),
                score,
            });
        }
        rows.push(GradebookRow {
            student_user_id,
            student_name: student.try_get("student_name")?,
            student_email: student.try_get("student_email")?,
            average_percent: average_percent(&graded),
            cells,
        });
    }
    Ok(Envelope::ok(ClassGradebook {
        class_id: class.class_id,
        class_code: class.class_code,
        class_name: class.class_name,
        assignments,
        rows,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn class_reach_scopes_managers_staff_and_students() {
        use CallerAssignment::{Assigned, NotAssigned};
        use CallerEnrollment::{Enrolled, NotEnrolled};
        // Managers reach the whole center without assignment.
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"] {
            assert_eq!(
                class_reach(&roles(&[role]), NotAssigned, NotEnrolled),
                Some(ClassReach::Center)
            );
        }
        // Teacher/TA only their assigned class (IDOR guard).
        for role in ["TEACHER", "TA"] {
            assert_eq!(
                class_reach(&roles(&[role]), Assigned, NotEnrolled),
                Some(ClassReach::Assigned)
            );
            assert_eq!(class_reach(&roles(&[role]), NotAssigned, NotEnrolled), None);
        }
        // Student only a class they are actively enrolled in.
        assert_eq!(
            class_reach(&roles(&["STUDENT"]), NotAssigned, Enrolled),
            Some(ClassReach::Enrolled)
        );
        assert_eq!(
            class_reach(&roles(&["STUDENT"]), NotAssigned, NotEnrolled),
            None
        );
        // Parent/examiner/platform scopes are not granted in this slice.
        for role in ["PARENT", "EXAMINER", "PLATFORM_ADMIN"] {
            assert_eq!(class_reach(&roles(&[role]), Assigned, Enrolled), None);
        }
        // A student reach never qualifies as staff reach.
        assert_eq!(staff_reach(Some(ClassReach::Enrolled)), None);
        assert_eq!(
            staff_reach(Some(ClassReach::Assigned)),
            Some(ClassReach::Assigned)
        );
        assert_eq!(staff_reach(None), None);
    }

    #[test]
    fn late_submission_derives_from_deadline() {
        assert!(!is_late_submission(None));
        assert!(!is_late_submission(Some(-3600)));
        assert!(!is_late_submission(Some(0)));
        assert!(is_late_submission(Some(1)));
        assert!(is_late_submission(Some(86_400)));
    }

    #[test]
    fn submission_gate_blocks_draft_cancelled_and_closed_late() {
        assert!(submission_gate("published", "ongoing", LatePolicy::Allowed, Some(60)).is_ok());
        assert!(submission_gate("published", "ongoing", LatePolicy::Refused, Some(-60)).is_ok());
        assert!(submission_gate("published", "ongoing", LatePolicy::Refused, None).is_ok());
        assert_eq!(
            submission_gate("draft", "ongoing", LatePolicy::Allowed, None)
                .unwrap_err()
                .code,
            "ASSIGNMENT_NOT_FOUND"
        );
        assert_eq!(
            submission_gate("published", "cancelled", LatePolicy::Allowed, None)
                .unwrap_err()
                .code,
            "INVALID_STATE_TRANSITION"
        );
        assert_eq!(
            submission_gate("published", "ongoing", LatePolicy::Refused, Some(1))
                .unwrap_err()
                .code,
            "ASSIGNMENT_DEADLINE_PASSED"
        );
    }

    #[test]
    fn score_must_fit_the_assignment_scale() {
        assert_eq!(validate_score(0.0, 10.0).unwrap(), 0.0);
        assert_eq!(validate_score(10.0, 10.0).unwrap(), 10.0);
        assert_eq!(validate_score(8.555, 10.0).unwrap(), 8.56);
        assert_eq!(
            validate_score(10.01, 10.0).unwrap_err().code,
            "GRADE_OUT_OF_RANGE"
        );
        assert_eq!(
            validate_score(101.0, 100.0).unwrap_err().code,
            "GRADE_OUT_OF_RANGE"
        );
        assert!(validate_score(-0.5, 10.0).is_err());
        assert!(validate_score(f64::NAN, 10.0).is_err());
        assert!(validate_score(f64::INFINITY, 10.0).is_err());
    }

    #[test]
    fn unpublished_score_is_hidden_from_student_only() {
        assert_eq!(
            visible_score(
                ClassReach::Enrolled,
                GradeVisibility::Unpublished,
                Some(9.0)
            ),
            None
        );
        assert_eq!(
            visible_score(ClassReach::Enrolled, GradeVisibility::Published, Some(9.0)),
            Some(9.0)
        );
        assert_eq!(
            visible_score(
                ClassReach::Assigned,
                GradeVisibility::Unpublished,
                Some(9.0)
            ),
            Some(9.0)
        );
        assert_eq!(
            visible_score(ClassReach::Center, GradeVisibility::Unpublished, None),
            None
        );
    }

    #[test]
    fn assignment_payload_validation() {
        let valid = validate_create_assignment(CreateAssignmentRequest {
            title: "  Bài tập 1  ".to_string(),
            description: Some("  Làm bài  ".to_string()),
            max_score: None,
            due_at: Some("2026-12-20T23:59:00+07:00".to_string()),
            allow_late: None,
            status: None,
        })
        .unwrap();
        assert_eq!(valid.title, "Bài tập 1");
        assert_eq!(valid.max_score, 10.0);
        assert!(valid.allow_late);
        assert_eq!(valid.status, "published");

        let base = |title: &str| CreateAssignmentRequest {
            title: title.to_string(),
            description: None,
            max_score: None,
            due_at: None,
            allow_late: None,
            status: None,
        };
        assert!(validate_create_assignment(base("")).is_err());
        assert!(validate_create_assignment(base(&"x".repeat(MAX_TITLE_CHARS + 1))).is_err());
        let mut bad_scale = base("Bài");
        bad_scale.max_score = Some(0.0);
        assert!(validate_create_assignment(bad_scale).is_err());
        let mut bad_due = base("Bài");
        bad_due.due_at = Some("20/12/2026".to_string());
        assert!(validate_create_assignment(bad_due).is_err());
        let mut bad_status = base("Bài");
        bad_status.status = Some("archived".to_string());
        assert!(validate_create_assignment(bad_status).is_err());
        assert!(is_iso_timestamp("2026-12-20T23:59Z"));
        assert!(is_iso_timestamp("2026-12-20T23:59:30-05:00"));
        assert!(!is_iso_timestamp("2026-12-20 23:59:00+07:00"));
        assert!(!is_iso_timestamp("2026-12-20T23:59:00"));
    }

    #[test]
    fn submission_needs_text_or_http_link() {
        let text_only = validate_submission(SubmitAssignmentRequest {
            content_text: Some("  Bài làm  ".to_string()),
            content_url: None,
        })
        .unwrap();
        assert_eq!(text_only.content_text.as_deref(), Some("Bài làm"));
        assert!(validate_submission(SubmitAssignmentRequest {
            content_text: None,
            content_url: Some("https://example.com/bai-lam".to_string()),
        })
        .is_ok());
        assert!(validate_submission(SubmitAssignmentRequest {
            content_text: Some("   ".to_string()),
            content_url: None,
        })
        .is_err());
        assert!(validate_submission(SubmitAssignmentRequest {
            content_text: None,
            content_url: Some("javascript:alert(1)".to_string()),
        })
        .is_err());
        assert!(validate_submission(SubmitAssignmentRequest {
            content_text: None,
            content_url: Some("https://example.com/a b".to_string()),
        })
        .is_err());
    }

    #[test]
    fn average_percent_uses_visible_graded_cells() {
        assert_eq!(average_percent(&[]), None);
        assert_eq!(average_percent(&[(8.0, 10.0)]), Some(80.0));
        assert_eq!(average_percent(&[(8.0, 10.0), (45.0, 50.0)]), Some(85.0));
        assert_eq!(average_percent(&[(1.0, 3.0)]), Some(33.33));
    }
}
