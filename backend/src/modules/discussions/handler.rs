//! HTTP handlers for class Q&A / discussions (phase 4, issue #8).
//!
//! Tenant isolation mirrors assignments: the caller's `center_id`
//! scopes every read and write, another center's class or question
//! (or a soft-deleted one, or one outside the caller's
//! assignment/enrollment scope) answers the same
//! `CLASS_NOT_FOUND`/`QUESTION_NOT_FOUND` as a missing record, and
//! platform-level accounts are refused. RBAC matrix section 3.8:
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and `CLASS_COORDINATOR` reach
//! the whole center, `TEACHER`/`TA` only classes they teach or
//! assist, `STUDENT` only classes they are actively enrolled in;
//! `PARENT` and `EXAMINER` are not granted.
//!
//! Moderation (pin, close/reopen, deleting others' posts,
//! accepting an answer on someone else's question) needs the
//! `discussions:moderate` permission plus scope: center-wide for
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER`/`CLASS_COORDINATOR`, own class
//! for `TEACHER`. A TA answers in the assisted class but never
//! moderates, because TA verify-answer is still an open owner
//! question (matrix section 7). The question author may edit their
//! own open question, delete their own posts and accept an answer
//! to their own question under `discussions:create` alone.
//!
//! Status lifecycle: `open` -> `answered` on accept (back to
//! `open` on unaccept), either -> `closed` by a moderator, and
//! reopening returns to `answered` while an accepted answer is
//! set, else `open`. A closed question takes no new answers and
//! its accepted answer cannot change until reopened. There is no
//! realtime push or notification sending yet: clients read the
//! thread when they open it.
//!
//! The centralized Q&A inbox (migration 0026, feature 25) layers
//! staff dispatch on top of the same questions: a question may
//! carry lesson/timestamp and assignment context, managers and the
//! class teacher assign it to a TEACHER/TA of the center, the
//! handling workflow (open/assigned/answered/resolved/escalated)
//! is tracked separately from the discussion status, and the
//! first-response SLA deadline is two hours after creation.
//! Reusable answer snippets are a center library; answering from a
//! snippet copies its body into a normal answer under the existing
//! `discussions:create` scope check. The inbox is staff-only
//! (`qa-inbox:*` / `qa-snippets:*`); STUDENT/PARENT never enter it,
//! and a TA still never moderates or accepts on behalf of others.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::notifications::triggers;

/// Roles that reach discussions for the whole center. TEACHER/TA
/// are narrowed to assigned classes, STUDENT to enrolled classes,
/// by the scope check.
const DISCUSSION_MANAGER_ROLES: [&str; 3] =
    ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
const DISCUSSION_STAFF_ROLES: [&str; 2] = ["TEACHER", "TA"];
const MAX_TITLE_CHARS: usize = 200;
const MAX_BODY_CHARS: usize = 10_000;

#[expect(
    clippy::option_option,
    reason = "tri-state field: absent vs explicit null vs value"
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

/// One class question. `answerCount` counts live answers;
/// `acceptedAnswerId` names the accepted answer when one is set.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ClassQuestion {
    pub id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub author_id: String,
    pub author_name: String,
    pub title: String,
    pub body: String,
    /// `open`, `answered` (an answer is accepted) or `closed`.
    pub status: String,
    /// Pinned questions list first; only moderators pin.
    pub is_pinned: bool,
    pub accepted_answer_id: Option<String>,
    pub answer_count: i64,
    /// Course lesson the question is about, when linked.
    pub lesson_id: Option<String>,
    pub lesson_title: Option<String>,
    /// Video position in seconds the question refers to.
    pub lesson_timestamp_seconds: Option<i32>,
    /// Assignment of the same class the question is about.
    pub assignment_id: Option<String>,
    pub assignment_title: Option<String>,
    /// Staff member dispatched to handle the question.
    pub assignee_id: Option<String>,
    pub assignee_name: Option<String>,
    /// Staff handling workflow: `open`, `assigned`, `answered`,
    /// `resolved` or `escalated` (separate from `status`).
    pub handling_status: String,
    /// First-response deadline: creation time plus two hours.
    pub sla_due_at: String,
    /// Past the SLA deadline and not yet answered/resolved.
    pub is_overdue: bool,
    pub assigned_at: Option<String>,
    pub resolved_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One answer in a question thread.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ClassAnswer {
    pub id: String,
    pub question_id: String,
    pub author_id: String,
    pub author_name: String,
    pub body: String,
    /// The accepted resolution of the question; at most one.
    pub is_accepted: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// One question with its answers, accepted answer first, then
/// chronological.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct QuestionDetail {
    pub question: ClassQuestion,
    pub answers: Vec<ClassAnswer>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateQuestionRequest {
    pub title: String,
    pub body: String,
    /// Optional lesson of the class course the question is about.
    pub lesson_id: Option<String>,
    /// Video position in seconds; requires `lessonId`.
    pub lesson_timestamp_seconds: Option<i32>,
    /// Optional assignment of the same class.
    pub assignment_id: Option<String>,
}

/// Partial update. The author edits `title`/`body` while the
/// question is open; a moderator sets `isPinned` and `status`
/// (`closed` to close, `open` to reopen).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateQuestionRequest {
    pub title: Option<String>,
    pub body: Option<String>,
    pub is_pinned: Option<bool>,
    /// `closed` or `open` (reopen); `answered` is set only by
    /// accepting an answer.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListQuestionsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `open`, `answered` or `closed`.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateAnswerRequest {
    pub body: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAnswerRequest {
    pub body: String,
}

/// Accept one answer as the resolution, or send an explicit
/// `null` to unaccept. Omitting the field is a validation error so
/// an empty body never clears the accepted answer by accident.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AcceptAnswerRequest {
    #[serde(default, deserialize_with = "double_option")]
    pub answer_id: Option<Option<String>>,
}

/// Inbox filters for staff; every filter only narrows the caller's
/// own inbox scope (manager center-wide, TEACHER/TA own classes or
/// questions assigned to them).
#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListInboxQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `open`, `assigned`, `answered`, `resolved` or `escalated`.
    pub handling_status: Option<String>,
    pub assignee_id: Option<String>,
    pub class_id: Option<String>,
    /// `true` keeps only questions past the two-hour SLA deadline
    /// that are not answered/resolved yet.
    pub overdue: Option<bool>,
    /// `true` keeps only questions assigned to the caller.
    pub assigned_to_me: Option<bool>,
}

/// Assign or reassign a question; send an explicit `null` to
/// unassign. Omitting the field is a validation error.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssignQuestionRequest {
    #[serde(default, deserialize_with = "double_option")]
    pub assignee_id: Option<Option<String>>,
}

/// Move a question through the handling workflow.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateHandlingStatusRequest {
    /// `open`, `assigned`, `answered`, `resolved` or `escalated`.
    pub handling_status: String,
}

/// One reusable answer snippet of the center library.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AnswerSnippet {
    pub id: String,
    pub title: String,
    pub body: String,
    pub created_by_id: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SnippetRequest {
    pub title: String,
    pub body: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListSnippetsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Case-insensitive substring match on title and body.
    pub search: Option<String>,
}

/// Answer a question from a snippet; `body` optionally replaces the
/// snippet text for this answer only (the snippet is unchanged).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AnswerFromSnippetRequest {
    pub snippet_id: String,
    pub body: Option<String>,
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

/// The caller's staffing relation to the class. Teacher and
/// assistant are distinct because only the teacher moderates.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallerAssignment {
    Teacher,
    Assistant,
    NotAssigned,
}

/// Whether the caller is actively enrolled, as a two-variant enum.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallerEnrollment {
    Enrolled,
    NotEnrolled,
}

/// Whether the caller holds `discussions:moderate`, as a
/// two-variant enum instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ModeratePermission {
    Granted,
    NotGranted,
}

/// Whether the caller authored the post in question.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Authorship {
    Author,
    NotAuthor,
}

/// Whether the caller may moderate this class's discussions, as a
/// two-variant enum.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Moderation {
    Moderator,
    NotModerator,
}

fn class_reach(
    roles: &[String],
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
) -> Option<ClassReach> {
    if roles
        .iter()
        .any(|role| DISCUSSION_MANAGER_ROLES.contains(&role.as_str()))
    {
        Some(ClassReach::Center)
    } else if assignment != CallerAssignment::NotAssigned
        && roles
            .iter()
            .any(|role| DISCUSSION_STAFF_ROLES.contains(&role.as_str()))
    {
        Some(ClassReach::Assigned)
    } else if enrollment == CallerEnrollment::Enrolled && roles.iter().any(|role| role == "STUDENT")
    {
        Some(ClassReach::Enrolled)
    } else {
        None
    }
}

/// Moderation needs the permission and scope: managers moderate
/// the whole center, a TEACHER only the class they teach. A TA
/// never moderates in this slice (no permission is seeded, and
/// the assistant relation does not qualify even if a grant is
/// added later without revisiting this rule).
fn moderation(
    roles: &[String],
    assignment: CallerAssignment,
    permission: ModeratePermission,
) -> Moderation {
    if permission != ModeratePermission::Granted {
        return Moderation::NotModerator;
    }
    let manager = roles
        .iter()
        .any(|role| DISCUSSION_MANAGER_ROLES.contains(&role.as_str()));
    let own_class_teacher =
        assignment == CallerAssignment::Teacher && roles.iter().any(|role| role == "TEACHER");
    if manager || own_class_teacher {
        Moderation::Moderator
    } else {
        Moderation::NotModerator
    }
}

/// Accepting (or unaccepting) an answer: the question author, or
/// a moderator of the class.
fn can_accept(authorship: Authorship, moderation: Moderation) -> bool {
    authorship == Authorship::Author || moderation == Moderation::Moderator
}

/// Deleting a post: its author, or a moderator of the class.
fn can_delete(authorship: Authorship, moderation: Moderation) -> bool {
    authorship == Authorship::Author || moderation == Moderation::Moderator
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

fn validate_body(raw: &str) -> Result<String, ApiError> {
    let body = raw.trim();
    if body.is_empty() || body.chars().count() > MAX_BODY_CHARS {
        return Err(ApiError::validation(
            "body must be between 1 and 10000 characters.",
        ));
    }
    Ok(body.to_string())
}

/// Optional status filter for the question list.
fn validate_status_filter(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(status @ ("open" | "answered" | "closed")) => Ok(Some(status.to_string())),
        Some(_) => Err(ApiError::validation(
            "status must be open, answered or closed.",
        )),
    }
}

fn question_closed() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "QUESTION_CLOSED",
        "Question is closed.",
    )
}

/// Gate for asking in a class: a cancelled class takes no new
/// questions, mirroring assignments.
fn ask_gate(class_status: &str) -> Result<(), ApiError> {
    if class_status == "cancelled" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Class was cancelled.",
        ));
    }
    Ok(())
}

/// Gate for answering: a closed question and a cancelled class
/// both take no new answers.
fn answer_gate(question_status: &str, class_status: &str) -> Result<(), ApiError> {
    if question_status == "closed" {
        return Err(question_closed());
    }
    ask_gate(class_status)
}

/// Whether a question currently records an accepted answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AcceptedAnswer {
    Present,
    Absent,
}

/// Status a reopened question returns to: `answered` while an
/// accepted answer is still recorded, else `open`.
fn reopened_status(accepted: AcceptedAnswer) -> &'static str {
    match accepted {
        AcceptedAnswer::Present => "answered",
        AcceptedAnswer::Absent => "open",
    }
}

// ---------------------------------------------------------------------
// Q&A inbox pure decisions
// ---------------------------------------------------------------------

const HANDLING_STATUSES: [&str; 5] = ["open", "assigned", "answered", "resolved", "escalated"];
/// First-response SLA: two hours from creation (migration 0026
/// stamps `sla_due_at`; this constant documents the same rule for
/// the overdue decision below).
const SLA_FIRST_RESPONSE_SECONDS: i32 = 2 * 60 * 60;

fn validate_handling_status(raw: &str) -> Result<String, ApiError> {
    let status = raw.trim();
    if HANDLING_STATUSES.contains(&status) {
        Ok(status.to_string())
    } else {
        Err(ApiError::validation(
            "handlingStatus must be open, assigned, answered, resolved or escalated.",
        ))
    }
}

fn validate_handling_filter(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(status) => validate_handling_status(status).map(Some),
    }
}

/// Whether the first-response SLA is breached: past the deadline
/// while nobody has answered or resolved the question yet. An
/// answered question stops the clock even before it is resolved.
fn sla_overdue(handling_status: &str, seconds_until_due: i64) -> bool {
    seconds_until_due < 0 && !matches!(handling_status, "answered" | "resolved")
}

/// Allowed handling transitions. `assigned` additionally requires
/// an assignee (assign through the assign endpoint, which stamps
/// `assigned_at`); moving to `open` unassigns. Same-status is an
/// idempotent no-op.
/// Whether a question currently has a dispatched assignee.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AssigneePresence {
    Present,
    Absent,
}

impl AssigneePresence {
    fn of(assignee_id: Option<&str>) -> Self {
        if assignee_id.is_some() {
            Self::Present
        } else {
            Self::Absent
        }
    }
}

/// Whether the caller is the dispatched assignee.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AssigneeRelation {
    Assignee,
    NotAssignee,
}

/// Whether the caller created the snippet.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CreatorRelation {
    Creator,
    NotCreator,
}

fn handling_transition_allowed(from: &str, to: &str, assignee: AssigneePresence) -> bool {
    if from == to {
        return true;
    }
    if to == "assigned" && assignee == AssigneePresence::Absent {
        return false;
    }
    matches!(
        (from, to),
        ("open", "assigned" | "escalated" | "resolved")
            | ("assigned", "open" | "answered" | "escalated" | "resolved")
            | ("answered", "open" | "assigned" | "escalated" | "resolved")
            | ("resolved", "open" | "assigned" | "escalated")
            | ("escalated", "open" | "assigned" | "answered" | "resolved")
    )
}

fn is_manager(roles: &[String]) -> bool {
    roles
        .iter()
        .any(|role| DISCUSSION_MANAGER_ROLES.contains(&role.as_str()))
}

fn is_teaching_staff(roles: &[String]) -> bool {
    roles
        .iter()
        .any(|role| DISCUSSION_STAFF_ROLES.contains(&role.as_str()))
}

/// Inbox reach for one question: managers see the whole center,
/// TEACHER/TA only questions of classes they teach/assist or
/// questions dispatched to them. STUDENT/PARENT never reach the
/// staff inbox.
fn inbox_reach(roles: &[String], assignment: CallerAssignment, relation: AssigneeRelation) -> bool {
    is_manager(roles)
        || (is_teaching_staff(roles)
            && (assignment != CallerAssignment::NotAssigned
                || relation == AssigneeRelation::Assignee))
}

/// Dispatch rights: managers center-wide, a TEACHER only for their
/// own class (matrix 3.8 `inbox:delegate`). A TA never assigns.
fn can_assign(roles: &[String], assignment: CallerAssignment) -> bool {
    is_manager(roles)
        || (assignment == CallerAssignment::Teacher && roles.iter().any(|role| role == "TEACHER"))
}

/// An assignee must be an active TEACHER or TA of the same center;
/// the center/activity part is checked in SQL, the role part here.
fn assignee_roles_eligible(roles: &[String]) -> bool {
    is_teaching_staff(roles)
}

/// Snippet library management: managers manage the whole center
/// library, a TEACHER only snippets they created. TA reads and
/// uses snippets but does not manage them.
fn can_manage_snippet(roles: &[String], relation: CreatorRelation) -> bool {
    is_manager(roles)
        || (relation == CreatorRelation::Creator && roles.iter().any(|role| role == "TEACHER"))
}

/// Handling status after a staff answer lands: an open, assigned
/// or escalated question counts as answered; resolved stays.
fn handling_after_staff_answer(current: &str) -> &'static str {
    match current {
        "resolved" => "resolved",
        _ => "answered",
    }
}

/// Handling status when acceptance is cleared or a closed question
/// reopens: back to the assignee when one is dispatched, else open.
fn handling_after_reopen(assignee: AssigneePresence) -> &'static str {
    if assignee == AssigneePresence::Present {
        "assigned"
    } else {
        "open"
    }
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

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn class_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CLASS_NOT_FOUND",
        "Class was not found.",
    )
}

fn question_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "QUESTION_NOT_FOUND",
        "Question was not found.",
    )
}

fn snippet_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SNIPPET_NOT_FOUND",
        "Answer snippet was not found.",
    )
}

fn user_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "USER_NOT_FOUND",
        "User was not found.",
    )
}

fn answer_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "ANSWER_NOT_FOUND",
        "Answer was not found.",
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

/// Whether the caller's roles currently grant
/// `discussions:moderate`. Checked per request like every other
/// permission, so revoking the grant takes effect immediately.
async fn caller_moderate_permission(
    state: &AppState,
    caller: &Authorized,
) -> Result<ModeratePermission, ApiError> {
    let granted = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS( \
             SELECT 1 FROM user_roles ur \
             JOIN role_permissions rp ON rp.role_id = ur.role_id \
             JOIN permissions p ON p.id = rp.permission_id \
             WHERE ur.user_id = $1::uuid AND p.code = 'discussions:moderate')",
    )
    .bind(caller.user_id())
    .fetch_one(&state.pool)
    .await?;
    Ok(if granted {
        ModeratePermission::Granted
    } else {
        ModeratePermission::NotGranted
    })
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

impl CallerAssignment {
    fn from_row(row: &sqlx::postgres::PgRow) -> Result<Self, ApiError> {
        Ok(if row.try_get::<bool, _>("caller_is_teacher")? {
            Self::Teacher
        } else if row.try_get::<bool, _>("caller_is_assistant")? {
            Self::Assistant
        } else {
            Self::NotAssigned
        })
    }
}

impl CallerEnrollment {
    fn from_row(row: &sqlx::postgres::PgRow) -> Result<Self, ApiError> {
        Ok(if row.try_get::<bool, _>("caller_enrolled")? {
            Self::Enrolled
        } else {
            Self::NotEnrolled
        })
    }
}

/// One live class of the center plus the caller's relation to it.
struct ClassScope {
    class_id: String,
    course_id: String,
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
        "SELECT c.id::text AS class_id, c.course_id::text AS course_id, c.status, \
             COALESCE(c.teacher_id = $3::uuid, false) AS caller_is_teacher, \
             COALESCE(c.assistant_id = $3::uuid, false) AS caller_is_assistant, \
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
        course_id: row.try_get("course_id")?,
        status: row.try_get("status")?,
        assignment: CallerAssignment::from_row(&row)?,
        enrollment: CallerEnrollment::from_row(&row)?,
    })
}

/// One live question with its class and the caller's relation to
/// that class.
struct QuestionScope {
    question_id: String,
    class_id: String,
    class_status: String,
    author_id: String,
    status: String,
    accepted_answer_id: Option<String>,
    assignee_id: Option<String>,
    handling_status: String,
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
}

impl QuestionScope {
    fn reach(&self, roles: &[String], caller_user_id: &str) -> Option<ClassReach> {
        // A dispatched TEACHER/TA reaches the question even when
        // they do not staff its class, so assignment is actionable.
        if self.assignee_id.as_deref() == Some(caller_user_id) && is_teaching_staff(roles) {
            return Some(ClassReach::Assigned);
        }
        class_reach(roles, self.assignment, self.enrollment)
    }

    fn is_assignee(&self, caller_user_id: &str) -> bool {
        self.assignee_id.as_deref() == Some(caller_user_id)
    }

    fn authorship(&self, caller_user_id: &str) -> Authorship {
        if self.author_id == caller_user_id {
            Authorship::Author
        } else {
            Authorship::NotAuthor
        }
    }
}

async fn load_question_scope(
    pool: &sqlx::PgPool,
    center_id: &str,
    question_id: &str,
    caller_user_id: &str,
) -> Result<QuestionScope, ApiError> {
    if uuid::Uuid::parse_str(question_id).is_err() {
        return Err(question_not_found());
    }
    let row = sqlx::query(
        "SELECT q.id::text AS question_id, q.class_id::text AS class_id, \
             c.status AS class_status, q.author_id::text AS author_id, \
             q.status, q.accepted_answer_id::text AS accepted_answer_id, \
             q.assignee_id::text AS assignee_id, q.handling_status, \
             COALESCE(c.teacher_id = $3::uuid, false) AS caller_is_teacher, \
             COALESCE(c.assistant_id = $3::uuid, false) AS caller_is_assistant, \
             EXISTS( \
                 SELECT 1 FROM enrollments e \
                 WHERE e.class_id = c.id AND e.student_id = $3::uuid \
                   AND e.status = 'active' AND e.deleted_at IS NULL) \
                 AS caller_enrolled \
         FROM class_questions q \
         JOIN classes c ON c.id = q.class_id \
         WHERE q.id = $1::uuid AND q.center_id = $2::uuid \
           AND q.deleted_at IS NULL AND c.deleted_at IS NULL",
    )
    .bind(question_id)
    .bind(center_id)
    .bind(caller_user_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(question_not_found());
    };
    Ok(QuestionScope {
        question_id: row.try_get("question_id")?,
        class_id: row.try_get("class_id")?,
        class_status: row.try_get("class_status")?,
        author_id: row.try_get("author_id")?,
        status: row.try_get("status")?,
        accepted_answer_id: row.try_get("accepted_answer_id")?,
        assignee_id: row.try_get("assignee_id")?,
        handling_status: row.try_get("handling_status")?,
        assignment: CallerAssignment::from_row(&row)?,
        enrollment: CallerEnrollment::from_row(&row)?,
    })
}

/// One live answer with its question and the caller's relation to
/// the class.
struct AnswerScope {
    answer_id: String,
    question_id: String,
    author_id: String,
    question_status: String,
    question_accepted_answer_id: Option<String>,
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
}

impl AnswerScope {
    fn reach(&self, roles: &[String], _caller_user_id: &str) -> Option<ClassReach> {
        class_reach(roles, self.assignment, self.enrollment)
    }

    fn authorship(&self, caller_user_id: &str) -> Authorship {
        if self.author_id == caller_user_id {
            Authorship::Author
        } else {
            Authorship::NotAuthor
        }
    }
}

async fn load_answer_scope(
    pool: &sqlx::PgPool,
    center_id: &str,
    answer_id: &str,
    caller_user_id: &str,
) -> Result<AnswerScope, ApiError> {
    if uuid::Uuid::parse_str(answer_id).is_err() {
        return Err(answer_not_found());
    }
    let row = sqlx::query(
        "SELECT a.id::text AS answer_id, a.question_id::text AS question_id, \
             a.author_id::text AS author_id, q.status AS question_status, \
             q.accepted_answer_id::text AS question_accepted_answer_id, \
             COALESCE(c.teacher_id = $3::uuid, false) AS caller_is_teacher, \
             COALESCE(c.assistant_id = $3::uuid, false) AS caller_is_assistant, \
             EXISTS( \
                 SELECT 1 FROM enrollments e \
                 WHERE e.class_id = c.id AND e.student_id = $3::uuid \
                   AND e.status = 'active' AND e.deleted_at IS NULL) \
                 AS caller_enrolled \
         FROM class_answers a \
         JOIN class_questions q ON q.id = a.question_id \
         JOIN classes c ON c.id = a.class_id \
         WHERE a.id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL AND q.deleted_at IS NULL \
           AND c.deleted_at IS NULL",
    )
    .bind(answer_id)
    .bind(center_id)
    .bind(caller_user_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(answer_not_found());
    };
    Ok(AnswerScope {
        answer_id: row.try_get("answer_id")?,
        question_id: row.try_get("question_id")?,
        author_id: row.try_get("author_id")?,
        question_status: row.try_get("question_status")?,
        question_accepted_answer_id: row.try_get("question_accepted_answer_id")?,
        assignment: CallerAssignment::from_row(&row)?,
        enrollment: CallerEnrollment::from_row(&row)?,
    })
}

const QUESTION_COLUMNS: &str = "q.id::text AS id, q.class_id::text AS class_id, \
     c.code AS class_code, c.name AS class_name, \
     q.author_id::text AS author_id, u.full_name AS author_name, \
     q.title, q.body, q.status, q.is_pinned, \
     q.accepted_answer_id::text AS accepted_answer_id, \
     (SELECT count(*) FROM class_answers a \
      WHERE a.question_id = q.id AND a.deleted_at IS NULL) \
         AS answer_count, \
     q.lesson_id::text AS lesson_id, l.title AS lesson_title, \
     q.lesson_timestamp_seconds, \
     q.assignment_id::text AS assignment_id, asg.title AS assignment_title, \
     q.assignee_id::text AS assignee_id, au.full_name AS assignee_name, \
     q.handling_status, q.sla_due_at::text AS sla_due_at, \
     floor(extract(epoch FROM (q.sla_due_at - now())))::bigint \
         AS seconds_until_sla_due, \
     q.assigned_at::text AS assigned_at, \
     q.resolved_at::text AS resolved_at, \
     q.created_at::text AS created_at, q.updated_at::text AS updated_at";

/// Joins every `QUESTION_COLUMNS` query needs for the context and
/// assignee names.
const QUESTION_JOINS: &str = "JOIN classes c ON c.id = q.class_id \
     JOIN users u ON u.id = q.author_id \
     LEFT JOIN course_lessons l ON l.id = q.lesson_id AND l.deleted_at IS NULL \
     LEFT JOIN assignments asg ON asg.id = q.assignment_id AND asg.deleted_at IS NULL \
     LEFT JOIN users au ON au.id = q.assignee_id";

fn question_from_row(row: &sqlx::postgres::PgRow) -> Result<ClassQuestion, ApiError> {
    let handling_status: String = row.try_get("handling_status")?;
    let seconds_until_sla_due: i64 = row.try_get("seconds_until_sla_due")?;
    Ok(ClassQuestion {
        id: row.try_get("id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        author_id: row.try_get("author_id")?,
        author_name: row.try_get("author_name")?,
        title: row.try_get("title")?,
        body: row.try_get("body")?,
        status: row.try_get("status")?,
        is_pinned: row.try_get("is_pinned")?,
        accepted_answer_id: row.try_get("accepted_answer_id")?,
        answer_count: row.try_get("answer_count")?,
        lesson_id: row.try_get("lesson_id")?,
        lesson_title: row.try_get("lesson_title")?,
        lesson_timestamp_seconds: row.try_get("lesson_timestamp_seconds")?,
        assignment_id: row.try_get("assignment_id")?,
        assignment_title: row.try_get("assignment_title")?,
        assignee_id: row.try_get("assignee_id")?,
        assignee_name: row.try_get("assignee_name")?,
        is_overdue: sla_overdue(&handling_status, seconds_until_sla_due),
        handling_status,
        sla_due_at: row.try_get("sla_due_at")?,
        assigned_at: row.try_get("assigned_at")?,
        resolved_at: row.try_get("resolved_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_question(
    pool: &sqlx::PgPool,
    center_id: &str,
    question_id: &str,
) -> Result<ClassQuestion, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {QUESTION_COLUMNS} \
         FROM class_questions q {QUESTION_JOINS} \
         WHERE q.id = $1::uuid AND q.center_id = $2::uuid \
           AND q.deleted_at IS NULL AND c.deleted_at IS NULL"
    )))
    .bind(question_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(question_not_found());
    };
    question_from_row(&row)
}

async fn load_question_detail(
    pool: &sqlx::PgPool,
    center_id: &str,
    question_id: &str,
) -> Result<QuestionDetail, ApiError> {
    let question = load_question(pool, center_id, question_id).await?;
    let rows = sqlx::query(
        "SELECT a.id::text AS id, a.question_id::text AS question_id, \
             a.author_id::text AS author_id, u.full_name AS author_name, \
             a.body, a.is_accepted, \
             a.created_at::text AS created_at, \
             a.updated_at::text AS updated_at \
         FROM class_answers a \
         JOIN users u ON u.id = a.author_id \
         WHERE a.question_id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL \
         ORDER BY a.is_accepted DESC, a.created_at ASC",
    )
    .bind(question_id)
    .bind(center_id)
    .fetch_all(pool)
    .await?;
    let mut answers = Vec::with_capacity(rows.len());
    for row in &rows {
        answers.push(ClassAnswer {
            id: row.try_get("id")?,
            question_id: row.try_get("question_id")?,
            author_id: row.try_get("author_id")?,
            author_name: row.try_get("author_name")?,
            body: row.try_get("body")?,
            is_accepted: row.try_get("is_accepted")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        });
    }
    Ok(QuestionDetail { question, answers })
}

// ---------------------------------------------------------------------
// Question endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/classes/{id}/questions` — questions of one class,
/// pinned first, then newest.
#[utoipa::path(
    get,
    path = "/api/v1/classes/{id}/questions",
    tag = "discussions",
    description = "Questions of one class, pinned first then newest, paginated (default 20) with optional status filter open/answered/closed; TEACHER/TA only assigned classes, STUDENT only enrolled classes. Requires permission discussions:read.",
    params(("id" = String, Path, description = "Class id (UUID)"), ListQuestionsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of class questions", body = Envelope<Vec<ClassQuestion>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_questions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Query(query): Query<ListQuestionsQuery>,
) -> Result<Json<Envelope<Vec<ClassQuestion>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "discussions:read").await?;
    let center_id = require_center(&caller)?;
    let status = validate_status_filter(query.status.as_deref())?;
    let class = load_class_scope(&state.pool, &center_id, &class_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if class_reach(&roles, class.assignment, class.enrollment).is_none() {
        return Err(class_not_found());
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM class_questions q \
         WHERE q.class_id = $1::uuid AND q.center_id = $2::uuid \
           AND q.deleted_at IS NULL \
           AND ($3::text IS NULL OR q.status = $3)",
    )
    .bind(&class.class_id)
    .bind(&center_id)
    .bind(status.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {QUESTION_COLUMNS} \
         FROM class_questions q {QUESTION_JOINS} \
         WHERE q.class_id = $1::uuid AND q.center_id = $2::uuid \
           AND q.deleted_at IS NULL \
           AND ($3::text IS NULL OR q.status = $3) \
         ORDER BY q.is_pinned DESC, q.created_at DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&class.class_id)
    .bind(&center_id)
    .bind(status.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(question_from_row(row)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `POST /api/v1/classes/{id}/questions` — ask a question in one
/// class the caller reaches.
#[utoipa::path(
    post,
    path = "/api/v1/classes/{id}/questions",
    tag = "discussions",
    description = "Ask a question (title and body) in one class, optionally linked to a lesson of the class course with a video timestamp in seconds and/or an assignment of the same class; TEACHER/TA only assigned classes, STUDENT only enrolled classes, a cancelled class refuses. The staff handling workflow starts open with a two-hour first-response SLA deadline. Requires permission discussions:create.",
    params(("id" = String, Path, description = "Class id (UUID)")),
    request_body = CreateQuestionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Created question", body = Envelope<ClassQuestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_question(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Json(request): Json<CreateQuestionRequest>,
) -> Result<Json<Envelope<ClassQuestion>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "discussions:create").await?;
    let center_id = require_center(&caller)?;
    let title = validate_title(&request.title)?;
    let body = validate_body(&request.body)?;
    let class = load_class_scope(&state.pool, &center_id, &class_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if class_reach(&roles, class.assignment, class.enrollment).is_none() {
        return Err(class_not_found());
    }
    ask_gate(&class.status)?;
    // Optional context: a lesson of the class course (with the
    // video timestamp) and/or an assignment of the same class.
    // Out-of-scope context answers the same NOT_FOUND as a missing
    // record; a student only links published lessons/assignments.
    let is_student_only = !is_manager(&roles) && !is_teaching_staff(&roles);
    if request.lesson_timestamp_seconds.is_some() && request.lesson_id.is_none() {
        return Err(ApiError::validation(
            "lessonTimestampSeconds requires lessonId.",
        ));
    }
    if let Some(timestamp) = request.lesson_timestamp_seconds {
        if !(0..=86_400).contains(&timestamp) {
            return Err(ApiError::validation(
                "lessonTimestampSeconds must be between 0 and 86400.",
            ));
        }
    }
    if let Some(lesson_id) = &request.lesson_id {
        if uuid::Uuid::parse_str(lesson_id).is_err() {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "LESSON_NOT_FOUND",
                "Lesson was not found.",
            ));
        }
        let lesson: Option<(i32, String)> = sqlx::query_as(
            "SELECT duration_seconds, status FROM course_lessons \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND course_id = $3::uuid AND deleted_at IS NULL",
        )
        .bind(lesson_id)
        .bind(&center_id)
        .bind(&class.course_id)
        .fetch_optional(&state.pool)
        .await?;
        let Some((duration_seconds, lesson_status)) = lesson else {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "LESSON_NOT_FOUND",
                "Lesson was not found.",
            ));
        };
        if is_student_only && lesson_status != "published" {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "LESSON_NOT_FOUND",
                "Lesson was not found.",
            ));
        }
        if let Some(timestamp) = request.lesson_timestamp_seconds {
            if timestamp > duration_seconds {
                return Err(ApiError::validation(
                    "lessonTimestampSeconds must not exceed the lesson duration.",
                ));
            }
        }
    }
    if let Some(assignment_id) = &request.assignment_id {
        if uuid::Uuid::parse_str(assignment_id).is_err() {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "ASSIGNMENT_NOT_FOUND",
                "Assignment was not found.",
            ));
        }
        let assignment_status: Option<String> = sqlx::query_scalar(
            "SELECT status FROM assignments \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND class_id = $3::uuid AND deleted_at IS NULL",
        )
        .bind(assignment_id)
        .bind(&center_id)
        .bind(&class.class_id)
        .fetch_optional(&state.pool)
        .await?;
        match assignment_status {
            None => {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "ASSIGNMENT_NOT_FOUND",
                    "Assignment was not found.",
                ));
            }
            Some(status) if is_student_only && status != "published" => {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "ASSIGNMENT_NOT_FOUND",
                    "Assignment was not found.",
                ));
            }
            Some(_) => {}
        }
    }
    let mut tx = state.pool.begin().await?;
    let question_id: String = sqlx::query_scalar(
        "INSERT INTO class_questions \
             (center_id, class_id, author_id, title, body, \
              lesson_id, lesson_timestamp_seconds, assignment_id, sla_due_at) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, \
                 $6::uuid, $7, $8::uuid, \
                 now() + make_interval(secs => $9::double precision)) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&class.class_id)
    .bind(caller.user_id())
    .bind(&title)
    .bind(&body)
    .bind(request.lesson_id.as_deref())
    .bind(request.lesson_timestamp_seconds)
    .bind(request.assignment_id.as_deref())
    .bind(f64::from(SLA_FIRST_RESPONSE_SECONDS))
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "discussion.question_created",
        "class_question",
        &question_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_question(&state.pool, &center_id, &question_id).await?,
    ))
}

/// `GET /api/v1/questions/{id}` — one question with its answers.
#[utoipa::path(
    get,
    path = "/api/v1/questions/{id}",
    tag = "discussions",
    description = "One question with its answers, accepted answer first then chronological; TEACHER/TA only assigned classes, STUDENT only enrolled classes, out-of-scope answers QUESTION_NOT_FOUND. Requires permission discussions:read.",
    params(("id" = String, Path, description = "Question id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Question with answers", body = Envelope<QuestionDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_question(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(question_id): Path<String>,
) -> Result<Json<Envelope<QuestionDetail>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "discussions:read").await?;
    let center_id = require_center(&caller)?;
    let scope =
        load_question_scope(&state.pool, &center_id, &question_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if scope.reach(&roles, caller.user_id()).is_none() {
        return Err(question_not_found());
    }
    Ok(Envelope::ok(
        load_question_detail(&state.pool, &center_id, &scope.question_id).await?,
    ))
}

/// `PUT /api/v1/questions/{id}` — the author edits title/body
/// while open; a moderator pins/unpins and closes/reopens.
#[utoipa::path(
    put,
    path = "/api/v1/questions/{id}",
    tag = "discussions",
    description = "Partially update a question: the author edits title/body while it is open, a moderator (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR center-wide, TEACHER own class) pins/unpins and closes/reopens. TA never moderates. Requires permission discussions:create, plus discussions:moderate for pin/status.",
    params(("id" = String, Path, description = "Question id (UUID)")),
    request_body = UpdateQuestionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated question", body = Envelope<ClassQuestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_question(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(question_id): Path<String>,
    Json(request): Json<UpdateQuestionRequest>,
) -> Result<Json<Envelope<ClassQuestion>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "discussions:create").await?;
    let center_id = require_center(&caller)?;
    let scope =
        load_question_scope(&state.pool, &center_id, &question_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if scope.reach(&roles, caller.user_id()).is_none() {
        return Err(question_not_found());
    }
    let moderation = moderation(
        &roles,
        scope.assignment,
        caller_moderate_permission(&state, &caller).await?,
    );
    let authorship = scope.authorship(caller.user_id());
    let edits_content = request.title.is_some() || request.body.is_some();
    let moderates = request.is_pinned.is_some() || request.status.is_some();
    if !edits_content && !moderates {
        return Err(ApiError::validation(
            "title, body, isPinned or status is required.",
        ));
    }
    if edits_content && authorship != Authorship::Author {
        return Err(permission_denied());
    }
    if moderates && moderation != Moderation::Moderator {
        return Err(permission_denied());
    }
    if edits_content {
        match scope.status.as_str() {
            "open" => {}
            "closed" => return Err(question_closed()),
            _ => {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "INVALID_STATE_TRANSITION",
                    "An answered question can no longer be edited.",
                ));
            }
        }
    }
    let current = load_question(&state.pool, &center_id, &scope.question_id).await?;
    let title = match &request.title {
        None => current.title.clone(),
        Some(raw) => validate_title(raw)?,
    };
    let body = match &request.body {
        None => current.body.clone(),
        Some(raw) => validate_body(raw)?,
    };
    let is_pinned = request.is_pinned.unwrap_or(current.is_pinned);
    let status = match request.status.as_deref().map(str::trim) {
        None => scope.status.clone(),
        Some("closed") => "closed".to_string(),
        Some("open") => reopened_status(if scope.accepted_answer_id.is_some() {
            AcceptedAnswer::Present
        } else {
            AcceptedAnswer::Absent
        })
        .to_string(),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be closed or open; answered is set by accepting an answer.",
            ));
        }
    };
    // Closing resolves the handling workflow; reopening returns it
    // to the assignee (or open) and clears the resolution stamp.
    let (handling_status, clear_resolved, stamp_resolved) =
        match request.status.as_deref().map(str::trim) {
            Some("closed") => ("resolved", false, true),
            Some("open") => (
                handling_after_reopen(AssigneePresence::of(scope.assignee_id.as_deref())),
                true,
                false,
            ),
            _ => (scope.handling_status.as_str(), false, false),
        };
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE class_questions \
         SET title = $3, body = $4, is_pinned = $5, status = $6, \
             handling_status = $7, \
             resolved_at = CASE \
                 WHEN $8 THEN now() \
                 WHEN $9 THEN NULL \
                 ELSE resolved_at END, \
             updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&scope.question_id)
    .bind(&center_id)
    .bind(&title)
    .bind(&body)
    .bind(is_pinned)
    .bind(&status)
    .bind(handling_status)
    .bind(stamp_resolved)
    .bind(clear_resolved)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        if moderates && !edits_content {
            "discussion.question_moderated"
        } else {
            "discussion.question_updated"
        },
        "class_question",
        &scope.question_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_question(&state.pool, &center_id, &scope.question_id).await?,
    ))
}

/// `DELETE /api/v1/questions/{id}` — soft-delete a question and
/// its answers; the author or a moderator.
#[utoipa::path(
    delete,
    path = "/api/v1/questions/{id}",
    tag = "discussions",
    description = "Soft-delete a question together with its answers; the author or a moderator of the class. Requires permission discussions:create, plus discussions:moderate when deleting someone else's question.",
    params(("id" = String, Path, description = "Question id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_question(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(question_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "discussions:create").await?;
    let center_id = require_center(&caller)?;
    let scope =
        load_question_scope(&state.pool, &center_id, &question_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if scope.reach(&roles, caller.user_id()).is_none() {
        return Err(question_not_found());
    }
    let moderation = moderation(
        &roles,
        scope.assignment,
        caller_moderate_permission(&state, &caller).await?,
    );
    if !can_delete(scope.authorship(caller.user_id()), moderation) {
        return Err(permission_denied());
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE class_answers SET deleted_at = now(), updated_at = now() \
         WHERE question_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&scope.question_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE class_questions SET deleted_at = now(), updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&scope.question_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "discussion.question_deleted",
        "class_question",
        &scope.question_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------
// Answer endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/questions/{id}/answers` — answer a question the
/// caller reaches; a closed question refuses.
#[utoipa::path(
    post,
    path = "/api/v1/questions/{id}/answers",
    tag = "discussions",
    description = "Answer a question in scope (TEACHER/TA assigned class, STUDENT enrolled class); a closed question refuses with QUESTION_CLOSED. Requires permission discussions:create.",
    params(("id" = String, Path, description = "Question id (UUID)")),
    request_body = CreateAnswerRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Question with answers after posting", body = Envelope<QuestionDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_answer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(question_id): Path<String>,
    Json(request): Json<CreateAnswerRequest>,
) -> Result<Json<Envelope<QuestionDetail>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "discussions:create").await?;
    let center_id = require_center(&caller)?;
    let body = validate_body(&request.body)?;
    let scope =
        load_question_scope(&state.pool, &center_id, &question_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if scope.reach(&roles, caller.user_id()).is_none() {
        return Err(question_not_found());
    }
    answer_gate(&scope.status, &scope.class_status)?;
    let mut tx = state.pool.begin().await?;
    // Serialize against accept/close so an answer cannot land on a
    // question that closed after the scope check.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("question:{}", scope.question_id))
        .execute(&mut *tx)
        .await?;
    let live_status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM class_questions \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&scope.question_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(live_status) = live_status else {
        return Err(question_not_found());
    };
    answer_gate(&live_status, &scope.class_status)?;
    let answer_id: String = sqlx::query_scalar(
        "INSERT INTO class_answers \
             (center_id, class_id, question_id, author_id, body) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&scope.class_id)
    .bind(&scope.question_id)
    .bind(caller.user_id())
    .bind(&body)
    .fetch_one(&mut *tx)
    .await?;
    // A staff answer stops the first-response SLA clock; a student
    // reply does not change the handling workflow.
    if is_manager(&roles) || is_teaching_staff(&roles) {
        sqlx::query(
            "UPDATE class_questions \
             SET handling_status = $3, updated_at = now() \
             WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
        )
        .bind(&scope.question_id)
        .bind(&center_id)
        .bind(handling_after_staff_answer(&scope.handling_status))
        .execute(&mut *tx)
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "discussion.answer_created",
        "class_answer",
        &answer_id,
    )
    .await?;
    let deliveries = triggers::qa_answer_deliveries_tx(
        &mut tx,
        &center_id,
        &scope.question_id,
        &answer_id,
        caller.user_id(),
    )
    .await?;
    let trigger_events = triggers::emit_trigger_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        triggers::TriggerBatch {
            kind: "qa_answer",
            category: "LEARNING",
            link_path: Some("/dashboard/discussions"),
            deliveries,
        },
    )
    .await?;
    tx.commit().await?;
    triggers::publish_trigger_events(&state, &center_id, &trigger_events);
    Ok(Envelope::ok(
        load_question_detail(&state.pool, &center_id, &scope.question_id).await?,
    ))
}

/// `PUT /api/v1/answers/{id}` — the author edits their own answer
/// while the question is not closed.
#[utoipa::path(
    put,
    path = "/api/v1/answers/{id}",
    tag = "discussions",
    description = "Edit the caller's own answer; a closed question refuses with QUESTION_CLOSED. Moderators delete rather than rewrite others' answers. Requires permission discussions:create.",
    params(("id" = String, Path, description = "Answer id (UUID)")),
    request_body = UpdateAnswerRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Question with answers after editing", body = Envelope<QuestionDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_answer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(answer_id): Path<String>,
    Json(request): Json<UpdateAnswerRequest>,
) -> Result<Json<Envelope<QuestionDetail>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "discussions:create").await?;
    let center_id = require_center(&caller)?;
    let body = validate_body(&request.body)?;
    let scope = load_answer_scope(&state.pool, &center_id, &answer_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if scope.reach(&roles, caller.user_id()).is_none() {
        return Err(answer_not_found());
    }
    if scope.authorship(caller.user_id()) != Authorship::Author {
        return Err(permission_denied());
    }
    if scope.question_status == "closed" {
        return Err(question_closed());
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE class_answers SET body = $3, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&scope.answer_id)
    .bind(&center_id)
    .bind(&body)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "discussion.answer_updated",
        "class_answer",
        &scope.answer_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_question_detail(&state.pool, &center_id, &scope.question_id).await?,
    ))
}

/// `DELETE /api/v1/answers/{id}` — soft-delete an answer; the
/// author or a moderator. Deleting the accepted answer clears the
/// acceptance and reopens an `answered` question.
#[utoipa::path(
    delete,
    path = "/api/v1/answers/{id}",
    tag = "discussions",
    description = "Soft-delete an answer; the author or a moderator of the class. Deleting the accepted answer clears the acceptance and returns an answered question to open. Requires permission discussions:create, plus discussions:moderate when deleting someone else's answer.",
    params(("id" = String, Path, description = "Answer id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_answer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(answer_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "discussions:create").await?;
    let center_id = require_center(&caller)?;
    let scope = load_answer_scope(&state.pool, &center_id, &answer_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if scope.reach(&roles, caller.user_id()).is_none() {
        return Err(answer_not_found());
    }
    let moderation = moderation(
        &roles,
        scope.assignment,
        caller_moderate_permission(&state, &caller).await?,
    );
    if !can_delete(scope.authorship(caller.user_id()), moderation) {
        return Err(permission_denied());
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("question:{}", scope.question_id))
        .execute(&mut *tx)
        .await?;
    // Clear the acceptance first so the question never points at a
    // deleted answer; an answered question returns to open, a
    // closed one stays closed.
    if scope.question_accepted_answer_id.as_deref() == Some(scope.answer_id.as_str()) {
        sqlx::query(
            "UPDATE class_questions \
             SET accepted_answer_id = NULL, \
                 status = CASE WHEN status = 'answered' THEN 'open' ELSE status END, \
                 handling_status = CASE \
                     WHEN status = 'answered' AND assignee_id IS NOT NULL THEN 'assigned' \
                     WHEN status = 'answered' THEN 'open' \
                     ELSE handling_status END, \
                 resolved_at = CASE WHEN status = 'answered' THEN NULL ELSE resolved_at END, \
                 updated_at = now() \
             WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
        )
        .bind(&scope.question_id)
        .bind(&center_id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE class_answers \
         SET deleted_at = now(), is_accepted = false, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&scope.answer_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "discussion.answer_deleted",
        "class_answer",
        &scope.answer_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/questions/{id}/accept-answer` — accept one answer
/// as the resolution, or unaccept with an explicit `null`; the
/// question author or a moderator. A TA never accepts for others.
#[utoipa::path(
    post,
    path = "/api/v1/questions/{id}/accept-answer",
    tag = "discussions",
    description = "Accept one answer of the question as the resolution (status becomes answered) or unaccept with answerId null (status returns to open); the question author or a moderator, never a TA for others. A closed question refuses with QUESTION_CLOSED, an answer of another question with ANSWER_NOT_FOUND. Requires permission discussions:create, plus discussions:moderate when accepting on someone else's question.",
    params(("id" = String, Path, description = "Question id (UUID)")),
    request_body = AcceptAnswerRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Question with answers after accepting", body = Envelope<QuestionDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn accept_answer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(question_id): Path<String>,
    Json(request): Json<AcceptAnswerRequest>,
) -> Result<Json<Envelope<QuestionDetail>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "discussions:create").await?;
    let center_id = require_center(&caller)?;
    let Some(answer_id) = request.answer_id else {
        return Err(ApiError::validation(
            "answerId is required; send null to unaccept.",
        ));
    };
    if let Some(answer_id) = &answer_id {
        if uuid::Uuid::parse_str(answer_id).is_err() {
            return Err(answer_not_found());
        }
    }
    let scope =
        load_question_scope(&state.pool, &center_id, &question_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if scope.reach(&roles, caller.user_id()).is_none() {
        return Err(question_not_found());
    }
    let moderation = moderation(
        &roles,
        scope.assignment,
        caller_moderate_permission(&state, &caller).await?,
    );
    if !can_accept(scope.authorship(caller.user_id()), moderation) {
        return Err(permission_denied());
    }
    if scope.status == "closed" {
        return Err(question_closed());
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("question:{}", scope.question_id))
        .execute(&mut *tx)
        .await?;
    if let Some(answer_id) = &answer_id {
        let belongs: bool = sqlx::query_scalar(
            "SELECT EXISTS( \
                 SELECT 1 FROM class_answers \
                 WHERE id = $1::uuid AND question_id = $2::uuid \
                   AND center_id = $3::uuid AND deleted_at IS NULL)",
        )
        .bind(answer_id)
        .bind(&scope.question_id)
        .bind(&center_id)
        .fetch_one(&mut *tx)
        .await?;
        if !belongs {
            return Err(answer_not_found());
        }
    }
    sqlx::query(
        "UPDATE class_answers SET is_accepted = false, updated_at = now() \
         WHERE question_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL AND is_accepted",
    )
    .bind(&scope.question_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    if let Some(answer_id) = &answer_id {
        sqlx::query(
            "UPDATE class_answers SET is_accepted = true, updated_at = now() \
             WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
        )
        .bind(answer_id)
        .bind(&center_id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE class_questions \
         SET accepted_answer_id = $3::uuid, \
             status = CASE WHEN $3::uuid IS NULL THEN 'open' ELSE 'answered' END, \
             handling_status = CASE \
                 WHEN $3::uuid IS NOT NULL THEN 'resolved' \
                 WHEN assignee_id IS NOT NULL THEN 'assigned' \
                 ELSE 'open' END, \
             resolved_at = CASE WHEN $3::uuid IS NULL THEN NULL ELSE now() END, \
             updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&scope.question_id)
    .bind(&center_id)
    .bind(answer_id.as_deref())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        if answer_id.is_some() {
            "discussion.answer_accepted"
        } else {
            "discussion.answer_unaccepted"
        },
        "class_question",
        &scope.question_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_question_detail(&state.pool, &center_id, &scope.question_id).await?,
    ))
}

// ---------------------------------------------------------------------
// Q&A inbox endpoints (staff dispatch, SLA, handling workflow)
// ---------------------------------------------------------------------

/// Inbox scope + filter clause shared by the count and page
/// queries: filters only narrow the caller's scope, so counts
/// never leak questions outside it. Parameters: $1 center, $2
/// manager flag, $3 caller, $4 handling status, $5 assignee,
/// $6 class, $7 overdue, $8 assigned-to-me.
const INBOX_WHERE: &str = "q.center_id = $1::uuid AND q.deleted_at IS NULL \
         AND c.deleted_at IS NULL \
         AND ($2 OR c.teacher_id = $3::uuid OR c.assistant_id = $3::uuid \
              OR q.assignee_id = $3::uuid) \
         AND ($4::text IS NULL OR q.handling_status = $4) \
         AND ($5::uuid IS NULL OR q.assignee_id = $5::uuid) \
         AND ($6::uuid IS NULL OR q.class_id = $6::uuid) \
         AND ($7::boolean IS NULL OR (q.sla_due_at < now() \
              AND q.handling_status NOT IN ('answered', 'resolved')) = $7) \
         AND (NOT $8 OR q.assignee_id = $3::uuid)";

/// `GET /api/v1/qa-inbox/questions` — the centralized staff inbox
/// across classes, overdue first then nearest SLA deadline.
#[utoipa::path(
    get,
    path = "/api/v1/qa-inbox/questions",
    tag = "discussions",
    description = "Centralized staff Q&A inbox across classes, overdue questions first then nearest two-hour SLA deadline, paginated (default 20) with handlingStatus/assigneeId/classId/overdue/assignedToMe filters. Managers see the whole center; TEACHER/TA only questions of classes they teach/assist or assigned to them. Requires permission qa-inbox:read.",
    params(ListInboxQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of inbox questions", body = Envelope<Vec<ClassQuestion>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_inbox_questions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListInboxQuery>,
) -> Result<Json<Envelope<Vec<ClassQuestion>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "qa-inbox:read").await?;
    let center_id = require_center(&caller)?;
    let handling_status = validate_handling_filter(query.handling_status.as_deref())?;
    for filter_id in [&query.assignee_id, &query.class_id].into_iter().flatten() {
        if uuid::Uuid::parse_str(filter_id).is_err() {
            return Err(ApiError::validation("Filter ids must be UUIDs."));
        }
    }
    let roles = caller_roles(&state, &caller).await?;
    let manager = is_manager(&roles);
    if !manager && !is_teaching_staff(&roles) {
        return Err(permission_denied());
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM class_questions q \
         JOIN classes c ON c.id = q.class_id WHERE {INBOX_WHERE}"
    )))
    .bind(&center_id)
    .bind(manager)
    .bind(caller.user_id())
    .bind(handling_status.as_deref())
    .bind(query.assignee_id.as_deref())
    .bind(query.class_id.as_deref())
    .bind(query.overdue)
    .bind(query.assigned_to_me.unwrap_or(false))
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {QUESTION_COLUMNS} \
         FROM class_questions q {QUESTION_JOINS} \
         WHERE {INBOX_WHERE} \
         ORDER BY (q.sla_due_at < now() \
              AND q.handling_status NOT IN ('answered', 'resolved')) DESC, \
             q.sla_due_at ASC, q.created_at ASC \
         LIMIT $9 OFFSET $10"
    )))
    .bind(&center_id)
    .bind(manager)
    .bind(caller.user_id())
    .bind(handling_status.as_deref())
    .bind(query.assignee_id.as_deref())
    .bind(query.class_id.as_deref())
    .bind(query.overdue)
    .bind(query.assigned_to_me.unwrap_or(false))
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(question_from_row(row)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `PUT /api/v1/qa-inbox/questions/{id}/assign` — assign, reassign
/// or unassign (explicit `null`) a question to a TEACHER/TA.
#[utoipa::path(
    put,
    path = "/api/v1/qa-inbox/questions/{id}/assign",
    tag = "discussions",
    description = "Assign or reassign a question to an active TEACHER/TA of the same center (handling becomes assigned, resolution cleared), or unassign with assigneeId null. Managers dispatch center-wide, a TEACHER only their own class; an out-of-scope question answers QUESTION_NOT_FOUND and an ineligible assignee USER_NOT_FOUND. Requires permission qa-inbox:assign.",
    params(("id" = String, Path, description = "Question id (UUID)")),
    request_body = AssignQuestionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Question after assignment", body = Envelope<ClassQuestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn assign_question(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(question_id): Path<String>,
    Json(request): Json<AssignQuestionRequest>,
) -> Result<Json<Envelope<ClassQuestion>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "qa-inbox:assign").await?;
    let center_id = require_center(&caller)?;
    let Some(assignee_id) = request.assignee_id else {
        return Err(ApiError::validation(
            "assigneeId is required; send null to unassign.",
        ));
    };
    let scope =
        load_question_scope(&state.pool, &center_id, &question_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if !can_assign(&roles, scope.assignment) {
        return Err(question_not_found());
    }
    if let Some(assignee_id) = &assignee_id {
        if uuid::Uuid::parse_str(assignee_id).is_err() {
            return Err(user_not_found());
        }
        // Same center, active account, TEACHER/TA role; anything
        // else answers USER_NOT_FOUND like a missing account.
        let assignee_roles: Vec<String> = sqlx::query_scalar(
            "SELECT r.code FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id \
             WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
               AND u.status = 'active'",
        )
        .bind(assignee_id)
        .bind(&center_id)
        .fetch_all(&state.pool)
        .await?;
        if !assignee_roles_eligible(&assignee_roles) {
            return Err(user_not_found());
        }
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("question:{}", scope.question_id))
        .execute(&mut *tx)
        .await?;
    if assignee_id.is_some() {
        sqlx::query(
            "UPDATE class_questions \
             SET assignee_id = $3::uuid, assigned_at = now(), \
                 handling_status = 'assigned', resolved_at = NULL, \
                 updated_at = now() \
             WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
        )
        .bind(&scope.question_id)
        .bind(&center_id)
        .bind(assignee_id.as_deref())
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(
            "UPDATE class_questions \
             SET assignee_id = NULL, assigned_at = NULL, \
                 handling_status = CASE WHEN handling_status = 'assigned' \
                     THEN 'open' ELSE handling_status END, \
                 updated_at = now() \
             WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
        )
        .bind(&scope.question_id)
        .bind(&center_id)
        .execute(&mut *tx)
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        if assignee_id.is_some() {
            "qa_inbox.question_assigned"
        } else {
            "qa_inbox.question_unassigned"
        },
        "class_question",
        &scope.question_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_question(&state.pool, &center_id, &scope.question_id).await?,
    ))
}

/// `PUT /api/v1/qa-inbox/questions/{id}/handling-status` — move a
/// question through the handling workflow.
#[utoipa::path(
    put,
    path = "/api/v1/qa-inbox/questions/{id}/handling-status",
    tag = "discussions",
    description = "Move a question through the handling workflow open/assigned/answered/resolved/escalated. Resolving stamps resolvedAt, reopening clears it, moving to open unassigns, and assigned requires an assignee (use the assign endpoint). Managers act center-wide, TEACHER/TA on own-class or assigned questions; out of scope answers QUESTION_NOT_FOUND, an illegal transition INVALID_STATE_TRANSITION. Requires permission qa-inbox:update.",
    params(("id" = String, Path, description = "Question id (UUID)")),
    request_body = UpdateHandlingStatusRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Question after the transition", body = Envelope<ClassQuestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_handling_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(question_id): Path<String>,
    Json(request): Json<UpdateHandlingStatusRequest>,
) -> Result<Json<Envelope<ClassQuestion>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "qa-inbox:update").await?;
    let center_id = require_center(&caller)?;
    let target = validate_handling_status(&request.handling_status)?;
    let scope =
        load_question_scope(&state.pool, &center_id, &question_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    let relation = if scope.is_assignee(caller.user_id()) {
        AssigneeRelation::Assignee
    } else {
        AssigneeRelation::NotAssignee
    };
    if !inbox_reach(&roles, scope.assignment, relation) {
        return Err(question_not_found());
    }
    if !handling_transition_allowed(
        &scope.handling_status,
        &target,
        AssigneePresence::of(scope.assignee_id.as_deref()),
    ) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Handling status cannot move that way; assign a teacher or TA first.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("question:{}", scope.question_id))
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE class_questions \
         SET handling_status = $3, \
             assignee_id = CASE WHEN $3 = 'open' THEN NULL ELSE assignee_id END, \
             assigned_at = CASE WHEN $3 = 'open' THEN NULL ELSE assigned_at END, \
             resolved_at = CASE \
                 WHEN $3 = 'resolved' THEN COALESCE(resolved_at, now()) \
                 ELSE NULL END, \
             updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&scope.question_id)
    .bind(&center_id)
    .bind(&target)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "qa_inbox.handling_status_updated",
        "class_question",
        &scope.question_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_question(&state.pool, &center_id, &scope.question_id).await?,
    ))
}

// ---------------------------------------------------------------------
// Answer snippet endpoints
// ---------------------------------------------------------------------

const SNIPPET_COLUMNS: &str = "s.id::text AS id, s.title, s.body, \
     s.created_by::text AS created_by_id, u.full_name AS created_by_name, \
     s.created_at::text AS created_at, s.updated_at::text AS updated_at";

fn snippet_from_row(row: &sqlx::postgres::PgRow) -> Result<AnswerSnippet, ApiError> {
    Ok(AnswerSnippet {
        id: row.try_get("id")?,
        title: row.try_get("title")?,
        body: row.try_get("body")?,
        created_by_id: row.try_get("created_by_id")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_snippet(
    pool: &sqlx::PgPool,
    center_id: &str,
    snippet_id: &str,
) -> Result<AnswerSnippet, ApiError> {
    if uuid::Uuid::parse_str(snippet_id).is_err() {
        return Err(snippet_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SNIPPET_COLUMNS} FROM answer_snippets s \
         LEFT JOIN users u ON u.id = s.created_by \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL"
    )))
    .bind(snippet_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(snippet_not_found());
    };
    snippet_from_row(&row)
}

fn snippet_title_conflict(error: &sqlx::Error) -> Option<ApiError> {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => Some(ApiError::new(
            StatusCode::CONFLICT,
            "SNIPPET_TITLE_ALREADY_EXISTS",
            "A snippet with this title already exists in this center.",
        )),
        _ => None,
    }
}

/// `GET /api/v1/qa-snippets` — the center snippet library.
#[utoipa::path(
    get,
    path = "/api/v1/qa-snippets",
    tag = "discussions",
    description = "Reusable answer snippets of the caller's center, ordered by title, paginated (default 20) with optional case-insensitive search on title/body. Requires permission qa-snippets:read.",
    params(ListSnippetsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of answer snippets", body = Envelope<Vec<AnswerSnippet>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_snippets(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListSnippetsQuery>,
) -> Result<Json<Envelope<Vec<AnswerSnippet>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "qa-snippets:read").await?;
    let center_id = require_center(&caller)?;
    let search = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("%{}%", value.replace('%', "\\%").replace('_', "\\_")));
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM answer_snippets s \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND ($2::text IS NULL OR s.title ILIKE $2 OR s.body ILIKE $2)",
    )
    .bind(&center_id)
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SNIPPET_COLUMNS} FROM answer_snippets s \
         LEFT JOIN users u ON u.id = s.created_by \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND ($2::text IS NULL OR s.title ILIKE $2 OR s.body ILIKE $2) \
         ORDER BY s.title ASC LIMIT $3 OFFSET $4"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(snippet_from_row(row)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `POST /api/v1/qa-snippets` — add a snippet to the library.
#[utoipa::path(
    post,
    path = "/api/v1/qa-snippets",
    tag = "discussions",
    description = "Create a reusable answer snippet; the title is unique among live snippets of the center. Requires permission qa-snippets:create.",
    request_body = SnippetRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Created snippet", body = Envelope<AnswerSnippet>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_snippet(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SnippetRequest>,
) -> Result<Json<Envelope<AnswerSnippet>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "qa-snippets:create").await?;
    let center_id = require_center(&caller)?;
    let title = validate_title(&request.title)?;
    let body = validate_body(&request.body)?;
    let mut tx = state.pool.begin().await?;
    let snippet_id: String = sqlx::query_scalar(
        "INSERT INTO answer_snippets (center_id, title, body, created_by) \
         VALUES ($1::uuid, $2, $3, $4::uuid) RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&title)
    .bind(&body)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| snippet_title_conflict(&error).unwrap_or_else(|| ApiError::from(error)))?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "qa_snippet.created",
        "answer_snippet",
        &snippet_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_snippet(&state.pool, &center_id, &snippet_id).await?,
    ))
}

/// `PUT /api/v1/qa-snippets/{id}` — replace a snippet's title/body.
#[utoipa::path(
    put,
    path = "/api/v1/qa-snippets/{id}",
    tag = "discussions",
    description = "Replace a snippet's title and body; managers manage the whole center library, a TEACHER only snippets they created, another center's snippet answers SNIPPET_NOT_FOUND. Answers already sent from the snippet are unchanged. Requires permission qa-snippets:update.",
    params(("id" = String, Path, description = "Snippet id (UUID)")),
    request_body = SnippetRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated snippet", body = Envelope<AnswerSnippet>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_snippet(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(snippet_id): Path<String>,
    Json(request): Json<SnippetRequest>,
) -> Result<Json<Envelope<AnswerSnippet>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "qa-snippets:update").await?;
    let center_id = require_center(&caller)?;
    let title = validate_title(&request.title)?;
    let body = validate_body(&request.body)?;
    let current = load_snippet(&state.pool, &center_id, &snippet_id).await?;
    let roles = caller_roles(&state, &caller).await?;
    let creator = if current.created_by_id.as_deref() == Some(caller.user_id()) {
        CreatorRelation::Creator
    } else {
        CreatorRelation::NotCreator
    };
    if !can_manage_snippet(&roles, creator) {
        return Err(permission_denied());
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE answer_snippets SET title = $3, body = $4, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&current.id)
    .bind(&center_id)
    .bind(&title)
    .bind(&body)
    .execute(&mut *tx)
    .await
    .map_err(|error| snippet_title_conflict(&error).unwrap_or_else(|| ApiError::from(error)))?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "qa_snippet.updated",
        "answer_snippet",
        &current.id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_snippet(&state.pool, &center_id, &current.id).await?,
    ))
}

/// `DELETE /api/v1/qa-snippets/{id}` — soft-delete a snippet.
#[utoipa::path(
    delete,
    path = "/api/v1/qa-snippets/{id}",
    tag = "discussions",
    description = "Soft-delete a snippet; managers manage the whole center library, a TEACHER only snippets they created, another center's snippet answers SNIPPET_NOT_FOUND. Requires permission qa-snippets:delete.",
    params(("id" = String, Path, description = "Snippet id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_snippet(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(snippet_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "qa-snippets:delete").await?;
    let center_id = require_center(&caller)?;
    let current = load_snippet(&state.pool, &center_id, &snippet_id).await?;
    let roles = caller_roles(&state, &caller).await?;
    let creator = if current.created_by_id.as_deref() == Some(caller.user_id()) {
        CreatorRelation::Creator
    } else {
        CreatorRelation::NotCreator
    };
    if !can_manage_snippet(&roles, creator) {
        return Err(permission_denied());
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE answer_snippets SET deleted_at = now(), updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&current.id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "qa_snippet.deleted",
        "answer_snippet",
        &current.id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/questions/{id}/answers/from-snippet` — answer a
/// question with a snippet, optionally overriding the text.
#[utoipa::path(
    post,
    path = "/api/v1/questions/{id}/answers/from-snippet",
    tag = "discussions",
    description = "Answer a question from a center snippet, copying its body into a normal answer (body optionally overrides the text for this answer only). Goes through the same discussions:create scope check as a plain answer, plus qa-snippets:read; a closed question refuses with QUESTION_CLOSED and another center's snippet answers SNIPPET_NOT_FOUND. A staff answer moves handling to answered.",
    params(("id" = String, Path, description = "Question id (UUID)")),
    request_body = AnswerFromSnippetRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Question with answers after posting", body = Envelope<QuestionDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn answer_from_snippet(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(question_id): Path<String>,
    Json(request): Json<AnswerFromSnippetRequest>,
) -> Result<Json<Envelope<QuestionDetail>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "discussions:create").await?;
    // Reading the library is its own permission; students hold
    // discussions:create but never qa-snippets:read.
    rbac::require_permission(&state, &headers, "qa-snippets:read").await?;
    let center_id = require_center(&caller)?;
    let scope =
        load_question_scope(&state.pool, &center_id, &question_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if scope.reach(&roles, caller.user_id()).is_none() {
        return Err(question_not_found());
    }
    answer_gate(&scope.status, &scope.class_status)?;
    let snippet = load_snippet(&state.pool, &center_id, &request.snippet_id).await?;
    let body = match &request.body {
        None => snippet.body.clone(),
        Some(raw) => validate_body(raw)?,
    };
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("question:{}", scope.question_id))
        .execute(&mut *tx)
        .await?;
    let live_status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM class_questions \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&scope.question_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(live_status) = live_status else {
        return Err(question_not_found());
    };
    answer_gate(&live_status, &scope.class_status)?;
    let answer_id: String = sqlx::query_scalar(
        "INSERT INTO class_answers \
             (center_id, class_id, question_id, author_id, body) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&scope.class_id)
    .bind(&scope.question_id)
    .bind(caller.user_id())
    .bind(&body)
    .fetch_one(&mut *tx)
    .await?;
    if is_manager(&roles) || is_teaching_staff(&roles) {
        sqlx::query(
            "UPDATE class_questions \
             SET handling_status = $3, updated_at = now() \
             WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
        )
        .bind(&scope.question_id)
        .bind(&center_id)
        .bind(handling_after_staff_answer(&scope.handling_status))
        .execute(&mut *tx)
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "discussion.answer_created_from_snippet",
        "class_answer",
        &answer_id,
    )
    .await?;
    let deliveries = triggers::qa_answer_deliveries_tx(
        &mut tx,
        &center_id,
        &scope.question_id,
        &answer_id,
        caller.user_id(),
    )
    .await?;
    let trigger_events = triggers::emit_trigger_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        triggers::TriggerBatch {
            kind: "qa_answer",
            category: "LEARNING",
            link_path: Some("/dashboard/discussions"),
            deliveries,
        },
    )
    .await?;
    tx.commit().await?;
    triggers::publish_trigger_events(&state, &center_id, &trigger_events);
    Ok(Envelope::ok(
        load_question_detail(&state.pool, &center_id, &scope.question_id).await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn class_reach_scopes_managers_staff_and_students() {
        use CallerAssignment::{Assistant, NotAssigned, Teacher};
        use CallerEnrollment::{Enrolled, NotEnrolled};
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"] {
            assert_eq!(
                class_reach(&roles(&[role]), NotAssigned, NotEnrolled),
                Some(ClassReach::Center)
            );
        }
        for role in ["TEACHER", "TA"] {
            assert_eq!(
                class_reach(&roles(&[role]), Teacher, NotEnrolled),
                Some(ClassReach::Assigned)
            );
            assert_eq!(
                class_reach(&roles(&[role]), Assistant, NotEnrolled),
                Some(ClassReach::Assigned)
            );
            assert_eq!(class_reach(&roles(&[role]), NotAssigned, NotEnrolled), None);
        }
        assert_eq!(
            class_reach(&roles(&["STUDENT"]), NotAssigned, Enrolled),
            Some(ClassReach::Enrolled)
        );
        assert_eq!(
            class_reach(&roles(&["STUDENT"]), NotAssigned, NotEnrolled),
            None
        );
        for role in ["PARENT", "EXAMINER", "PLATFORM_ADMIN"] {
            assert_eq!(class_reach(&roles(&[role]), Teacher, Enrolled), None);
        }
    }

    #[test]
    fn moderation_needs_permission_and_scope_and_never_ta() {
        use CallerAssignment::{Assistant, NotAssigned, Teacher};
        use ModeratePermission::{Granted, NotGranted};
        // Managers moderate center-wide with the permission.
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"] {
            assert_eq!(
                moderation(&roles(&[role]), NotAssigned, Granted),
                Moderation::Moderator
            );
            assert_eq!(
                moderation(&roles(&[role]), NotAssigned, NotGranted),
                Moderation::NotModerator
            );
        }
        // Teacher only the class they teach.
        assert_eq!(
            moderation(&roles(&["TEACHER"]), Teacher, Granted),
            Moderation::Moderator
        );
        assert_eq!(
            moderation(&roles(&["TEACHER"]), Assistant, Granted),
            Moderation::NotModerator
        );
        assert_eq!(
            moderation(&roles(&["TEACHER"]), NotAssigned, Granted),
            Moderation::NotModerator
        );
        // TA never moderates, even if a grant appears later.
        assert_eq!(
            moderation(&roles(&["TA"]), Assistant, Granted),
            Moderation::NotModerator
        );
        assert_eq!(
            moderation(&roles(&["STUDENT"]), NotAssigned, Granted),
            Moderation::NotModerator
        );
    }

    #[test]
    fn author_or_moderator_accepts_and_deletes() {
        assert!(can_accept(Authorship::Author, Moderation::NotModerator));
        assert!(can_accept(Authorship::NotAuthor, Moderation::Moderator));
        assert!(!can_accept(Authorship::NotAuthor, Moderation::NotModerator));
        assert!(can_delete(Authorship::Author, Moderation::NotModerator));
        assert!(can_delete(Authorship::NotAuthor, Moderation::Moderator));
        assert!(!can_delete(Authorship::NotAuthor, Moderation::NotModerator));
    }

    #[test]
    fn question_payload_validation() {
        assert_eq!(validate_title("  Hỏi bài 1  ").unwrap(), "Hỏi bài 1");
        assert!(validate_title("").is_err());
        assert!(validate_title(&"x".repeat(MAX_TITLE_CHARS + 1)).is_err());
        assert_eq!(validate_body("  Nội dung  ").unwrap(), "Nội dung");
        assert!(validate_body("   ").is_err());
        assert!(validate_body(&"x".repeat(MAX_BODY_CHARS + 1)).is_err());
        assert_eq!(validate_status_filter(None).unwrap(), None);
        assert_eq!(
            validate_status_filter(Some("open")).unwrap().as_deref(),
            Some("open")
        );
        assert!(validate_status_filter(Some("pinned")).is_err());
    }

    #[test]
    fn closed_question_and_cancelled_class_gates() {
        assert!(ask_gate("ongoing").is_ok());
        assert_eq!(
            ask_gate("cancelled").unwrap_err().code,
            "INVALID_STATE_TRANSITION"
        );
        assert!(answer_gate("open", "ongoing").is_ok());
        assert!(answer_gate("answered", "ongoing").is_ok());
        assert_eq!(
            answer_gate("closed", "ongoing").unwrap_err().code,
            "QUESTION_CLOSED"
        );
        assert_eq!(
            answer_gate("open", "cancelled").unwrap_err().code,
            "INVALID_STATE_TRANSITION"
        );
        assert_eq!(reopened_status(AcceptedAnswer::Present), "answered");
        assert_eq!(reopened_status(AcceptedAnswer::Absent), "open");
    }

    #[test]
    fn sla_overdue_stops_at_answered_or_resolved() {
        assert_eq!(SLA_FIRST_RESPONSE_SECONDS, 7_200);
        for status in ["open", "assigned", "escalated"] {
            assert!(sla_overdue(status, -1), "{status} past due is overdue");
            assert!(!sla_overdue(status, 0), "{status} at due is not overdue");
            assert!(!sla_overdue(status, 3_600));
        }
        for status in ["answered", "resolved"] {
            assert!(!sla_overdue(status, -7_200), "{status} stops the clock");
        }
    }

    #[test]
    fn handling_transitions_follow_the_workflow() {
        // Happy path open -> assigned -> answered -> resolved.
        assert!(handling_transition_allowed(
            "open",
            "assigned",
            AssigneePresence::Present
        ));
        assert!(handling_transition_allowed(
            "assigned",
            "answered",
            AssigneePresence::Present
        ));
        assert!(handling_transition_allowed(
            "answered",
            "resolved",
            AssigneePresence::Present
        ));
        // Escalation and reopening from every state.
        for from in HANDLING_STATUSES {
            assert!(handling_transition_allowed(
                from,
                from,
                AssigneePresence::Absent
            ));
            if from != "escalated" {
                assert!(handling_transition_allowed(
                    from,
                    "escalated",
                    AssigneePresence::Absent
                ));
            }
            if from != "open" {
                assert!(handling_transition_allowed(
                    from,
                    "open",
                    AssigneePresence::Present
                ));
            }
        }
        // Assigned requires an assignee; open cannot jump to answered
        // (nobody has answered yet) and resolved cannot jump back to
        // answered without reopening.
        assert!(!handling_transition_allowed(
            "open",
            "assigned",
            AssigneePresence::Absent
        ));
        assert!(!handling_transition_allowed(
            "resolved",
            "assigned",
            AssigneePresence::Absent
        ));
        assert!(!handling_transition_allowed(
            "open",
            "answered",
            AssigneePresence::Present
        ));
        assert!(!handling_transition_allowed(
            "resolved",
            "answered",
            AssigneePresence::Present
        ));
        assert_eq!(
            validate_handling_status(" escalated ").unwrap(),
            "escalated"
        );
        assert!(validate_handling_status("closed").is_err());
        assert_eq!(validate_handling_filter(None).unwrap(), None);
        assert!(validate_handling_filter(Some("pinned")).is_err());
    }

    #[test]
    fn inbox_scope_and_dispatch_roles() {
        use CallerAssignment::{Assistant, NotAssigned, Teacher};
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"] {
            assert!(inbox_reach(
                &roles(&[role]),
                NotAssigned,
                AssigneeRelation::NotAssignee
            ));
            assert!(can_assign(&roles(&[role]), NotAssigned));
        }
        // TEACHER/TA: own class or dispatched question only.
        for role in ["TEACHER", "TA"] {
            assert!(inbox_reach(
                &roles(&[role]),
                Teacher,
                AssigneeRelation::NotAssignee
            ));
            assert!(inbox_reach(
                &roles(&[role]),
                Assistant,
                AssigneeRelation::NotAssignee
            ));
            assert!(inbox_reach(
                &roles(&[role]),
                NotAssigned,
                AssigneeRelation::Assignee
            ));
            assert!(!inbox_reach(
                &roles(&[role]),
                NotAssigned,
                AssigneeRelation::NotAssignee
            ));
        }
        // Teacher dispatches own class; TA never assigns.
        assert!(can_assign(&roles(&["TEACHER"]), Teacher));
        assert!(!can_assign(&roles(&["TEACHER"]), Assistant));
        assert!(!can_assign(&roles(&["TEACHER"]), NotAssigned));
        assert!(!can_assign(&roles(&["TA"]), Assistant));
        // Students and parents never enter the staff inbox, even if
        // a question somehow names them as assignee.
        for role in ["STUDENT", "PARENT", "EXAMINER", "PLATFORM_ADMIN"] {
            assert!(!inbox_reach(
                &roles(&[role]),
                Teacher,
                AssigneeRelation::Assignee
            ));
            assert!(!can_assign(&roles(&[role]), Teacher));
        }
    }

    #[test]
    fn assignee_and_snippet_management_rules() {
        assert!(assignee_roles_eligible(&roles(&["TA"])));
        assert!(assignee_roles_eligible(&roles(&["TEACHER"])));
        assert!(assignee_roles_eligible(&roles(&["STUDENT", "TA"])));
        for role in ["STUDENT", "PARENT", "ACADEMIC_MANAGER", "SUPER_ADMIN"] {
            assert!(!assignee_roles_eligible(&roles(&[role])));
        }
        assert!(!assignee_roles_eligible(&roles(&[])));
        // Managers manage the library; teachers only their own
        // snippets; TA uses but never manages.
        assert!(can_manage_snippet(
            &roles(&["ACADEMIC_MANAGER"]),
            CreatorRelation::NotCreator
        ));
        assert!(can_manage_snippet(
            &roles(&["TEACHER"]),
            CreatorRelation::Creator
        ));
        assert!(!can_manage_snippet(
            &roles(&["TEACHER"]),
            CreatorRelation::NotCreator
        ));
        assert!(!can_manage_snippet(
            &roles(&["TA"]),
            CreatorRelation::Creator
        ));
        assert!(!can_manage_snippet(
            &roles(&["STUDENT"]),
            CreatorRelation::Creator
        ));
    }

    #[test]
    fn handling_side_effect_decisions() {
        assert_eq!(handling_after_staff_answer("open"), "answered");
        assert_eq!(handling_after_staff_answer("assigned"), "answered");
        assert_eq!(handling_after_staff_answer("escalated"), "answered");
        assert_eq!(handling_after_staff_answer("resolved"), "resolved");
        assert_eq!(handling_after_reopen(AssigneePresence::Present), "assigned");
        assert_eq!(handling_after_reopen(AssigneePresence::Absent), "open");
    }
}
