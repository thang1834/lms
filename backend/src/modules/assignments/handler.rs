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
//! publishes.
//!
//! The examiner slice (migration 0028) adds the `EXAMINER`
//! assigned scope of RBAC matrix 3.6: whoever may update an
//! assignment (`SUPER_ADMIN`/`ACADEMIC_MANAGER` whole center,
//! `TEACHER` own classes; TA never manages) assigns active
//! `EXAMINER` accounts of the same center to grade it, and an
//! examiner then sees exactly the assigned assignments, reads
//! their submission sheet and rubric, and grades with score,
//! feedback and per-criterion rubric scores like a TA. An
//! examiner never publishes grades, never edits the assignment,
//! rubric or weight, and never reads the class gradebook;
//! anything not assigned answers the same not-found as a missing
//! record. Removing an examiner soft-deletes the assignment row,
//! so the same examiner can be assigned again later.
//!
//! Shared classes (feature 96, migration 0056) add an in-class
//! access level for a colleague: `view` reads the class
//! assignment list, `grade`/`admin` additionally read the
//! submission sheet and rubric and grade (plain and rubric),
//! while creating/editing assignments, publishing grades and
//! the gradebook stay with the main teacher and managers. The
//! grant is scoped to one class and never widens center-wide
//! permissions.
//!
//! The rubric slice (migration 0025) adds one live rubric per
//! assignment: criteria whose max scores sum exactly to the
//! assignment scale, replaced as a whole by whoever may update the
//! assignment (TA reads only), and per-criterion grading that
//! writes the summed total back to the submission score, so the
//! gradebook needs no second source of truth. Plain grading and
//! resubmitting clear the criterion breakdown. `PARENT` reads the
//! rubric and the published criterion breakdown of a linked child
//! (CHILD scope, RBAC matrix 3.6); the assignment list and the
//! submission sheet still answer not-found to a parent.
//!
//! The weighted-gradebook slice (migration 0027) adds a per-
//! assignment `weight` coefficient (default 1, so older assignments
//! keep the previous unweighted mean) and a weighted average
//! percent per gradebook row: each visible graded cell contributes
//! `score / maxScore * weight`, divided by the summed weights of
//! those cells. `PARENT` also reads the gradebook itself in CHILD
//! scope: only rows of actively linked, actively enrolled children
//! and only published scores, exactly like the student's own row.
//!
//! The exam gradebook slice (migration 0045, FR-QUIZ-03) adds
//! quiz columns to the same read model: every published or
//! closed quiz of the class is a column, the cell is the
//! student's best submitted attempt by percent (each paper's
//! max score can differ with question points, so percent is
//! the comparable unit), and the plain/weighted averages
//! include that percent with the quiz `gradebook_weight`
//! coefficient. An exam score is visible as soon as it is
//! submitted -- the student already sees it on the attempt --
//! so quiz cells have no publish masking. Draft quizzes never
//! appear, exactly like draft assignments.
//!
//! The gradebook-configure slice (migration 0029) adds the
//! course-level component weights of RBAC matrix 3.6
//! (attendance/homework/midterm/final project, integer percents
//! summing to 100, defaults 10/30/20/40): a TEACHER proposes
//! weights for a course of a class they teach or assist, an
//! `ACADEMIC_MANAGER`/`SUPER_ADMIN` approves (applying them as the
//! course configuration) or rejects with a reason, the proposer
//! never reviews their own proposal, and one pending proposal per
//! course blocks the next with 409. The class gradebook itself
//! keeps averaging assignment cells by `assignments.weight`;
//! attendance/midterm/final component scores do not exist yet, so
//! no component formula is invented here.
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
use crate::modules::notifications::triggers;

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
const DEFAULT_WEIGHT: f64 = 1.0;
const MAX_WEIGHT: f64 = 100.0;
const MAX_RUBRIC_CRITERIA: usize = 20;
const MAX_CRITERION_COMMENT_CHARS: usize = 1000;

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
    /// Gradebook coefficient: how strongly this assignment counts
    /// in the weighted average (default 1).
    pub weight: f64,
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
    /// Gradebook coefficient, greater than 0 and at most 100;
    /// default 1.
    pub weight: Option<f64>,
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
    pub weight: Option<f64>,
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
    /// Gradebook coefficient of the assignment (default 1).
    pub weight: f64,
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
    /// Gradebook coefficient of this column (default 1).
    pub weight: f64,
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

/// One quiz column of the gradebook (published or closed
/// quizzes only; drafts never appear).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GradebookQuiz {
    pub id: String,
    pub title: String,
    /// `quick`, `midterm` or `final_module`.
    pub quiz_kind: String,
    /// Gradebook coefficient of this column (default 1).
    pub weight: f64,
    /// `published` or `closed`.
    pub status: String,
}

/// One exam score cell: the student's best submitted attempt
/// on the quiz, by percent. `score`/`maxScore`/`percent` are
/// null until a submitted attempt exists; an in-progress or
/// expired attempt alone does not count as submitted.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GradebookQuizCell {
    pub quiz_id: String,
    pub submitted: bool,
    /// Submitted attempts behind this cell.
    pub attempt_count: i64,
    pub score: Option<f64>,
    pub max_score: Option<f64>,
    /// Best attempt percent (0-100, two decimals); the value
    /// the gradebook averages include.
    pub percent: Option<f64>,
}

/// One student row of the gradebook. A student only ever receives
/// their own row and a parent only the rows of their linked,
/// actively enrolled children; staff receive every actively
/// enrolled student (plus withdrawn students who submitted
/// something).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GradebookRow {
    pub student_user_id: String,
    pub student_name: String,
    pub student_email: String,
    pub cells: Vec<GradebookCell>,
    /// Exam cells aligned with `ClassGradebook.quizzes`.
    pub quiz_cells: Vec<GradebookQuizCell>,
    /// Mean of score/maxScore over visible graded cells, percent
    /// (0-100) with two decimals; null when nothing visible is
    /// graded.
    pub average_percent: Option<f64>,
    /// Weighted mean over the same visible graded cells:
    /// sum(score/maxScore * weight) / sum(weight), percent (0-100)
    /// with two decimals; null when nothing visible is graded.
    /// With every weight at the default 1 it equals
    /// `averagePercent`.
    pub weighted_average_percent: Option<f64>,
    /// Summed weights of the visible graded cells behind
    /// `weightedAveragePercent`; 0 when nothing visible is graded.
    pub graded_weight_total: f64,
}

/// Class gradebook: published assignments and published/closed
/// quizzes as columns (each with its weight), students as rows
/// with plain and weighted average percents over both kinds of
/// graded cells. Draft assignments and quizzes never appear.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ClassGradebook {
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub assignments: Vec<GradebookAssignment>,
    pub quizzes: Vec<GradebookQuiz>,
    pub rows: Vec<GradebookRow>,
}

/// One examiner assigned to grade an assignment, with who made
/// the assignment. Removing the examiner soft-deletes the row, so
/// the same examiner can be assigned again later.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AssignmentExaminer {
    pub id: String,
    pub assignment_id: String,
    pub examiner_user_id: String,
    pub examiner_name: String,
    pub examiner_email: String,
    pub assigned_by_name: Option<String>,
    pub assigned_at: String,
}

/// Assign one active `EXAMINER` account of the same center to
/// grade the assignment.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssignExaminerRequest {
    pub examiner_user_id: String,
}

/// One active `EXAMINER` account of the center that is not yet
/// assigned to the assignment, offered to whoever manages its
/// examiners.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ExaminerCandidate {
    pub user_id: String,
    pub full_name: String,
    pub email: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListExaminerCandidatesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Case-insensitive substring match on name or email.
    pub search: Option<String>,
}

/// Approved gradebook component weights of one course, in integer
/// percents summing to exactly 100. A course nobody configured yet
/// reads as the defaults (attendance 10, homework 30, midterm 20,
/// final project 40) with `isDefault` true and no updater.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GradebookConfig {
    pub course_id: String,
    pub course_code: String,
    pub course_name: String,
    pub attendance_weight: i32,
    pub homework_weight: i32,
    pub midterm_weight: i32,
    pub final_project_weight: i32,
    /// Always 100: the four component weights sum to it.
    pub total_weight: i32,
    /// True when no proposal was ever approved for the course and
    /// the returned weights are the built-in defaults.
    pub is_default: bool,
    pub updated_by_name: Option<String>,
    pub updated_at: Option<String>,
}

/// One proposed set of gradebook component weights for a course.
/// `pending` waits for an `ACADEMIC_MANAGER`/`SUPER_ADMIN` review (the
/// proposer never reviews their own proposal); `approved` was
/// applied as the course configuration; `rejected` kept the
/// previous configuration and carries the rejection reason.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GradebookConfigProposal {
    pub id: String,
    pub course_id: String,
    pub attendance_weight: i32,
    pub homework_weight: i32,
    pub midterm_weight: i32,
    pub final_project_weight: i32,
    /// Always 100: the four component weights sum to it.
    pub total_weight: i32,
    /// `pending`, `approved` or `rejected`.
    pub status: String,
    pub proposed_by_user_id: String,
    pub proposed_by_name: String,
    pub proposed_at: String,
    pub reviewed_by_name: Option<String>,
    pub reviewed_at: Option<String>,
    /// Mandatory reason stored when the proposal was rejected.
    pub rejection_reason: Option<String>,
}

/// Propose new gradebook component weights for a course: integer
/// percents between 0 and 100 summing to exactly 100.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateGradebookConfigProposalRequest {
    pub attendance_weight: i32,
    pub homework_weight: i32,
    pub midterm_weight: i32,
    pub final_project_weight: i32,
}

/// Reject a pending gradebook weight proposal with a reason the
/// proposer can read.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RejectGradebookConfigProposalRequest {
    /// Why the proposal is rejected (required, at most 1000
    /// characters).
    pub reason: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListGradebookConfigProposalsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional `pending`/`approved`/`rejected` filter.
    pub status: Option<String>,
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
    /// EXAMINER assigned to grade one assignment of the class
    /// (ASSIGNED scope, RBAC matrix 3.6). Narrower than staff
    /// reach: grading and reading that assignment only, never
    /// editing it, publishing grades or reading the gradebook.
    Examiner,
    /// TEACHER granted in-class access to a shared class
    /// (feature 96): reads the assignment list; `grade`/`admin`
    /// additionally grade through `grading_reach_shared`.
    /// Never staff reach, so no creating/editing assignments,
    /// publishing grades or gradebook.
    SharedView,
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

/// Whether the caller holds a live examiner assignment for the
/// assignment (or, at class level, for any assignment of the
/// class), as a two-variant enum.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallerExaminerAssignment {
    Assigned,
    NotAssigned,
}

/// In-class access level granted to the caller on a shared
/// class (feature 96), weakest to strongest.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallerSharedAccess {
    None,
    View,
    Grade,
    Admin,
}

impl CallerSharedAccess {
    fn from_level(level: Option<&str>) -> Self {
        match level {
            Some("view") => Self::View,
            Some("grade") => Self::Grade,
            Some("admin") => Self::Admin,
            _ => Self::None,
        }
    }

    /// Whether the level opens the submission sheet and
    /// grading (`grade` and `admin`, never `view`).
    fn can_grade(self) -> bool {
        matches!(self, Self::Grade | Self::Admin)
    }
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

/// Examiner reach: the `EXAMINER` role plus a live assignment to
/// grade this assignment. The role alone opens nothing, and an
/// assignment row alone opens nothing for another role.
fn examiner_reach(
    roles: &[String],
    examiner_assignment: CallerExaminerAssignment,
) -> Option<ClassReach> {
    if examiner_assignment == CallerExaminerAssignment::Assigned
        && roles.iter().any(|role| role == "EXAMINER")
    {
        Some(ClassReach::Examiner)
    } else {
        None
    }
}

/// Who may read a submission sheet and grade it: staff reach
/// (center or assigned class) or an examiner assigned to this
/// assignment. Publishing, editing and the gradebook keep using
/// `staff_reach` / `class_reach`, which exclude the examiner.
fn grading_reach(
    roles: &[String],
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
    examiner_assignment: CallerExaminerAssignment,
) -> Option<ClassReach> {
    staff_reach(class_reach(roles, assignment, enrollment))
        .or_else(|| examiner_reach(roles, examiner_assignment))
}

/// Class reach including a shared-class grant: existing
/// reach first, else a TEACHER holding any in-class level
/// reads as `SharedView`. The grant alone opens nothing for
/// another role, and `SharedView` is never staff reach.
fn class_reach_shared(
    roles: &[String],
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
    shared: CallerSharedAccess,
) -> Option<ClassReach> {
    class_reach(roles, assignment, enrollment).or_else(|| {
        if shared != CallerSharedAccess::None && roles.iter().any(|role| role == "TEACHER") {
            Some(ClassReach::SharedView)
        } else {
            None
        }
    })
}

/// Grading reach including a shared-class grant: staff or
/// examiner reach first, else a TEACHER with in-class
/// `grade`/`admin` grades like an assigned teacher. `view`
/// never grades.
fn grading_reach_shared(
    roles: &[String],
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
    examiner_assignment: CallerExaminerAssignment,
    shared: CallerSharedAccess,
) -> Option<ClassReach> {
    grading_reach(roles, assignment, enrollment, examiner_assignment).or_else(|| {
        if shared.can_grade() && roles.iter().any(|role| role == "TEACHER") {
            Some(ClassReach::SharedView)
        } else {
            None
        }
    })
}

/// Who may manage the examiners of an assignment: whoever may
/// update the assignment itself — `SUPER_ADMIN` and
/// `ACADEMIC_MANAGER` for the whole center, `TEACHER` for own
/// classes. `CLASS_COORDINATOR` and TA read/grade in their scope
/// but never manage examiner assignments.
fn examiner_manager_reach(roles: &[String], assignment: CallerAssignment) -> Option<ClassReach> {
    if roles
        .iter()
        .any(|role| matches!(role.as_str(), "SUPER_ADMIN" | "ACADEMIC_MANAGER"))
    {
        Some(ClassReach::Center)
    } else if assignment == CallerAssignment::Assigned && roles.iter().any(|role| role == "TEACHER")
    {
        Some(ClassReach::Assigned)
    } else {
        None
    }
}

/// Whether the caller teaches (or assists) a live class of the
/// course, as a two-variant enum instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallerCourseTeaching {
    Teaches,
    DoesNotTeach,
}

/// How far a caller reaches into one course's gradebook weight
/// configuration (`gradebook:configure`, RBAC matrix 3.6).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GradebookConfigReach {
    /// `SUPER_ADMIN`/`ACADEMIC_MANAGER`: the whole center, proposes
    /// and reviews.
    Manager,
    /// TEACHER of a class of the course: reads and proposes,
    /// never reviews.
    Teacher,
}

/// Gradebook-configure scope: managers reach every course of the
/// center, a teacher only a course of a class they teach or
/// assist. Every other role (`CLASS_COORDINATOR`, TA, `EXAMINER`,
/// `STUDENT`, `PARENT`, `PLATFORM_ADMIN`) reaches nothing here; the
/// permission grant already refuses them, and this keeps the
/// handler correct even for a mixed-role account.
fn gradebook_config_reach(
    roles: &[String],
    teaching: CallerCourseTeaching,
) -> Option<GradebookConfigReach> {
    if roles
        .iter()
        .any(|role| matches!(role.as_str(), "SUPER_ADMIN" | "ACADEMIC_MANAGER"))
    {
        Some(GradebookConfigReach::Manager)
    } else if teaching == CallerCourseTeaching::Teaches
        && roles.iter().any(|role| role == "TEACHER")
    {
        Some(GradebookConfigReach::Teacher)
    } else {
        None
    }
}

/// Who may review (approve/reject) one proposal: a manager who is
/// not the proposer. Four eyes: a TEACHER never reviews, and a
/// manager who proposed the weights waits for another manager.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ProposalReview {
    Allowed,
    /// TEACHER scope proposes but never reviews.
    NotManager,
    /// The proposer cannot review their own proposal.
    SelfReview,
}

/// Whether the caller proposed the weights under review, as a
/// two-variant enum instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ProposerRelation {
    IsProposer,
    IsNotProposer,
}

fn proposal_review(reach: GradebookConfigReach, proposer: ProposerRelation) -> ProposalReview {
    match (reach, proposer) {
        (GradebookConfigReach::Teacher, _) => ProposalReview::NotManager,
        (GradebookConfigReach::Manager, ProposerRelation::IsProposer) => ProposalReview::SelfReview,
        (GradebookConfigReach::Manager, ProposerRelation::IsNotProposer) => ProposalReview::Allowed,
    }
}

/// Default component weights of an unconfigured course
/// (architecture section 12): attendance, homework, midterm,
/// final project.
const DEFAULT_GRADEBOOK_WEIGHTS: [i32; 4] = [10, 30, 20, 40];
const MAX_REJECTION_REASON_CHARS: usize = 1000;

/// Component weights are integer percents between 0 and 100
/// summing to exactly 100; the database CHECKs repeat both rules.
/// A wrong total answers its own 422 code (like the rubric total)
/// so the client can show the current sum, an out-of-range part
/// is a plain validation error.
fn validate_gradebook_weights(weights: [i32; 4]) -> Result<[i32; 4], ApiError> {
    if weights.iter().any(|weight| !(0..=100).contains(weight)) {
        return Err(ApiError::validation(
            "each gradebook weight must be an integer percent between 0 and 100.",
        ));
    }
    if weights.iter().sum::<i32>() != 100 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "GRADEBOOK_CONFIG_WEIGHTS_TOTAL_MISMATCH",
            "Gradebook component weights must sum to exactly 100 percent.",
        ));
    }
    Ok(weights)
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

/// Gradebook coefficient: finite, greater than 0 and at most 100,
/// stored with two decimals like the NUMERIC(6,2) column. A value
/// that rounds to 0.00 is refused so the stored weight stays
/// positive.
fn validate_weight(raw: Option<f64>) -> Result<f64, ApiError> {
    let weight = raw.unwrap_or(DEFAULT_WEIGHT);
    if !weight.is_finite() || weight <= 0.0 || weight > MAX_WEIGHT {
        return Err(ApiError::validation(
            "weight must be greater than 0 and at most 100.",
        ));
    }
    let weight = round_two_decimals(weight);
    if weight <= 0.0 {
        return Err(ApiError::validation(
            "weight must be greater than 0 and at most 100.",
        ));
    }
    Ok(weight)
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

/// Exact equality at the stored two-decimal precision, compared in
/// cents so rubric totals never depend on float representation.
fn same_two_decimals(left: f64, right: f64) -> bool {
    // Scores are bounded by the 1000-point scale, far inside i64.
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "score cents are bounded by the 1000-point scale"
    )]
    let cents = |value: f64| (value * 100.0).round() as i64;
    cents(left) == cents(right)
}

/// One validated assignment payload, ready to store.
struct ValidatedAssignment {
    title: String,
    description: Option<String>,
    max_score: f64,
    weight: f64,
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
        weight: validate_weight(request.weight)?,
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

/// Weighted mean percentage over visible graded cells
/// (score, maxScore, weight): each cell is normalized to a percent
/// of its own scale first, then weighted, so assignments on
/// different scales stay comparable. Returns the percent (0-100,
/// two decimals) and the summed weights behind it; the percent is
/// null and the total 0 when no visible cell is graded.
fn weighted_average_percent(cells: &[(f64, f64, f64)]) -> (Option<f64>, f64) {
    let weight_total: f64 = cells.iter().map(|(_, _, weight)| weight).sum();
    if cells.is_empty() || weight_total <= 0.0 {
        return (None, 0.0);
    }
    let weighted_total: f64 = cells
        .iter()
        .map(|(score, max_score, weight)| score / max_score * 100.0 * weight)
        .sum();
    (
        Some(round_two_decimals(weighted_total / weight_total)),
        round_two_decimals(weight_total),
    )
}

/// Best submitted attempt of one student on one quiz, chosen
/// by percent because each generated paper's max score can
/// differ with the drawn questions' points. Ties keep the
/// earlier attempt in the input order. Returns
/// (score, maxScore, percent) with the percent rounded to two
/// decimals, or `None` when nothing was submitted.
fn best_quiz_attempt(attempts: &[(f64, f64)]) -> Option<(f64, f64, f64)> {
    let mut best: Option<(f64, f64, f64)> = None;
    for &(score, max_score) in attempts {
        if max_score <= 0.0 {
            continue;
        }
        let percent = score / max_score * 100.0;
        if best.is_none_or(|(_, _, best_percent)| percent > best_percent) {
            best = Some((score, max_score, round_two_decimals(percent)));
        }
    }
    best
}

/// Who is reading the class gradebook; the row set and the masking
/// of unpublished scores depend on it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GradebookViewer {
    /// Manager (whole center) or TEACHER/TA assigned to the class:
    /// the full roster, unpublished scores visible.
    Staff,
    /// STUDENT actively enrolled: only their own row, published
    /// scores only.
    Student,
    /// PARENT with a linked child actively enrolled in the class
    /// (CHILD scope, RBAC matrix 3.6): only the linked children's
    /// rows, published scores only.
    Parent,
}

/// Gradebook read scope: staff reach first, then an enrolled
/// student, then a parent with a linked enrolled child. Everyone
/// else (unlinked parent, parent whose child is not actively
/// enrolled, platform account) reads the same not-found as a
/// missing class.
fn gradebook_viewer(
    roles: &[String],
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
    parent_link: ParentLink,
) -> Option<GradebookViewer> {
    if staff_reach(class_reach(roles, assignment, enrollment)).is_some() {
        return Some(GradebookViewer::Staff);
    }
    if enrollment == CallerEnrollment::Enrolled && roles.iter().any(|role| role == "STUDENT") {
        return Some(GradebookViewer::Student);
    }
    if parent_link == ParentLink::Linked && roles.iter().any(|role| role == "PARENT") {
        return Some(GradebookViewer::Parent);
    }
    None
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
    /// Live examiner assignment to any assignment of this class;
    /// lets an examiner discover the class in the assignment list
    /// without opening the whole class.
    examiner_assignment: CallerExaminerAssignment,
    /// In-class access level granted to the caller (feature 96).
    shared_access: CallerSharedAccess,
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
                 AS caller_enrolled, \
             EXISTS( \
                 SELECT 1 FROM assignment_examiners ae \
                 JOIN assignments a ON a.id = ae.assignment_id \
                 WHERE ae.class_id = c.id \
                   AND ae.examiner_user_id = $3::uuid \
                   AND ae.deleted_at IS NULL AND a.deleted_at IS NULL) \
                 AS caller_examiner_assigned, \
             (SELECT sct.access_level FROM shared_class_teachers sct \
              WHERE sct.class_id = c.id AND sct.user_id = $3::uuid \
                AND sct.center_id = c.center_id \
                AND sct.deleted_at IS NULL) AS caller_shared_access \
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
        examiner_assignment: if row.try_get::<bool, _>("caller_examiner_assigned")? {
            CallerExaminerAssignment::Assigned
        } else {
            CallerExaminerAssignment::NotAssigned
        },
        shared_access: CallerSharedAccess::from_level(
            row.try_get::<Option<String>, _>("caller_shared_access")?
                .as_deref(),
        ),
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
    weight: f64,
    due_at: Option<String>,
    allow_late: bool,
    grades_published: bool,
    seconds_after_due: Option<i64>,
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
    examiner_assignment: CallerExaminerAssignment,
    /// In-class access level granted to the caller (feature 96).
    shared_access: CallerSharedAccess,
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
             a.max_score::float8 AS max_score, \
             a.weight::float8 AS weight, a.due_at::text AS due_at, \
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
                 AS caller_enrolled, \
             EXISTS( \
                 SELECT 1 FROM assignment_examiners ae \
                 WHERE ae.assignment_id = a.id \
                   AND ae.examiner_user_id = $3::uuid \
                   AND ae.deleted_at IS NULL) \
                 AS caller_examiner_assigned, \
             (SELECT sct.access_level FROM shared_class_teachers sct \
              WHERE sct.class_id = c.id AND sct.user_id = $3::uuid \
                AND sct.center_id = c.center_id \
                AND sct.deleted_at IS NULL) AS caller_shared_access \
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
        weight: row.try_get("weight")?,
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
        examiner_assignment: if row.try_get::<bool, _>("caller_examiner_assigned")? {
            CallerExaminerAssignment::Assigned
        } else {
            CallerExaminerAssignment::NotAssigned
        },
        shared_access: CallerSharedAccess::from_level(
            row.try_get::<Option<String>, _>("caller_shared_access")?
                .as_deref(),
        ),
    })
}

impl AssignmentScope {
    fn reach(&self, roles: &[String]) -> Option<ClassReach> {
        class_reach_shared(roles, self.assignment, self.enrollment, self.shared_access)
    }

    /// Staff reach or an examiner assigned to this assignment:
    /// the submission-sheet and grading scope.
    fn grading_reach(&self, roles: &[String]) -> Option<ClassReach> {
        grading_reach_shared(
            roles,
            self.assignment,
            self.enrollment,
            self.examiner_assignment,
            self.shared_access,
        )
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
             a.weight::float8 AS weight, \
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
        weight: row.try_get("weight")?,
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
    description = "Assignments of one class, newest deadline first; TEACHER/TA only assigned classes, STUDENT only enrolled classes and published assignments with their own submission (score hidden until grades are published), EXAMINER only assignments they are assigned to grade. Requires permission assignments:read.",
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
    // An examiner reaches the class only through assignments they
    // are assigned to grade; the queries below filter to exactly
    // those, so other assignments of the class stay invisible.
    let Some(reach) = class_reach_shared(
        &roles,
        class.assignment,
        class.enrollment,
        class.shared_access,
    )
    .or_else(|| examiner_reach(&roles, class.examiner_assignment)) else {
        return Err(class_not_found());
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let student_only = reach == ClassReach::Enrolled;
    let examiner_only = reach == ClassReach::Examiner;
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM assignments a \
         WHERE a.class_id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL \
           AND (NOT $3 OR a.status = 'published') \
           AND (NOT $4 OR EXISTS( \
               SELECT 1 FROM assignment_examiners ae \
               WHERE ae.assignment_id = a.id \
                 AND ae.examiner_user_id = $5::uuid \
                 AND ae.deleted_at IS NULL))",
    )
    .bind(&class.class_id)
    .bind(&center_id)
    .bind(student_only)
    .bind(examiner_only)
    .bind(caller.user_id())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(
        "SELECT a.id::text AS id, a.class_id::text AS class_id, \
             c.code AS class_code, c.name AS class_name, a.title, \
             a.description, a.status, a.max_score::float8 AS max_score, \
             a.weight::float8 AS weight, \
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
           AND (NOT $7 OR EXISTS( \
               SELECT 1 FROM assignment_examiners ae \
               WHERE ae.assignment_id = a.id \
                 AND ae.examiner_user_id = $4::uuid \
                 AND ae.deleted_at IS NULL)) \
         ORDER BY a.due_at DESC NULLS LAST, a.created_at DESC \
         LIMIT $5 OFFSET $6",
    )
    .bind(&class.class_id)
    .bind(&center_id)
    .bind(student_only)
    .bind(caller.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .bind(examiner_only)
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
    description = "Create an assignment for one class with title, optional description, max score scale (default 10), gradebook weight coefficient (greater than 0, at most 100, default 1), optional deadline, late policy and draft/published status; TEACHER only own classes, a cancelled class refuses. Requires permission assignments:create.",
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
              weight, due_at, allow_late, created_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::numeric, \
                 $7::numeric, $8::timestamptz, $9, $10::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&class.class_id)
    .bind(&validated.title)
    .bind(validated.description.as_deref())
    .bind(&validated.status)
    .bind(validated.max_score)
    .bind(validated.weight)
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
    description = "Partially update an assignment (title, description, max score, gradebook weight coefficient, deadline, late policy, draft/published); TEACHER only own classes, lowering maxScore below an existing grade is refused. Requires permission assignments:update.",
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
    let weight = match request.weight {
        None => current.weight,
        Some(raw) => validate_weight(Some(raw))?,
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
    // A live rubric's criteria sum to the assignment scale, so the
    // scale cannot move away from that total; edit the rubric
    // first (its own total check then applies to the new scale).
    let rubric_total: Option<f64> = sqlx::query_scalar(
        "SELECT sum(c.max_score)::float8 FROM rubric_criteria c \
         JOIN assignment_rubrics r ON r.id = c.rubric_id \
         WHERE r.assignment_id = $1::uuid AND r.deleted_at IS NULL \
           AND c.deleted_at IS NULL",
    )
    .bind(&scope.assignment_id)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(total) = rubric_total {
        if !same_two_decimals(total, max_score) {
            return Err(rubric_total_mismatch());
        }
    }
    sqlx::query(
        "UPDATE assignments SET title = $3, description = $4, status = $5, \
             max_score = $6::numeric, weight = $7::numeric, \
             due_at = $8::timestamptz, allow_late = $9, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&scope.assignment_id)
    .bind(&center_id)
    .bind(&title)
    .bind(description.as_deref())
    .bind(&status)
    .bind(max_score)
    .bind(weight)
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
    // New content clears the grade above; the rubric breakdown of
    // the old content goes with it.
    sqlx::query(
        "UPDATE submission_criterion_scores \
         SET deleted_at = now(), updated_at = now() \
         WHERE submission_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&submission_id)
    .execute(&mut *tx)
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
/// sheet for staff; TEACHER/TA only assigned classes, EXAMINER
/// only assignments they are assigned to grade.
#[utoipa::path(
    get,
    path = "/api/v1/assignments/{id}/submissions",
    tag = "assignments",
    description = "Submission sheet of one assignment: actively enrolled students with their submission, late flag and grade (null fields when not submitted), plus submitted/graded/late counts; TEACHER/TA only assigned classes, EXAMINER only assignments they are assigned to grade. Requires permission submissions:read.",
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
    if scope.grading_reach(&roles).is_none() {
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
        weight: scope.weight,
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
    description = "Grade one submission with a score between 0 and the assignment maxScore plus optional feedback; TEACHER/TA only assigned classes, EXAMINER only assignments they are assigned to grade. The student sees the grade only after grades are published. Requires permission grades:update.",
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
    if scope.grading_reach(&roles).is_none() {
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
    // A plain grade replaces any rubric breakdown, so the stored
    // total never disagrees with a stale per-criterion split.
    sqlx::query(
        "UPDATE submission_criterion_scores \
         SET deleted_at = now(), updated_at = now() \
         WHERE submission_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&submission_id)
    .execute(&mut *tx)
    .await?;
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
    // Announce only when grades are already published; the
    // helper returns nothing while unpublished so a result
    // never leaks through a notification.
    let graded_at: Option<String> = row.try_get("graded_at")?;
    let deliveries = triggers::grade_updated_deliveries_tx(
        &mut tx,
        &center_id,
        &submission_id,
        graded_at.as_deref().unwrap_or_default(),
    )
    .await?;
    let trigger_events = triggers::emit_trigger_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        triggers::TriggerBatch {
            kind: "grade_updated",
            category: "LEARNING",
            link_path: Some("/dashboard/assignments"),
            deliveries,
        },
    )
    .await?;
    tx.commit().await?;
    triggers::publish_trigger_events(&state, &center_id, &trigger_events);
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
    // Lock the assignment row so the publish transition (and
    // its announcement) is decided against the live state,
    // not the scope loaded before the transaction.
    let was_published: Option<bool> = sqlx::query_scalar(
        "SELECT grades_published FROM assignments \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&scope.assignment_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(was_published) = was_published else {
        return Err(assignment_not_found());
    };
    let published_at: Option<String> = sqlx::query_scalar(
        "UPDATE assignments \
         SET grades_published = $3, \
             grades_published_at = CASE WHEN $3 THEN now() ELSE NULL END, \
             updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL \
         RETURNING grades_published_at::text",
    )
    .bind(&scope.assignment_id)
    .bind(&center_id)
    .bind(request.published)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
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
    // Announce only the unpublished -> published transition,
    // to graded students and their linked parents; hiding
    // grades again never notifies.
    let deliveries = if request.published && !was_published {
        triggers::grades_published_deliveries_tx(
            &mut tx,
            &center_id,
            &scope.assignment_id,
            published_at.as_deref().unwrap_or_default(),
        )
        .await?
    } else {
        Vec::new()
    };
    let trigger_events = triggers::emit_trigger_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        triggers::TriggerBatch {
            kind: "grades_published",
            category: "LEARNING",
            link_path: Some("/dashboard/assignments"),
            deliveries,
        },
    )
    .await?;
    tx.commit().await?;
    triggers::publish_trigger_events(&state, &center_id, &trigger_events);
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

/// `GET /api/v1/classes/{id}/gradebook` — gradebook of one class
/// with plain and weighted average percents; a student receives
/// only their own row and a parent only their linked children's
/// rows, published scores only.
#[utoipa::path(
    get,
    path = "/api/v1/classes/{id}/gradebook",
    tag = "assignments",
    description = "Gradebook of one class: published assignments and published/closed quizzes as columns with their weight coefficient, students as rows with submitted/late/score assignment cells and best-submitted-attempt quiz cells (score, maxScore, percent), averagePercent and weightedAveragePercent (both percent 0-100 over visible graded cells of both kinds, each normalized to percent; the weighted mean weights cells by their coefficient) plus gradedWeightTotal. Exam scores are visible once submitted, assignment scores follow publish masking. TEACHER/TA only assigned classes; STUDENT only their own row; PARENT only rows of linked, actively enrolled children. Requires permission gradebook:read.",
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
    let parent_link = if roles.iter().any(|role| role == "PARENT") {
        parent_has_linked_child_in_class(&state.pool, &center_id, &class.class_id, caller.user_id())
            .await?
    } else {
        ParentLink::NotLinked
    };
    let Some(viewer) = gradebook_viewer(&roles, class.assignment, class.enrollment, parent_link)
    else {
        return Err(class_not_found());
    };
    // Staff see unpublished scores; a student or parent row masks
    // them exactly like the student's own assignment list.
    let reach = match viewer {
        GradebookViewer::Staff => {
            staff_reach(class_reach(&roles, class.assignment, class.enrollment))
                .unwrap_or(ClassReach::Center)
        }
        GradebookViewer::Student | GradebookViewer::Parent => ClassReach::Enrolled,
    };
    let assignment_rows = sqlx::query(
        "SELECT id::text AS id, title, max_score::float8 AS max_score, \
             weight::float8 AS weight, \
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
            weight: row.try_get("weight")?,
            due_at: row.try_get("due_at")?,
            grades_published: row.try_get("grades_published")?,
        });
    }
    let quiz_rows = sqlx::query(
        "SELECT id::text AS id, title, quiz_kind, \
             gradebook_weight::float8 AS weight, status \
         FROM quizzes \
         WHERE class_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
           AND status IN ('published', 'closed') \
         ORDER BY created_at ASC, id ASC",
    )
    .bind(&class.class_id)
    .bind(&center_id)
    .fetch_all(&state.pool)
    .await?;
    let mut quizzes = Vec::with_capacity(quiz_rows.len());
    for row in &quiz_rows {
        quizzes.push(GradebookQuiz {
            id: row.try_get("id")?,
            title: row.try_get("title")?,
            quiz_kind: row.try_get("quiz_kind")?,
            weight: row.try_get("weight")?,
            status: row.try_get("status")?,
        });
    }
    // Staff get the roster; a student row set is exactly
    // themselves; a parent gets exactly their linked, actively
    // enrolled children.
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
           AND (CASE WHEN $4::uuid IS NOT NULL \
                     THEN EXISTS( \
                              SELECT 1 FROM parent_student_links l \
                              JOIN enrollments pe \
                                  ON pe.student_id = l.student_user_id \
                                 AND pe.class_id = $1::uuid \
                                 AND pe.status = 'active' \
                                 AND pe.deleted_at IS NULL \
                              WHERE l.parent_user_id = $4::uuid \
                                AND l.student_user_id = u.id \
                                AND l.center_id = $2::uuid \
                                AND l.deleted_at IS NULL) \
                     WHEN $3::uuid IS NOT NULL \
                     THEN u.id = $3::uuid \
                     ELSE e.status = 'active' \
                          OR EXISTS( \
                              SELECT 1 FROM assignment_submissions s \
                              JOIN assignments a ON a.id = s.assignment_id \
                              WHERE s.class_id = $1::uuid \
                                AND s.student_id = u.id \
                                AND s.deleted_at IS NULL \
                                AND a.deleted_at IS NULL \
                                AND a.status = 'published') \
                          OR EXISTS( \
                              SELECT 1 FROM quiz_attempts qa \
                              JOIN quizzes qz ON qz.id = qa.quiz_id \
                              WHERE qa.class_id = $1::uuid \
                                AND qa.student_id = u.id \
                                AND qa.deleted_at IS NULL \
                                AND qa.status = 'submitted' \
                                AND qz.deleted_at IS NULL \
                                AND qz.status IN ('published', 'closed')) \
                END) \
         ORDER BY u.full_name, u.email",
    )
    .bind(&class.class_id)
    .bind(&center_id)
    .bind(if viewer == GradebookViewer::Student {
        Some(caller.user_id())
    } else {
        None
    })
    .bind(if viewer == GradebookViewer::Parent {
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
    let attempt_rows = sqlx::query(
        "SELECT qa.quiz_id::text AS quiz_id, \
             qa.student_id::text AS student_user_id, \
             qa.score::float8 AS score, \
             qa.max_score::float8 AS max_score \
         FROM quiz_attempts qa \
         JOIN quizzes qz ON qz.id = qa.quiz_id \
         WHERE qa.class_id = $1::uuid AND qa.center_id = $2::uuid \
           AND qa.deleted_at IS NULL AND qa.status = 'submitted' \
           AND qa.score IS NOT NULL \
           AND qz.deleted_at IS NULL \
           AND qz.status IN ('published', 'closed') \
         ORDER BY qa.submitted_at ASC, qa.id ASC",
    )
    .bind(&class.class_id)
    .bind(&center_id)
    .fetch_all(&state.pool)
    .await?;
    // (quiz, student) -> submitted (score, maxScore) list; the
    // best by percent becomes the cell.
    let mut attempts_by_key: std::collections::HashMap<(String, String), Vec<(f64, f64)>> =
        std::collections::HashMap::new();
    for row in &attempt_rows {
        attempts_by_key
            .entry((
                row.try_get::<String, _>("quiz_id")?,
                row.try_get::<String, _>("student_user_id")?,
            ))
            .or_default()
            .push((row.try_get("score")?, row.try_get("max_score")?));
    }
    let mut rows = Vec::with_capacity(student_rows.len());
    for student in &student_rows {
        let student_user_id: String = student.try_get("student_user_id")?;
        let mut cells = Vec::with_capacity(assignments.len());
        let mut graded: Vec<(f64, f64)> = Vec::new();
        let mut weighted_graded: Vec<(f64, f64, f64)> = Vec::new();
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
                weighted_graded.push((score, assignment.max_score, assignment.weight));
            }
            cells.push(GradebookCell {
                assignment_id: assignment.id.clone(),
                submitted: found.is_some(),
                is_late: found.map(|cell| cell.0),
                score,
            });
        }
        let mut quiz_cells = Vec::with_capacity(quizzes.len());
        for quiz in &quizzes {
            let attempts = attempts_by_key
                .get(&(quiz.id.clone(), student_user_id.clone()))
                .map_or(&[][..], Vec::as_slice);
            let best = best_quiz_attempt(attempts);
            if let Some((_, _, percent)) = best {
                graded.push((percent, 100.0));
                weighted_graded.push((percent, 100.0, quiz.weight));
            }
            quiz_cells.push(GradebookQuizCell {
                quiz_id: quiz.id.clone(),
                submitted: best.is_some(),
                attempt_count: i64::try_from(attempts.len()).unwrap_or(0),
                score: best.map(|(score, _, _)| score),
                max_score: best.map(|(_, max_score, _)| max_score),
                percent: best.map(|(_, _, percent)| percent),
            });
        }
        let (weighted_average, graded_weight_total) = weighted_average_percent(&weighted_graded);
        rows.push(GradebookRow {
            student_user_id,
            student_name: student.try_get("student_name")?,
            student_email: student.try_get("student_email")?,
            average_percent: average_percent(&graded),
            weighted_average_percent: weighted_average,
            graded_weight_total,
            cells,
            quiz_cells,
        });
    }
    Ok(Envelope::ok(ClassGradebook {
        class_id: class.class_id,
        class_code: class.class_code,
        class_name: class.class_name,
        assignments,
        quizzes,
        rows,
    }))
}

// ---------------------------------------------------------------------
// Rubric endpoints
// ---------------------------------------------------------------------

/// One grading criterion of an assignment rubric.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RubricCriterion {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    /// Highest score this criterion can award, two decimals.
    pub max_score: f64,
    /// Display order, starting at 0.
    pub sort_order: i32,
}

/// The live rubric of one assignment. `rubricId` is null and
/// `criteria` empty when no rubric exists yet; `criteriaTotal`
/// always equals the assignment `maxScore` when a rubric exists.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AssignmentRubric {
    pub assignment_id: String,
    pub class_id: String,
    pub title: String,
    /// Score scale of the assignment the criteria sum to.
    pub max_score: f64,
    pub grades_published: bool,
    pub rubric_id: Option<String>,
    pub criteria_total: f64,
    pub criteria: Vec<RubricCriterion>,
}

/// One criterion of a rubric replacement. Send the existing `id`
/// to keep a criterion (and its awarded scores) across a rename or
/// reorder; omit it for a new criterion. Criteria left out are
/// removed, unless they already carry awarded scores.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RubricCriterionInput {
    pub id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    /// Highest score this criterion can award, greater than 0.
    pub max_score: f64,
}

/// Replace the whole rubric of an assignment: 1 to 20 criteria
/// whose max scores sum exactly to the assignment `maxScore`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertRubricRequest {
    pub criteria: Vec<RubricCriterionInput>,
}

/// One awarded criterion score of a rubric grading.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CriterionScoreInput {
    pub criterion_id: String,
    /// Awarded score between 0 and the criterion max score.
    pub score: f64,
    /// Optional per-criterion comment shown with the breakdown.
    pub comment: Option<String>,
}

/// Grade one submission by rubric: exactly one score per live
/// criterion; the summed total becomes the submission score.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GradeRubricRequest {
    pub criterion_scores: Vec<CriterionScoreInput>,
    /// Overall grader feedback; omit or empty clears the previous.
    pub feedback: Option<String>,
}

/// One criterion with the score awarded to a submission. For a
/// student or parent the score/comment stay null until the grades
/// are published, exactly like the total.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CriterionScoreEntry {
    pub criterion_id: String,
    pub title: String,
    pub description: Option<String>,
    pub max_score: f64,
    pub sort_order: i32,
    pub score: Option<f64>,
    pub comment: Option<String>,
}

/// The rubric breakdown of one submission. `criteria` is empty
/// when the assignment has no rubric (plain grading); the total
/// then is the plain score under the same publish masking.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SubmissionRubricGrade {
    pub submission_id: String,
    pub assignment_id: String,
    pub student_user_id: String,
    pub student_name: String,
    pub max_score: f64,
    pub grades_published: bool,
    pub total_score: Option<f64>,
    pub feedback: Option<String>,
    pub graded_by_name: Option<String>,
    pub graded_at: Option<String>,
    pub criteria: Vec<CriterionScoreEntry>,
}

fn rubric_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "RUBRIC_NOT_FOUND",
        "Assignment rubric was not found.",
    )
}

fn rubric_total_mismatch() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "RUBRIC_TOTAL_MISMATCH",
        "Rubric criteria max scores must sum to the assignment max score.",
    )
}

fn rubric_criterion_in_use() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "RUBRIC_CRITERION_IN_USE",
        "Rubric already has awarded criterion scores; re-grade instead of removing it.",
    )
}

/// One validated rubric criterion, ready to store.
#[derive(Debug)]
struct ValidatedCriterion {
    id: Option<String>,
    title: String,
    description: Option<String>,
    max_score: f64,
}

/// Shape validation of a rubric replacement (count, titles,
/// per-criterion scale, duplicate kept ids). The sum against the
/// assignment scale is checked separately under the advisory lock
/// so it cannot race a maxScore update.
fn validate_rubric_criteria(
    inputs: Vec<RubricCriterionInput>,
) -> Result<Vec<ValidatedCriterion>, ApiError> {
    if inputs.is_empty() || inputs.len() > MAX_RUBRIC_CRITERIA {
        return Err(ApiError::validation(
            "criteria must contain between 1 and 20 items.",
        ));
    }
    let mut seen_ids: Vec<String> = Vec::new();
    // Capacity is clamped to the validated criteria cap so the
    // allocation size never depends on unbounded client input.
    let mut criteria = Vec::with_capacity(inputs.len().min(MAX_RUBRIC_CRITERIA));
    for input in inputs {
        let id = match input.id {
            None => None,
            Some(raw) => {
                let raw = raw.trim().to_string();
                if uuid::Uuid::parse_str(&raw).is_err() || seen_ids.contains(&raw) {
                    return Err(ApiError::validation(
                        "criterion id must be a unique UUID of this rubric.",
                    ));
                }
                seen_ids.push(raw.clone());
                Some(raw)
            }
        };
        if !input.max_score.is_finite() || input.max_score <= 0.0 || input.max_score > MAX_MAX_SCORE
        {
            return Err(ApiError::validation(
                "criterion maxScore must be greater than 0 and at most 1000.",
            ));
        }
        criteria.push(ValidatedCriterion {
            id,
            title: validate_title(&input.title)?,
            description: clean_text(
                input.description,
                MAX_DESCRIPTION_CHARS,
                "description must be at most 5000 characters.",
            )?,
            max_score: round_two_decimals(input.max_score),
        });
    }
    Ok(criteria)
}

/// The criteria max scores must sum exactly to the assignment
/// scale (two decimals), so a rubric total needs no normalization
/// before it lands in the gradebook.
fn check_rubric_total(
    criteria: &[ValidatedCriterion],
    assignment_max_score: f64,
) -> Result<(), ApiError> {
    let total: f64 = criteria.iter().map(|criterion| criterion.max_score).sum();
    if !same_two_decimals(total, assignment_max_score) {
        return Err(rubric_total_mismatch());
    }
    Ok(())
}

/// One validated awarded criterion score.
#[derive(Debug)]
struct ValidatedCriterionScore {
    criterion_id: String,
    score: f64,
    comment: Option<String>,
}

/// A rubric grading must score every live criterion exactly once,
/// each within its own scale; the returned total is the sum.
fn validate_criterion_scores(
    inputs: Vec<CriterionScoreInput>,
    criteria: &[(String, f64)],
) -> Result<(Vec<ValidatedCriterionScore>, f64), ApiError> {
    if inputs.len() != criteria.len() {
        return Err(ApiError::validation(
            "criterionScores must score every rubric criterion exactly once.",
        ));
    }
    // Inputs already match the stored criteria count; the clamp
    // keeps the allocation bounded by the rubric criteria cap.
    let mut scores = Vec::with_capacity(inputs.len().min(MAX_RUBRIC_CRITERIA));
    let mut total = 0.0;
    for input in inputs {
        let Some((_, criterion_max)) = criteria
            .iter()
            .find(|(criterion_id, _)| *criterion_id == input.criterion_id)
        else {
            return Err(ApiError::validation(
                "criterionScores must score every rubric criterion exactly once.",
            ));
        };
        if scores
            .iter()
            .any(|score: &ValidatedCriterionScore| score.criterion_id == input.criterion_id)
        {
            return Err(ApiError::validation(
                "criterionScores must score every rubric criterion exactly once.",
            ));
        }
        let score = validate_score(input.score, *criterion_max)?;
        total += score;
        scores.push(ValidatedCriterionScore {
            criterion_id: input.criterion_id,
            score,
            comment: clean_text(
                input.comment,
                MAX_CRITERION_COMMENT_CHARS,
                "comment must be at most 1000 characters.",
            )?,
        });
    }
    Ok((scores, round_two_decimals(total)))
}

/// Whether the caller is a parent with an active link relevant to
/// the read, as a two-variant enum instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ParentLink {
    Linked,
    NotLinked,
}

/// Who is reading a rubric or a criterion breakdown; the masking
/// of unpublished scores depends on it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RubricViewer {
    Staff,
    Student,
    Parent,
}

/// Rubric read scope: staff reach (center or assigned class,
/// including TA and `CLASS_COORDINATOR`) always; a student only an
/// enrolled class and a published assignment; a parent only a
/// linked child in the class and a published assignment. Everyone
/// else reads the same not-found as a missing assignment.
fn rubric_viewer(
    roles: &[String],
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
    parent_link: ParentLink,
    examiner_assignment: CallerExaminerAssignment,
    assignment_status: &str,
) -> Option<RubricViewer> {
    // Staff and an examiner assigned to this assignment read the
    // rubric like graders, drafts included.
    if grading_reach(roles, assignment, enrollment, examiner_assignment).is_some() {
        return Some(RubricViewer::Staff);
    }
    if assignment_status != "published" {
        return None;
    }
    if enrollment == CallerEnrollment::Enrolled && roles.iter().any(|role| role == "STUDENT") {
        return Some(RubricViewer::Student);
    }
    if parent_link == ParentLink::Linked && roles.iter().any(|role| role == "PARENT") {
        return Some(RubricViewer::Parent);
    }
    None
}

/// Whether the caller has an actively linked child actively
/// enrolled in the class (the parent rubric-read scope).
async fn parent_has_linked_child_in_class(
    pool: &sqlx::PgPool,
    center_id: &str,
    class_id: &str,
    caller_user_id: &str,
) -> Result<ParentLink, ApiError> {
    let linked: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
             SELECT 1 FROM parent_student_links l \
             JOIN enrollments e ON e.student_id = l.student_user_id \
                 AND e.class_id = $2::uuid AND e.status = 'active' \
                 AND e.deleted_at IS NULL \
             WHERE l.parent_user_id = $1::uuid \
               AND l.center_id = $3::uuid AND l.deleted_at IS NULL)",
    )
    .bind(caller_user_id)
    .bind(class_id)
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(if linked {
        ParentLink::Linked
    } else {
        ParentLink::NotLinked
    })
}

/// Whether the caller is actively linked to one student (the
/// parent criterion-breakdown scope).
async fn parent_linked_to_student(
    pool: &sqlx::PgPool,
    center_id: &str,
    student_user_id: &str,
    caller_user_id: &str,
) -> Result<ParentLink, ApiError> {
    let linked: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
             SELECT 1 FROM parent_student_links \
             WHERE parent_user_id = $1::uuid \
               AND student_user_id = $2::uuid \
               AND center_id = $3::uuid AND deleted_at IS NULL)",
    )
    .bind(caller_user_id)
    .bind(student_user_id)
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(if linked {
        ParentLink::Linked
    } else {
        ParentLink::NotLinked
    })
}

/// Reads the live rubric of one assignment in response shape.
async fn load_rubric(
    pool: &sqlx::PgPool,
    center_id: &str,
    scope: &AssignmentScope,
) -> Result<AssignmentRubric, ApiError> {
    let rubric_id: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM assignment_rubrics \
         WHERE assignment_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&scope.assignment_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    let mut criteria = Vec::new();
    if let Some(rubric_id) = &rubric_id {
        let rows = sqlx::query(
            "SELECT id::text AS id, title, description, \
                 max_score::float8 AS max_score, sort_order \
             FROM rubric_criteria \
             WHERE rubric_id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL \
             ORDER BY sort_order, created_at",
        )
        .bind(rubric_id)
        .bind(center_id)
        .fetch_all(pool)
        .await?;
        for row in &rows {
            criteria.push(RubricCriterion {
                id: row.try_get("id")?,
                title: row.try_get("title")?,
                description: row.try_get("description")?,
                max_score: row.try_get("max_score")?,
                sort_order: row.try_get("sort_order")?,
            });
        }
    }
    let criteria_total = round_two_decimals(
        criteria
            .iter()
            .map(|criterion| criterion.max_score)
            .sum::<f64>(),
    );
    Ok(AssignmentRubric {
        assignment_id: scope.assignment_id.clone(),
        class_id: scope.class_id.clone(),
        title: scope.title.clone(),
        max_score: scope.max_score,
        grades_published: scope.grades_published,
        rubric_id,
        criteria_total,
        criteria,
    })
}

/// `GET /api/v1/assignments/{id}/rubric` — the live rubric of one
/// assignment; staff, enrolled students (published only) and
/// parents of a linked enrolled child (published only).
#[utoipa::path(
    get,
    path = "/api/v1/assignments/{id}/rubric",
    tag = "assignments",
    description = "Live grading rubric of one assignment (criteria in order, max scores summing to the assignment maxScore; rubricId null and no criteria when none exists). TEACHER/TA only assigned classes, EXAMINER only assignments they are assigned to grade, STUDENT only enrolled classes and published assignments, PARENT only a linked enrolled child and published assignments. Requires permission assignments:read.",
    params(("id" = String, Path, description = "Assignment id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Assignment rubric", body = Envelope<AssignmentRubric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_rubric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(assignment_id): Path<String>,
) -> Result<Json<Envelope<AssignmentRubric>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "assignments:read").await?;
    let center_id = require_center(&caller)?;
    let scope =
        load_assignment_scope(&state.pool, &center_id, &assignment_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    let parent_link = if roles.iter().any(|role| role == "PARENT") {
        parent_has_linked_child_in_class(&state.pool, &center_id, &scope.class_id, caller.user_id())
            .await?
    } else {
        ParentLink::NotLinked
    };
    if rubric_viewer(
        &roles,
        scope.assignment,
        scope.enrollment,
        parent_link,
        scope.examiner_assignment,
        &scope.status,
    )
    .is_none()
        && scope.grading_reach(&roles).is_none()
    {
        return Err(assignment_not_found());
    }
    Ok(Envelope::ok(
        load_rubric(&state.pool, &center_id, &scope).await?,
    ))
}

/// `PUT /api/v1/assignments/{id}/rubric` — create or replace the
/// whole rubric; TEACHER only own classes, TA reads only. A
/// criterion carrying awarded scores cannot be removed or shrunk
/// below an awarded score.
#[utoipa::path(
    put,
    path = "/api/v1/assignments/{id}/rubric",
    tag = "assignments",
    description = "Create or replace the whole rubric of one assignment with 1-20 criteria whose max scores sum exactly to the assignment maxScore (422 RUBRIC_TOTAL_MISMATCH otherwise). Send an existing criterion id to keep it and its awarded scores; removing a criterion with awarded scores or shrinking it below one is refused (422 RUBRIC_CRITERION_IN_USE / GRADE_OUT_OF_RANGE). TEACHER only own classes. Requires permission assignments:update.",
    params(("id" = String, Path, description = "Assignment id (UUID)")),
    request_body = UpsertRubricRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Stored assignment rubric", body = Envelope<AssignmentRubric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn upsert_rubric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(assignment_id): Path<String>,
    Json(request): Json<UpsertRubricRequest>,
) -> Result<Json<Envelope<AssignmentRubric>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "assignments:update").await?;
    let center_id = require_center(&caller)?;
    let criteria = validate_rubric_criteria(request.criteria)?;
    let scope =
        load_assignment_scope(&state.pool, &center_id, &assignment_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if staff_reach(scope.reach(&roles)).is_none() {
        return Err(assignment_not_found());
    }
    let mut tx = state.pool.begin().await?;
    // Same advisory lock as grading and assignment update, so the
    // total check, the scale and awarded scores cannot interleave.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("assignment:{}", scope.assignment_id))
        .execute(&mut *tx)
        .await?;
    let fresh_max_score: Option<f64> = sqlx::query_scalar(
        "SELECT max_score::float8 FROM assignments \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&scope.assignment_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(fresh_max_score) = fresh_max_score else {
        return Err(assignment_not_found());
    };
    check_rubric_total(&criteria, fresh_max_score)?;
    let existing_rubric_id: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM assignment_rubrics \
         WHERE assignment_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&scope.assignment_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    // Existing live criteria with their highest awarded score.
    let existing_rows = match &existing_rubric_id {
        None => Vec::new(),
        Some(rubric_id) => {
            sqlx::query(
                "SELECT c.id::text AS id, \
                     (SELECT max(s.score)::float8 \
                      FROM submission_criterion_scores s \
                      WHERE s.criterion_id = c.id AND s.deleted_at IS NULL) \
                         AS highest_awarded \
                 FROM rubric_criteria c \
                 WHERE c.rubric_id = $1::uuid AND c.deleted_at IS NULL",
            )
            .bind(rubric_id)
            .fetch_all(&mut *tx)
            .await?
        }
    };
    let mut existing: Vec<(String, Option<f64>)> = Vec::with_capacity(existing_rows.len());
    for row in &existing_rows {
        existing.push((row.try_get("id")?, row.try_get("highest_awarded")?));
    }
    for criterion in &criteria {
        if let Some(id) = &criterion.id {
            let Some((_, highest_awarded)) =
                existing.iter().find(|(existing_id, _)| existing_id == id)
            else {
                return Err(ApiError::validation(
                    "criterion id must be a unique UUID of this rubric.",
                ));
            };
            if let Some(highest) = highest_awarded {
                if criterion.max_score < *highest {
                    return Err(ApiError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "GRADE_OUT_OF_RANGE",
                        "Criterion maxScore must not be lower than an awarded score.",
                    ));
                }
            }
        }
    }
    for (existing_id, highest_awarded) in &existing {
        let kept = criteria
            .iter()
            .any(|criterion| criterion.id.as_deref() == Some(existing_id.as_str()));
        if !kept && highest_awarded.is_some() {
            return Err(rubric_criterion_in_use());
        }
    }
    let rubric_id = match &existing_rubric_id {
        Some(rubric_id) => {
            sqlx::query(
                "UPDATE assignment_rubrics SET updated_at = now() \
                 WHERE id = $1::uuid AND deleted_at IS NULL",
            )
            .bind(rubric_id)
            .execute(&mut *tx)
            .await?;
            rubric_id.clone()
        }
        None => {
            sqlx::query_scalar(
                "INSERT INTO assignment_rubrics \
                     (center_id, class_id, assignment_id, created_by) \
                 VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid) \
                 RETURNING id::text",
            )
            .bind(&center_id)
            .bind(&scope.class_id)
            .bind(&scope.assignment_id)
            .bind(caller.user_id())
            .fetch_one(&mut *tx)
            .await?
        }
    };
    // Remove criteria the replacement left out (guarded above).
    sqlx::query(
        "UPDATE rubric_criteria SET deleted_at = now(), updated_at = now() \
         WHERE rubric_id = $1::uuid AND deleted_at IS NULL \
           AND NOT (id::text = ANY($2))",
    )
    .bind(&rubric_id)
    .bind(
        criteria
            .iter()
            .filter_map(|criterion| criterion.id.clone())
            .collect::<Vec<String>>(),
    )
    .execute(&mut *tx)
    .await?;
    for (index, criterion) in criteria.iter().enumerate() {
        let sort_order = i32::try_from(index).unwrap_or(i32::MAX);
        match &criterion.id {
            Some(id) => {
                sqlx::query(
                    "UPDATE rubric_criteria \
                     SET title = $3, description = $4, \
                         max_score = $5::numeric, sort_order = $6, \
                         updated_at = now() \
                     WHERE id = $1::uuid AND rubric_id = $2::uuid \
                       AND deleted_at IS NULL",
                )
                .bind(id)
                .bind(&rubric_id)
                .bind(&criterion.title)
                .bind(criterion.description.as_deref())
                .bind(criterion.max_score)
                .bind(sort_order)
                .execute(&mut *tx)
                .await?;
            }
            None => {
                sqlx::query(
                    "INSERT INTO rubric_criteria \
                         (center_id, class_id, assignment_id, rubric_id, \
                          title, description, max_score, sort_order) \
                     VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, \
                             $5, $6, $7::numeric, $8)",
                )
                .bind(&center_id)
                .bind(&scope.class_id)
                .bind(&scope.assignment_id)
                .bind(&rubric_id)
                .bind(&criterion.title)
                .bind(criterion.description.as_deref())
                .bind(criterion.max_score)
                .bind(sort_order)
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        if existing_rubric_id.is_some() {
            "assignment_rubric.updated"
        } else {
            "assignment_rubric.created"
        },
        "assignment_rubric",
        &rubric_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_rubric(&state.pool, &center_id, &scope).await?,
    ))
}

/// `DELETE /api/v1/assignments/{id}/rubric` — soft-delete the
/// rubric and its criteria; refused once criterion scores exist.
#[utoipa::path(
    delete,
    path = "/api/v1/assignments/{id}/rubric",
    tag = "assignments",
    description = "Soft-delete the rubric and its criteria of one assignment; refused with 422 RUBRIC_CRITERION_IN_USE once any criterion score was awarded, and 404 RUBRIC_NOT_FOUND when no rubric exists. TEACHER only own classes. Requires permission assignments:update.",
    params(("id" = String, Path, description = "Assignment id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Assignment without a rubric", body = Envelope<AssignmentRubric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_rubric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(assignment_id): Path<String>,
) -> Result<Json<Envelope<AssignmentRubric>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "assignments:update").await?;
    let center_id = require_center(&caller)?;
    let scope =
        load_assignment_scope(&state.pool, &center_id, &assignment_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if staff_reach(scope.reach(&roles)).is_none() {
        return Err(assignment_not_found());
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("assignment:{}", scope.assignment_id))
        .execute(&mut *tx)
        .await?;
    let rubric_id: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM assignment_rubrics \
         WHERE assignment_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&scope.assignment_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(rubric_id) = rubric_id else {
        return Err(rubric_not_found());
    };
    let awarded: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM submission_criterion_scores \
         WHERE rubric_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&rubric_id)
    .fetch_one(&mut *tx)
    .await?;
    if awarded > 0 {
        return Err(rubric_criterion_in_use());
    }
    sqlx::query(
        "UPDATE rubric_criteria SET deleted_at = now(), updated_at = now() \
         WHERE rubric_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&rubric_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE assignment_rubrics SET deleted_at = now(), updated_at = now() \
         WHERE id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&rubric_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "assignment_rubric.deleted",
        "assignment_rubric",
        &rubric_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_rubric(&state.pool, &center_id, &scope).await?,
    ))
}

/// Reads the rubric breakdown of one submission, masking scores
/// for a student/parent viewer while grades are unpublished.
async fn load_submission_rubric_grade(
    pool: &sqlx::PgPool,
    center_id: &str,
    scope: &AssignmentScope,
    submission_id: &str,
    viewer: RubricViewer,
) -> Result<SubmissionRubricGrade, ApiError> {
    let row = sqlx::query(
        "SELECT s.student_id::text AS student_user_id, \
             u.full_name AS student_name, s.score::float8 AS score, \
             s.feedback, g.full_name AS graded_by_name, \
             s.graded_at::text AS graded_at \
         FROM assignment_submissions s \
         JOIN users u ON u.id = s.student_id \
         LEFT JOIN users g ON g.id = s.graded_by \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL",
    )
    .bind(submission_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(submission_not_found());
    };
    let visible = viewer == RubricViewer::Staff || scope.grades_published;
    let criteria_rows = sqlx::query(
        "SELECT c.id::text AS criterion_id, c.title, c.description, \
             c.max_score::float8 AS max_score, c.sort_order, \
             s.score::float8 AS score, s.comment \
         FROM rubric_criteria c \
         JOIN assignment_rubrics r ON r.id = c.rubric_id \
         LEFT JOIN submission_criterion_scores s \
             ON s.criterion_id = c.id AND s.submission_id = $2::uuid \
            AND s.deleted_at IS NULL \
         WHERE r.assignment_id = $1::uuid AND r.center_id = $3::uuid \
           AND r.deleted_at IS NULL AND c.deleted_at IS NULL \
         ORDER BY c.sort_order, c.created_at",
    )
    .bind(&scope.assignment_id)
    .bind(submission_id)
    .bind(center_id)
    .fetch_all(pool)
    .await?;
    let mut criteria = Vec::with_capacity(criteria_rows.len());
    for criterion in &criteria_rows {
        criteria.push(CriterionScoreEntry {
            criterion_id: criterion.try_get("criterion_id")?,
            title: criterion.try_get("title")?,
            description: criterion.try_get("description")?,
            max_score: criterion.try_get("max_score")?,
            sort_order: criterion.try_get("sort_order")?,
            score: if visible {
                criterion.try_get("score")?
            } else {
                None
            },
            comment: if visible {
                criterion.try_get("comment")?
            } else {
                None
            },
        });
    }
    Ok(SubmissionRubricGrade {
        submission_id: submission_id.to_string(),
        assignment_id: scope.assignment_id.clone(),
        student_user_id: row.try_get("student_user_id")?,
        student_name: row.try_get("student_name")?,
        max_score: scope.max_score,
        grades_published: scope.grades_published,
        total_score: if visible { row.try_get("score")? } else { None },
        feedback: if visible {
            row.try_get("feedback")?
        } else {
            None
        },
        graded_by_name: if visible {
            row.try_get("graded_by_name")?
        } else {
            None
        },
        graded_at: if visible {
            row.try_get("graded_at")?
        } else {
            None
        },
        criteria,
    })
}

/// Resolves a submission to its assignment scope and student, the
/// shared first step of the rubric-grade endpoints. Out-of-scope
/// and missing submissions answer the same not-found.
async fn load_submission_scope(
    pool: &sqlx::PgPool,
    center_id: &str,
    submission_id: &str,
    caller_user_id: &str,
) -> Result<(AssignmentScope, String), ApiError> {
    if uuid::Uuid::parse_str(submission_id).is_err() {
        return Err(submission_not_found());
    }
    let row = sqlx::query(
        "SELECT assignment_id::text AS assignment_id, \
             student_id::text AS student_user_id \
         FROM assignment_submissions \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(submission_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(submission_not_found());
    };
    let assignment_id: String = row.try_get("assignment_id")?;
    let student_user_id: String = row.try_get("student_user_id")?;
    let scope = load_assignment_scope(pool, center_id, &assignment_id, caller_user_id).await?;
    Ok((scope, student_user_id))
}

/// `GET /api/v1/submissions/{id}/rubric-grade` — criterion
/// breakdown of one submission; staff always, the student and a
/// linked parent only with published scores visible.
#[utoipa::path(
    get,
    path = "/api/v1/submissions/{id}/rubric-grade",
    tag = "assignments",
    description = "Rubric breakdown of one submission: criteria with awarded score/comment and the total. Staff (TEACHER/TA assigned classes) and an EXAMINER assigned to the assignment always see scores; the student and a parent linked to the student see criteria with scores masked until grades are published. Requires permission submissions:read.",
    params(("id" = String, Path, description = "Submission id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Submission rubric breakdown", body = Envelope<SubmissionRubricGrade>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_submission_rubric_grade(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(submission_id): Path<String>,
) -> Result<Json<Envelope<SubmissionRubricGrade>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "submissions:read").await?;
    let center_id = require_center(&caller)?;
    let (scope, student_user_id) =
        load_submission_scope(&state.pool, &center_id, &submission_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    let viewer = if scope.grading_reach(&roles).is_some() {
        RubricViewer::Staff
    } else if scope.status == "published"
        && student_user_id == caller.user_id()
        && roles.iter().any(|role| role == "STUDENT")
    {
        RubricViewer::Student
    } else if scope.status == "published"
        && roles.iter().any(|role| role == "PARENT")
        && parent_linked_to_student(&state.pool, &center_id, &student_user_id, caller.user_id())
            .await?
            == ParentLink::Linked
    {
        RubricViewer::Parent
    } else {
        return Err(submission_not_found());
    };
    Ok(Envelope::ok(
        load_submission_rubric_grade(&state.pool, &center_id, &scope, &submission_id, viewer)
            .await?,
    ))
}

/// `PUT /api/v1/submissions/{id}/rubric-grade` — grade one
/// submission by rubric; the summed total becomes the submission
/// score the gradebook reads. TEACHER/TA only assigned classes.
#[utoipa::path(
    put,
    path = "/api/v1/submissions/{id}/rubric-grade",
    tag = "assignments",
    description = "Grade one submission by rubric: exactly one score per live criterion, each between 0 and the criterion maxScore (422 GRADE_OUT_OF_RANGE otherwise), optional per-criterion comment and overall feedback. The summed total becomes the submission score; the student sees it only after grades are published. 404 RUBRIC_NOT_FOUND when the assignment has no rubric. TEACHER/TA only assigned classes, EXAMINER only assignments they are assigned to grade. Requires permission grades:update.",
    params(("id" = String, Path, description = "Submission id (UUID)")),
    request_body = GradeRubricRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Rubric breakdown with the new total", body = Envelope<SubmissionRubricGrade>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn grade_submission_rubric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(submission_id): Path<String>,
    Json(request): Json<GradeRubricRequest>,
) -> Result<Json<Envelope<SubmissionRubricGrade>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "grades:update").await?;
    let center_id = require_center(&caller)?;
    let feedback = clean_text(
        request.feedback,
        MAX_FEEDBACK_CHARS,
        "feedback must be at most 2000 characters.",
    )?;
    let (scope, _student_user_id) =
        load_submission_scope(&state.pool, &center_id, &submission_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if scope.grading_reach(&roles).is_none() {
        return Err(submission_not_found());
    }
    let mut tx = state.pool.begin().await?;
    // Same advisory lock as rubric replacement and plain grading,
    // so criteria cannot change under a grading in flight.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("assignment:{}", scope.assignment_id))
        .execute(&mut *tx)
        .await?;
    let rubric_id: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM assignment_rubrics \
         WHERE assignment_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&scope.assignment_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(rubric_id) = rubric_id else {
        return Err(rubric_not_found());
    };
    let criteria_rows = sqlx::query(
        "SELECT id::text AS id, max_score::float8 AS max_score \
         FROM rubric_criteria \
         WHERE rubric_id = $1::uuid AND deleted_at IS NULL \
         ORDER BY sort_order, created_at",
    )
    .bind(&rubric_id)
    .fetch_all(&mut *tx)
    .await?;
    let mut criteria: Vec<(String, f64)> = Vec::with_capacity(criteria_rows.len());
    for row in &criteria_rows {
        criteria.push((row.try_get("id")?, row.try_get("max_score")?));
    }
    let (scores, total) = validate_criterion_scores(request.criterion_scores, &criteria)?;
    for score in &scores {
        sqlx::query(
            "INSERT INTO submission_criterion_scores \
                 (center_id, class_id, assignment_id, rubric_id, \
                  criterion_id, submission_id, score, comment, graded_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, \
                     $5::uuid, $6::uuid, $7::numeric, $8, $9::uuid) \
             ON CONFLICT (submission_id, criterion_id) \
                 WHERE deleted_at IS NULL \
             DO UPDATE SET score = EXCLUDED.score, \
                 comment = EXCLUDED.comment, \
                 graded_by = EXCLUDED.graded_by, updated_at = now()",
        )
        .bind(&center_id)
        .bind(&scope.class_id)
        .bind(&scope.assignment_id)
        .bind(&rubric_id)
        .bind(&score.criterion_id)
        .bind(&submission_id)
        .bind(score.score)
        .bind(score.comment.as_deref())
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
    }
    let updated: Option<String> = sqlx::query_scalar(
        "UPDATE assignment_submissions \
         SET score = $3::numeric, feedback = $4, \
             graded_by = $5::uuid, graded_at = now(), updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL \
         RETURNING graded_at::text",
    )
    .bind(&submission_id)
    .bind(&center_id)
    .bind(total)
    .bind(feedback.as_deref())
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    if updated.is_none() {
        return Err(submission_not_found());
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "submission.rubric_graded",
        "assignment_submission",
        &submission_id,
    )
    .await?;
    let deliveries = triggers::grade_updated_deliveries_tx(
        &mut tx,
        &center_id,
        &submission_id,
        updated.as_deref().unwrap_or_default(),
    )
    .await?;
    let trigger_events = triggers::emit_trigger_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        triggers::TriggerBatch {
            kind: "grade_updated",
            category: "LEARNING",
            link_path: Some("/dashboard/assignments"),
            deliveries,
        },
    )
    .await?;
    tx.commit().await?;
    triggers::publish_trigger_events(&state, &center_id, &trigger_events);
    Ok(Envelope::ok(
        load_submission_rubric_grade(
            &state.pool,
            &center_id,
            &scope,
            &submission_id,
            RubricViewer::Staff,
        )
        .await?,
    ))
}

// ---------------------------------------------------------------------
// Examiner assignment endpoints
// ---------------------------------------------------------------------

fn examiner_already_assigned() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "EXAMINER_ALREADY_ASSIGNED",
        "Examiner is already assigned to grade this assignment.",
    )
}

fn examiner_not_assigned() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "EXAMINER_NOT_ASSIGNED",
        "Examiner is not assigned to grade this assignment.",
    )
}

fn examiner_user_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "USER_NOT_FOUND",
        "User was not found.",
    )
}

/// Loads the assignment and checks the caller may manage its
/// examiners (whoever may update the assignment). Everyone else —
/// TA, `CLASS_COORDINATOR`, a teacher of another class, an
/// examiner — reads the same not-found as a missing assignment.
async fn load_examiner_manager_scope(
    state: &AppState,
    center_id: &str,
    assignment_id: &str,
    caller: &Authorized,
) -> Result<AssignmentScope, ApiError> {
    let scope =
        load_assignment_scope(&state.pool, center_id, assignment_id, caller.user_id()).await?;
    let roles = caller_roles(state, caller).await?;
    if examiner_manager_reach(&roles, scope.assignment).is_none() {
        return Err(assignment_not_found());
    }
    Ok(scope)
}

fn examiner_from_row(row: &sqlx::postgres::PgRow) -> Result<AssignmentExaminer, ApiError> {
    Ok(AssignmentExaminer {
        id: row.try_get("id")?,
        assignment_id: row.try_get("assignment_id")?,
        examiner_user_id: row.try_get("examiner_user_id")?,
        examiner_name: row.try_get("examiner_name")?,
        examiner_email: row.try_get("examiner_email")?,
        assigned_by_name: row.try_get("assigned_by_name")?,
        assigned_at: row.try_get("assigned_at")?,
    })
}

const EXAMINER_SELECT: &str = "SELECT ae.id::text AS id, \
     ae.assignment_id::text AS assignment_id, \
     ae.examiner_user_id::text AS examiner_user_id, \
     u.full_name AS examiner_name, u.email AS examiner_email, \
     b.full_name AS assigned_by_name, \
     ae.created_at::text AS assigned_at \
     FROM assignment_examiners ae \
     JOIN users u ON u.id = ae.examiner_user_id \
     LEFT JOIN users b ON b.id = ae.assigned_by";

/// `GET /api/v1/assignments/{id}/examiners` — examiners assigned
/// to grade one assignment; only whoever may update the
/// assignment manages the list.
#[utoipa::path(
    get,
    path = "/api/v1/assignments/{id}/examiners",
    tag = "assignments",
    description = "Examiners assigned to grade one assignment, paginated (default 20 per page), with who assigned each of them. SUPER_ADMIN/ACADEMIC_MANAGER whole center, TEACHER only own classes; TA and CLASS_COORDINATOR never manage examiner assignments. Requires permission assignments:update.",
    params(("id" = String, Path, description = "Assignment id (UUID)"), ListAssignmentsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of assigned examiners", body = Envelope<Vec<AssignmentExaminer>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_assignment_examiners(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(assignment_id): Path<String>,
    Query(query): Query<ListAssignmentsQuery>,
) -> Result<Json<Envelope<Vec<AssignmentExaminer>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "assignments:update").await?;
    let center_id = require_center(&caller)?;
    let scope = load_examiner_manager_scope(&state, &center_id, &assignment_id, &caller).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM assignment_examiners \
         WHERE assignment_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&scope.assignment_id)
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{EXAMINER_SELECT} \
         WHERE ae.assignment_id = $1::uuid AND ae.center_id = $2::uuid \
           AND ae.deleted_at IS NULL \
         ORDER BY u.full_name, u.email \
         LIMIT $3 OFFSET $4"
    )))
    .bind(&scope.assignment_id)
    .bind(&center_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(examiner_from_row(row)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `GET /api/v1/assignments/{id}/examiner-candidates` — active
/// `EXAMINER` accounts of the center not yet assigned to this
/// assignment, so the manager can pick from a list instead of
/// knowing a user id.
#[utoipa::path(
    get,
    path = "/api/v1/assignments/{id}/examiner-candidates",
    tag = "assignments",
    description = "Active EXAMINER accounts of the caller's center not yet assigned to grade this assignment, paginated (default 20 per page) and searchable by name or email. SUPER_ADMIN/ACADEMIC_MANAGER whole center, TEACHER only own classes. Requires permission assignments:update.",
    params(("id" = String, Path, description = "Assignment id (UUID)"), ListExaminerCandidatesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of examiner candidates", body = Envelope<Vec<ExaminerCandidate>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_examiner_candidates(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(assignment_id): Path<String>,
    Query(query): Query<ListExaminerCandidatesQuery>,
) -> Result<Json<Envelope<Vec<ExaminerCandidate>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "assignments:update").await?;
    let center_id = require_center(&caller)?;
    let scope = load_examiner_manager_scope(&state, &center_id, &assignment_id, &caller).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let search = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("%{}%", value.replace('%', "\\%").replace('_', "\\_")));
    let filter = "WHERE u.center_id = $1::uuid AND u.status = 'active' \
         AND EXISTS( \
             SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
             WHERE ur.user_id = u.id AND r.code = 'EXAMINER') \
         AND NOT EXISTS( \
             SELECT 1 FROM assignment_examiners ae \
             WHERE ae.assignment_id = $2::uuid \
               AND ae.examiner_user_id = u.id \
               AND ae.deleted_at IS NULL) \
         AND ($3::text IS NULL OR u.full_name ILIKE $3 OR u.email ILIKE $3)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM users u {filter}"
    )))
    .bind(&center_id)
    .bind(&scope.assignment_id)
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT u.id::text AS user_id, u.full_name, u.email \
         FROM users u {filter} \
         ORDER BY u.full_name, u.email \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(&scope.assignment_id)
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(ExaminerCandidate {
            user_id: row.try_get("user_id")?,
            full_name: row.try_get("full_name")?,
            email: row.try_get("email")?,
        });
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `POST /api/v1/assignments/{id}/examiners` — assign one active
/// `EXAMINER` account of the same center to grade the assignment.
/// A duplicate live assignment answers 409; an ineligible account
/// (missing, another center, inactive, not an examiner) answers
/// `USER_NOT_FOUND` like a missing account.
#[utoipa::path(
    post,
    path = "/api/v1/assignments/{id}/examiners",
    tag = "assignments",
    description = "Assign one active EXAMINER account of the same center to grade this assignment; the examiner then sees this assignment, its submission sheet and rubric, and grades it, but never publishes grades or reads the class gradebook. A duplicate live assignment answers 409 EXAMINER_ALREADY_ASSIGNED, an ineligible account 404 USER_NOT_FOUND. SUPER_ADMIN/ACADEMIC_MANAGER whole center, TEACHER only own classes. Requires permission assignments:update.",
    params(("id" = String, Path, description = "Assignment id (UUID)")),
    request_body = AssignExaminerRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Assigned examiner", body = Envelope<AssignmentExaminer>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn assign_examiner(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(assignment_id): Path<String>,
    Json(request): Json<AssignExaminerRequest>,
) -> Result<Json<Envelope<AssignmentExaminer>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "assignments:update").await?;
    let center_id = require_center(&caller)?;
    let scope = load_examiner_manager_scope(&state, &center_id, &assignment_id, &caller).await?;
    let examiner_user_id = request.examiner_user_id.trim().to_string();
    if uuid::Uuid::parse_str(&examiner_user_id).is_err() {
        return Err(examiner_user_not_found());
    }
    let mut tx = state.pool.begin().await?;
    // Serialize against a concurrent assign/remove of the same
    // assignment so the duplicate check cannot race the insert.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("assignment-examiners:{}", scope.assignment_id))
        .execute(&mut *tx)
        .await?;
    let eligible: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
             SELECT 1 FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id \
             WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
               AND u.status = 'active' AND r.code = 'EXAMINER')",
    )
    .bind(&examiner_user_id)
    .bind(&center_id)
    .fetch_one(&mut *tx)
    .await?;
    if !eligible {
        return Err(examiner_user_not_found());
    }
    let already_assigned: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
             SELECT 1 FROM assignment_examiners \
             WHERE assignment_id = $1::uuid \
               AND examiner_user_id = $2::uuid \
               AND deleted_at IS NULL)",
    )
    .bind(&scope.assignment_id)
    .bind(&examiner_user_id)
    .fetch_one(&mut *tx)
    .await?;
    if already_assigned {
        return Err(examiner_already_assigned());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "WITH inserted AS ( \
             INSERT INTO assignment_examiners \
                 (center_id, class_id, assignment_id, examiner_user_id, \
                  assigned_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid) \
             RETURNING id) \
         {EXAMINER_SELECT} \
         WHERE ae.id = (SELECT id FROM inserted)"
    )))
    .bind(&center_id)
    .bind(&scope.class_id)
    .bind(&scope.assignment_id)
    .bind(&examiner_user_id)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            examiner_already_assigned()
        }
        _ => ApiError::from(error),
    })?;
    let examiner = examiner_from_row(&row)?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "assignment_examiner.assigned",
        "assignment_examiner",
        &examiner.id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(examiner))
}

/// `DELETE /api/v1/assignments/{id}/examiners/{examinerUserId}` —
/// remove one examiner assignment (soft delete, so the same
/// examiner can be assigned again later). Grades the examiner
/// already gave stay untouched.
#[utoipa::path(
    delete,
    path = "/api/v1/assignments/{id}/examiners/{examinerUserId}",
    tag = "assignments",
    description = "Remove one examiner assignment of this assignment (soft delete; the same examiner can be assigned again later, grades already given stay). 404 EXAMINER_NOT_ASSIGNED when no live assignment exists for that examiner. SUPER_ADMIN/ACADEMIC_MANAGER whole center, TEACHER only own classes. Requires permission assignments:update.",
    params(("id" = String, Path, description = "Assignment id (UUID)"), ("examinerUserId" = String, Path, description = "Examiner user id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Removed examiner assignment", body = Envelope<AssignmentExaminer>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn remove_examiner(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((assignment_id, examiner_user_id)): Path<(String, String)>,
) -> Result<Json<Envelope<AssignmentExaminer>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "assignments:update").await?;
    let center_id = require_center(&caller)?;
    let scope = load_examiner_manager_scope(&state, &center_id, &assignment_id, &caller).await?;
    if uuid::Uuid::parse_str(&examiner_user_id).is_err() {
        return Err(examiner_not_assigned());
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("assignment-examiners:{}", scope.assignment_id))
        .execute(&mut *tx)
        .await?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "WITH removed AS ( \
             UPDATE assignment_examiners \
             SET deleted_at = now(), updated_at = now() \
             WHERE assignment_id = $1::uuid AND center_id = $2::uuid \
               AND examiner_user_id = $3::uuid AND deleted_at IS NULL \
             RETURNING id) \
         {EXAMINER_SELECT} \
         WHERE ae.id = (SELECT id FROM removed)"
    )))
    .bind(&scope.assignment_id)
    .bind(&center_id)
    .bind(&examiner_user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(examiner_not_assigned());
    };
    let examiner = examiner_from_row(&row)?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "assignment_examiner.removed",
        "assignment_examiner",
        &examiner.id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(examiner))
}

// ---------------------------------------------------------------------
// Course gradebook weight configuration (gradebook:configure)
// ---------------------------------------------------------------------

fn course_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "COURSE_NOT_FOUND",
        "Course was not found.",
    )
}

fn gradebook_proposal_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "GRADEBOOK_CONFIG_PROPOSAL_NOT_FOUND",
        "Gradebook configuration proposal was not found.",
    )
}

fn gradebook_proposal_pending() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "GRADEBOOK_CONFIG_PROPOSAL_PENDING",
        "A gradebook configuration proposal is already pending for this course.",
    )
}

fn gradebook_proposal_not_pending() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "GRADEBOOK_CONFIG_PROPOSAL_NOT_PENDING",
        "The gradebook configuration proposal was already reviewed.",
    )
}

/// One live course of the center plus the caller's
/// `gradebook:configure` reach into it. Another center's course,
/// a soft-deleted course and a course the teacher does not teach
/// all answer the same `COURSE_NOT_FOUND`.
struct GradebookCourseScope {
    course_id: String,
    course_code: String,
    course_name: String,
    reach: GradebookConfigReach,
}

async fn load_gradebook_course_scope(
    state: &AppState,
    center_id: &str,
    course_id: &str,
    caller: &Authorized,
) -> Result<GradebookCourseScope, ApiError> {
    if uuid::Uuid::parse_str(course_id).is_err() {
        return Err(course_not_found());
    }
    let row = sqlx::query(
        "SELECT c.id::text AS course_id, c.code AS course_code, \
             c.name AS course_name, \
             EXISTS( \
                 SELECT 1 FROM classes cl \
                 WHERE cl.course_id = c.id AND cl.center_id = c.center_id \
                   AND cl.deleted_at IS NULL \
                   AND (cl.teacher_id = $3::uuid \
                        OR cl.assistant_id = $3::uuid)) \
                 AS caller_teaches \
         FROM courses c \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL",
    )
    .bind(course_id)
    .bind(center_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(course_not_found());
    };
    let roles = caller_roles(state, caller).await?;
    let teaching = if row.try_get::<bool, _>("caller_teaches")? {
        CallerCourseTeaching::Teaches
    } else {
        CallerCourseTeaching::DoesNotTeach
    };
    let Some(reach) = gradebook_config_reach(&roles, teaching) else {
        return Err(course_not_found());
    };
    Ok(GradebookCourseScope {
        course_id: row.try_get("course_id")?,
        course_code: row.try_get("course_code")?,
        course_name: row.try_get("course_name")?,
        reach,
    })
}

fn gradebook_proposal_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<GradebookConfigProposal, ApiError> {
    let weights: [i32; 4] = [
        row.try_get("attendance_weight")?,
        row.try_get("homework_weight")?,
        row.try_get("midterm_weight")?,
        row.try_get("final_project_weight")?,
    ];
    Ok(GradebookConfigProposal {
        id: row.try_get("id")?,
        course_id: row.try_get("course_id")?,
        attendance_weight: weights[0],
        homework_weight: weights[1],
        midterm_weight: weights[2],
        final_project_weight: weights[3],
        total_weight: weights.iter().sum(),
        status: row.try_get("status")?,
        proposed_by_user_id: row.try_get("proposed_by_user_id")?,
        proposed_by_name: row.try_get("proposed_by_name")?,
        proposed_at: row.try_get("proposed_at")?,
        reviewed_by_name: row.try_get("reviewed_by_name")?,
        reviewed_at: row.try_get("reviewed_at")?,
        rejection_reason: row.try_get("rejection_reason")?,
    })
}

const GRADEBOOK_PROPOSAL_SELECT: &str = "SELECT p.id::text AS id, \
     p.course_id::text AS course_id, p.attendance_weight, \
     p.homework_weight, p.midterm_weight, p.final_project_weight, \
     p.status, p.proposed_by::text AS proposed_by_user_id, \
     u.full_name AS proposed_by_name, \
     p.created_at::text AS proposed_at, \
     r.full_name AS reviewed_by_name, \
     p.reviewed_at::text AS reviewed_at, p.rejection_reason \
     FROM gradebook_config_proposals p \
     JOIN users u ON u.id = p.proposed_by \
     LEFT JOIN users r ON r.id = p.reviewed_by";

/// `GET /api/v1/courses/{id}/gradebook-config` — approved
/// component weights of one course, or the 10/30/20/40 defaults
/// flagged `isDefault` when no proposal was ever approved.
#[utoipa::path(
    get,
    path = "/api/v1/courses/{id}/gradebook-config",
    tag = "assignments",
    description = "Approved gradebook component weights of one course (attendance/homework/midterm/final project, integer percents summing to 100); a course never configured answers the defaults 10/30/20/40 with isDefault true. SUPER_ADMIN/ACADEMIC_MANAGER whole center, TEACHER only courses of classes they teach or assist; another center's course answers COURSE_NOT_FOUND. Requires permission gradebook:configure.",
    params(("id" = String, Path, description = "Course id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Course gradebook configuration", body = Envelope<GradebookConfig>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_gradebook_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(course_id): Path<String>,
) -> Result<Json<Envelope<GradebookConfig>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "gradebook:configure").await?;
    let center_id = require_center(&caller)?;
    let scope = load_gradebook_course_scope(&state, &center_id, &course_id, &caller).await?;
    let row = sqlx::query(
        "SELECT g.attendance_weight, g.homework_weight, \
             g.midterm_weight, g.final_project_weight, \
             u.full_name AS updated_by_name, \
             g.updated_at::text AS updated_at \
         FROM gradebook_configs g \
         LEFT JOIN users u ON u.id = g.updated_by \
         WHERE g.course_id = $1::uuid AND g.center_id = $2::uuid \
           AND g.deleted_at IS NULL",
    )
    .bind(&scope.course_id)
    .bind(&center_id)
    .fetch_optional(&state.pool)
    .await?;
    let config = match row {
        Some(row) => {
            let weights: [i32; 4] = [
                row.try_get("attendance_weight")?,
                row.try_get("homework_weight")?,
                row.try_get("midterm_weight")?,
                row.try_get("final_project_weight")?,
            ];
            GradebookConfig {
                course_id: scope.course_id,
                course_code: scope.course_code,
                course_name: scope.course_name,
                attendance_weight: weights[0],
                homework_weight: weights[1],
                midterm_weight: weights[2],
                final_project_weight: weights[3],
                total_weight: weights.iter().sum(),
                is_default: false,
                updated_by_name: row.try_get("updated_by_name")?,
                updated_at: row.try_get("updated_at")?,
            }
        }
        None => GradebookConfig {
            course_id: scope.course_id,
            course_code: scope.course_code,
            course_name: scope.course_name,
            attendance_weight: DEFAULT_GRADEBOOK_WEIGHTS[0],
            homework_weight: DEFAULT_GRADEBOOK_WEIGHTS[1],
            midterm_weight: DEFAULT_GRADEBOOK_WEIGHTS[2],
            final_project_weight: DEFAULT_GRADEBOOK_WEIGHTS[3],
            total_weight: DEFAULT_GRADEBOOK_WEIGHTS.iter().sum(),
            is_default: true,
            updated_by_name: None,
            updated_at: None,
        },
    };
    Ok(Envelope::ok(config))
}

/// `GET /api/v1/courses/{id}/gradebook-config/proposals` —
/// pending proposal and review history of one course, newest
/// first.
#[utoipa::path(
    get,
    path = "/api/v1/courses/{id}/gradebook-config/proposals",
    tag = "assignments",
    description = "Gradebook weight proposals of one course (pending plus approved/rejected history), newest first, paginated (default 20 per page), optional status filter. SUPER_ADMIN/ACADEMIC_MANAGER whole center, TEACHER only courses of classes they teach or assist. Requires permission gradebook:configure.",
    params(("id" = String, Path, description = "Course id (UUID)"), ListGradebookConfigProposalsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of gradebook configuration proposals", body = Envelope<Vec<GradebookConfigProposal>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_gradebook_config_proposals(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(course_id): Path<String>,
    Query(query): Query<ListGradebookConfigProposalsQuery>,
) -> Result<Json<Envelope<Vec<GradebookConfigProposal>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "gradebook:configure").await?;
    let center_id = require_center(&caller)?;
    let scope = load_gradebook_course_scope(&state, &center_id, &course_id, &caller).await?;
    let status = match query.status.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(status @ ("pending" | "approved" | "rejected")) => Some(status.to_string()),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be pending, approved or rejected.",
            ))
        }
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM gradebook_config_proposals \
         WHERE course_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR status = $3)",
    )
    .bind(&scope.course_id)
    .bind(&center_id)
    .bind(&status)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{GRADEBOOK_PROPOSAL_SELECT} \
         WHERE p.course_id = $1::uuid AND p.center_id = $2::uuid \
           AND p.deleted_at IS NULL \
           AND ($3::text IS NULL OR p.status = $3) \
         ORDER BY p.created_at DESC, p.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&scope.course_id)
    .bind(&center_id)
    .bind(&status)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(gradebook_proposal_from_row(row)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `POST /api/v1/courses/{id}/gradebook-config/proposals` —
/// propose new component weights. One pending proposal per
/// course: a second proposal while one waits answers 409 and
/// never replaces the pending one.
#[utoipa::path(
    post,
    path = "/api/v1/courses/{id}/gradebook-config/proposals",
    tag = "assignments",
    description = "Propose gradebook component weights for one course (integer percents 0-100 summing to exactly 100; a wrong total answers 422 GRADEBOOK_CONFIG_WEIGHTS_TOTAL_MISMATCH). TEACHER only courses of classes they teach or assist, SUPER_ADMIN/ACADEMIC_MANAGER whole center. One pending proposal per course: a second one answers 409 GRADEBOOK_CONFIG_PROPOSAL_PENDING. Requires permission gradebook:configure.",
    params(("id" = String, Path, description = "Course id (UUID)")),
    request_body = CreateGradebookConfigProposalRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Created pending proposal", body = Envelope<GradebookConfigProposal>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_gradebook_config_proposal(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(course_id): Path<String>,
    Json(request): Json<CreateGradebookConfigProposalRequest>,
) -> Result<Json<Envelope<GradebookConfigProposal>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "gradebook:configure").await?;
    let center_id = require_center(&caller)?;
    let scope = load_gradebook_course_scope(&state, &center_id, &course_id, &caller).await?;
    let weights = validate_gradebook_weights([
        request.attendance_weight,
        request.homework_weight,
        request.midterm_weight,
        request.final_project_weight,
    ])?;
    let mut tx = state.pool.begin().await?;
    // Serialize proposals/reviews of the same course so the
    // one-pending check cannot race a concurrent insert or
    // approval.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("gradebook-config:{}", scope.course_id))
        .execute(&mut *tx)
        .await?;
    let pending_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
             SELECT 1 FROM gradebook_config_proposals \
             WHERE course_id = $1::uuid AND center_id = $2::uuid \
               AND status = 'pending' AND deleted_at IS NULL)",
    )
    .bind(&scope.course_id)
    .bind(&center_id)
    .fetch_one(&mut *tx)
    .await?;
    if pending_exists {
        return Err(gradebook_proposal_pending());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "WITH inserted AS ( \
             INSERT INTO gradebook_config_proposals \
                 (center_id, course_id, attendance_weight, \
                  homework_weight, midterm_weight, \
                  final_project_weight, proposed_by) \
             VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7::uuid) \
             RETURNING id) \
         {GRADEBOOK_PROPOSAL_SELECT} \
         WHERE p.id = (SELECT id FROM inserted)"
    )))
    .bind(&center_id)
    .bind(&scope.course_id)
    .bind(weights[0])
    .bind(weights[1])
    .bind(weights[2])
    .bind(weights[3])
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            gradebook_proposal_pending()
        }
        _ => ApiError::from(error),
    })?;
    let proposal = gradebook_proposal_from_row(&row)?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "gradebook_config.proposed",
        "gradebook_config_proposal",
        &proposal.id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(proposal))
}

/// Shared review gate for approve/reject: the course and proposal
/// must be inside the caller's scope (404 otherwise), only a
/// manager reviews, and never their own proposal.
async fn load_gradebook_proposal_for_review(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    scope: &GradebookCourseScope,
    proposal_id: &str,
    caller: &Authorized,
) -> Result<GradebookConfigProposal, ApiError> {
    if uuid::Uuid::parse_str(proposal_id).is_err() {
        return Err(gradebook_proposal_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{GRADEBOOK_PROPOSAL_SELECT} \
         WHERE p.id = $1::uuid AND p.course_id = $2::uuid \
           AND p.center_id = $3::uuid AND p.deleted_at IS NULL"
    )))
    .bind(proposal_id)
    .bind(&scope.course_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Err(gradebook_proposal_not_found());
    };
    let proposal = gradebook_proposal_from_row(&row)?;
    let proposer = if proposal.proposed_by_user_id == caller.user_id() {
        ProposerRelation::IsProposer
    } else {
        ProposerRelation::IsNotProposer
    };
    match proposal_review(scope.reach, proposer) {
        ProposalReview::Allowed => Ok(proposal),
        ProposalReview::NotManager => Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "PERMISSION_DENIED",
            "You do not have permission to perform this action.",
        )),
        ProposalReview::SelfReview => Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "GRADEBOOK_CONFIG_SELF_REVIEW",
            "The proposer cannot review their own gradebook configuration proposal.",
        )),
    }
}

/// `POST /api/v1/courses/{id}/gradebook-config/proposals/{proposalId}/approve`
/// — approve a pending proposal and apply it as the course
/// configuration in the same transaction.
#[utoipa::path(
    post,
    path = "/api/v1/courses/{id}/gradebook-config/proposals/{proposalId}/approve",
    tag = "assignments",
    description = "Approve a pending gradebook weight proposal and apply it as the course configuration in the same transaction. Only SUPER_ADMIN/ACADEMIC_MANAGER review, and never their own proposal (403 GRADEBOOK_CONFIG_SELF_REVIEW); an already reviewed proposal answers 409 GRADEBOOK_CONFIG_PROPOSAL_NOT_PENDING. Requires permission gradebook:configure.",
    params(("id" = String, Path, description = "Course id (UUID)"), ("proposalId" = String, Path, description = "Proposal id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Approved proposal", body = Envelope<GradebookConfigProposal>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn approve_gradebook_config_proposal(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((course_id, proposal_id)): Path<(String, String)>,
) -> Result<Json<Envelope<GradebookConfigProposal>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "gradebook:configure").await?;
    let center_id = require_center(&caller)?;
    let scope = load_gradebook_course_scope(&state, &center_id, &course_id, &caller).await?;
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("gradebook-config:{}", scope.course_id))
        .execute(&mut *tx)
        .await?;
    let proposal =
        load_gradebook_proposal_for_review(&mut tx, &center_id, &scope, &proposal_id, &caller)
            .await?;
    if proposal.status != "pending" {
        return Err(gradebook_proposal_not_pending());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "WITH reviewed AS ( \
             UPDATE gradebook_config_proposals \
             SET status = 'approved', reviewed_by = $2::uuid, \
                 reviewed_at = now(), updated_at = now() \
             WHERE id = $1::uuid AND status = 'pending' \
               AND deleted_at IS NULL \
             RETURNING id) \
         {GRADEBOOK_PROPOSAL_SELECT} \
         WHERE p.id = (SELECT id FROM reviewed)"
    )))
    .bind(&proposal.id)
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(gradebook_proposal_not_pending());
    };
    let approved = gradebook_proposal_from_row(&row)?;
    // Apply the approved weights as the course configuration:
    // update the live row, or create it on first approval. The
    // advisory lock above serializes this per course.
    let updated_config_id: Option<String> = sqlx::query_scalar(
        "UPDATE gradebook_configs \
         SET attendance_weight = $3, homework_weight = $4, \
             midterm_weight = $5, final_project_weight = $6, \
             source_proposal_id = $7::uuid, updated_by = $8::uuid, \
             updated_at = now() \
         WHERE course_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         RETURNING id::text",
    )
    .bind(&scope.course_id)
    .bind(&center_id)
    .bind(approved.attendance_weight)
    .bind(approved.homework_weight)
    .bind(approved.midterm_weight)
    .bind(approved.final_project_weight)
    .bind(&approved.id)
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    let config_id = match updated_config_id {
        Some(id) => id,
        None => {
            sqlx::query_scalar(
                "INSERT INTO gradebook_configs \
                     (center_id, course_id, attendance_weight, \
                      homework_weight, midterm_weight, \
                      final_project_weight, source_proposal_id, \
                      updated_by) \
                 VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                         $7::uuid, $8::uuid) \
                 RETURNING id::text",
            )
            .bind(&center_id)
            .bind(&scope.course_id)
            .bind(approved.attendance_weight)
            .bind(approved.homework_weight)
            .bind(approved.midterm_weight)
            .bind(approved.final_project_weight)
            .bind(&approved.id)
            .bind(caller.user_id())
            .fetch_one(&mut *tx)
            .await?
        }
    };
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "gradebook_config.approved",
        "gradebook_config_proposal",
        &approved.id,
    )
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "gradebook_config.updated",
        "gradebook_config",
        &config_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(approved))
}

/// `POST /api/v1/courses/{id}/gradebook-config/proposals/{proposalId}/reject`
/// — reject a pending proposal with a mandatory reason; the
/// current configuration stays untouched.
#[utoipa::path(
    post,
    path = "/api/v1/courses/{id}/gradebook-config/proposals/{proposalId}/reject",
    tag = "assignments",
    description = "Reject a pending gradebook weight proposal with a mandatory reason; the current course configuration stays untouched. Only SUPER_ADMIN/ACADEMIC_MANAGER review, and never their own proposal (403 GRADEBOOK_CONFIG_SELF_REVIEW); an already reviewed proposal answers 409 GRADEBOOK_CONFIG_PROPOSAL_NOT_PENDING. Requires permission gradebook:configure.",
    params(("id" = String, Path, description = "Course id (UUID)"), ("proposalId" = String, Path, description = "Proposal id (UUID)")),
    request_body = RejectGradebookConfigProposalRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Rejected proposal", body = Envelope<GradebookConfigProposal>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reject_gradebook_config_proposal(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((course_id, proposal_id)): Path<(String, String)>,
    Json(request): Json<RejectGradebookConfigProposalRequest>,
) -> Result<Json<Envelope<GradebookConfigProposal>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "gradebook:configure").await?;
    let center_id = require_center(&caller)?;
    let scope = load_gradebook_course_scope(&state, &center_id, &course_id, &caller).await?;
    let reason = clean_text(
        Some(request.reason),
        MAX_REJECTION_REASON_CHARS,
        "reason must be between 1 and 1000 characters.",
    )?
    .ok_or_else(|| ApiError::validation("reason must be between 1 and 1000 characters."))?;
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("gradebook-config:{}", scope.course_id))
        .execute(&mut *tx)
        .await?;
    let proposal =
        load_gradebook_proposal_for_review(&mut tx, &center_id, &scope, &proposal_id, &caller)
            .await?;
    if proposal.status != "pending" {
        return Err(gradebook_proposal_not_pending());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "WITH reviewed AS ( \
             UPDATE gradebook_config_proposals \
             SET status = 'rejected', reviewed_by = $2::uuid, \
                 reviewed_at = now(), rejection_reason = $3, \
                 updated_at = now() \
             WHERE id = $1::uuid AND status = 'pending' \
               AND deleted_at IS NULL \
             RETURNING id) \
         {GRADEBOOK_PROPOSAL_SELECT} \
         WHERE p.id = (SELECT id FROM reviewed)"
    )))
    .bind(&proposal.id)
    .bind(caller.user_id())
    .bind(&reason)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(gradebook_proposal_not_pending());
    };
    let rejected = gradebook_proposal_from_row(&row)?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "gradebook_config.rejected",
        "gradebook_config_proposal",
        &rejected.id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(rejected))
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
        // Parent/examiner/platform never reach a class by class
        // assignment or enrollment alone; the examiner scope is
        // per assignment (see examiner_scope test below).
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
    fn examiner_scope_is_per_assignment_and_grading_only() {
        use CallerAssignment::{Assigned, NotAssigned};
        use CallerEnrollment::{Enrolled, NotEnrolled};
        use CallerExaminerAssignment::{
            Assigned as ExaminerAssigned, NotAssigned as ExaminerNotAssigned,
        };
        // Role plus live assignment: grading reach, like a TA.
        assert_eq!(
            grading_reach(
                &roles(&["EXAMINER"]),
                NotAssigned,
                NotEnrolled,
                ExaminerAssigned
            ),
            Some(ClassReach::Examiner)
        );
        // Role without assignment, and assignment without the
        // role, both open nothing (IDOR guard).
        assert_eq!(
            grading_reach(
                &roles(&["EXAMINER"]),
                NotAssigned,
                NotEnrolled,
                ExaminerNotAssigned
            ),
            None
        );
        assert_eq!(
            grading_reach(
                &roles(&["STUDENT"]),
                NotAssigned,
                Enrolled,
                ExaminerAssigned
            ),
            None
        );
        assert_eq!(
            grading_reach(
                &roles(&["PLATFORM_ADMIN"]),
                Assigned,
                Enrolled,
                ExaminerAssigned
            ),
            None
        );
        // Examiner reach is never staff reach: publishing,
        // editing the assignment/rubric and the gradebook stay
        // closed even for an assigned examiner.
        assert_eq!(staff_reach(Some(ClassReach::Examiner)), None);
        assert_eq!(class_reach(&roles(&["EXAMINER"]), Assigned, Enrolled), None);
        // Staff grading reach is unchanged by examiner rows.
        assert_eq!(
            grading_reach(&roles(&["TA"]), Assigned, NotEnrolled, ExaminerNotAssigned),
            Some(ClassReach::Assigned)
        );
        assert_eq!(
            grading_reach(&roles(&["TA"]), NotAssigned, NotEnrolled, ExaminerAssigned),
            None
        );
        // Shared classes (feature 96): any in-class level
        // reads the assignment list as SharedView, grade and
        // admin additionally grade, view never grades, and
        // SharedView is never staff reach (no creating or
        // editing assignments, publishing or gradebook).
        for level in [
            CallerSharedAccess::View,
            CallerSharedAccess::Grade,
            CallerSharedAccess::Admin,
        ] {
            assert_eq!(
                class_reach_shared(&roles(&["TEACHER"]), NotAssigned, NotEnrolled, level),
                Some(ClassReach::SharedView)
            );
        }
        assert_eq!(
            class_reach_shared(
                &roles(&["TEACHER"]),
                NotAssigned,
                NotEnrolled,
                CallerSharedAccess::None
            ),
            None
        );
        assert_eq!(
            grading_reach_shared(
                &roles(&["TEACHER"]),
                NotAssigned,
                NotEnrolled,
                ExaminerNotAssigned,
                CallerSharedAccess::View
            ),
            None
        );
        for level in [CallerSharedAccess::Grade, CallerSharedAccess::Admin] {
            assert_eq!(
                grading_reach_shared(
                    &roles(&["TEACHER"]),
                    NotAssigned,
                    NotEnrolled,
                    ExaminerNotAssigned,
                    level
                ),
                Some(ClassReach::SharedView)
            );
        }
        assert_eq!(staff_reach(Some(ClassReach::SharedView)), None);
        // A grant row alone opens nothing for another role.
        assert_eq!(
            class_reach_shared(
                &roles(&["TA"]),
                NotAssigned,
                NotEnrolled,
                CallerSharedAccess::Admin
            ),
            None
        );
        assert_eq!(
            grading_reach_shared(
                &roles(&["STUDENT"]),
                NotAssigned,
                Enrolled,
                ExaminerNotAssigned,
                CallerSharedAccess::Admin
            ),
            None
        );
        // Managing examiners follows assignment update scope:
        // SUPER_ADMIN/ACADEMIC_MANAGER whole center, TEACHER own
        // classes; CLASS_COORDINATOR and TA never manage.
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER"] {
            assert_eq!(
                examiner_manager_reach(&roles(&[role]), NotAssigned),
                Some(ClassReach::Center)
            );
        }
        assert_eq!(
            examiner_manager_reach(&roles(&["TEACHER"]), Assigned),
            Some(ClassReach::Assigned)
        );
        assert_eq!(
            examiner_manager_reach(&roles(&["TEACHER"]), NotAssigned),
            None
        );
        for role in ["CLASS_COORDINATOR", "TA", "EXAMINER", "STUDENT", "PARENT"] {
            assert_eq!(examiner_manager_reach(&roles(&[role]), Assigned), None);
        }
        // An assigned examiner reads the rubric as a grader, even
        // for a draft; an unassigned one sees not-found.
        assert_eq!(
            rubric_viewer(
                &roles(&["EXAMINER"]),
                NotAssigned,
                NotEnrolled,
                ParentLink::NotLinked,
                ExaminerAssigned,
                "draft"
            ),
            Some(RubricViewer::Staff)
        );
        assert_eq!(
            rubric_viewer(
                &roles(&["EXAMINER"]),
                NotAssigned,
                NotEnrolled,
                ParentLink::NotLinked,
                ExaminerNotAssigned,
                "published"
            ),
            None
        );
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
            weight: Some(2.5),
            due_at: Some("2026-12-20T23:59:00+07:00".to_string()),
            allow_late: None,
            status: None,
        })
        .unwrap();
        assert_eq!(valid.title, "Bài tập 1");
        assert_eq!(valid.max_score, 10.0);
        assert_eq!(valid.weight, 2.5);
        assert!(valid.allow_late);
        assert_eq!(valid.status, "published");

        let base = |title: &str| CreateAssignmentRequest {
            title: title.to_string(),
            description: None,
            max_score: None,
            weight: None,
            due_at: None,
            allow_late: None,
            status: None,
        };
        assert_eq!(validate_create_assignment(base("Bài")).unwrap().weight, 1.0);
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
    fn rubric_criteria_must_sum_to_the_assignment_scale() {
        let input = |title: &str, max_score: f64| RubricCriterionInput {
            id: None,
            title: title.to_string(),
            description: None,
            max_score,
        };
        let criteria = validate_rubric_criteria(vec![
            input("Nội dung", 4.0),
            input("Trình bày", 3.5),
            input("Đúng hạn", 2.5),
        ])
        .unwrap();
        assert!(check_rubric_total(&criteria, 10.0).is_ok());
        assert_eq!(
            check_rubric_total(&criteria, 9.0).unwrap_err().code,
            "RUBRIC_TOTAL_MISMATCH"
        );
        assert_eq!(
            check_rubric_total(&criteria, 11.0).unwrap_err().code,
            "RUBRIC_TOTAL_MISMATCH"
        );
        // Empty, oversized, blank-title and non-positive criteria.
        assert!(validate_rubric_criteria(Vec::new()).is_err());
        assert!(validate_rubric_criteria(
            (0..=MAX_RUBRIC_CRITERIA)
                .map(|index| input(&format!("Tiêu chí {index}"), 1.0))
                .collect()
        )
        .is_err());
        assert!(validate_rubric_criteria(vec![input("  ", 10.0)]).is_err());
        assert!(validate_rubric_criteria(vec![input("Nội dung", 0.0)]).is_err());
        assert!(validate_rubric_criteria(vec![input("Nội dung", f64::NAN)]).is_err());
        // A kept id must be a UUID and unique within the replacement.
        let kept = "550e8400-e29b-41d4-a716-446655440000".to_string();
        let mut duplicate = input("Trình bày", 5.0);
        duplicate.id = Some(kept.clone());
        let mut first = input("Nội dung", 5.0);
        first.id = Some(kept);
        assert!(validate_rubric_criteria(vec![first, duplicate]).is_err());
        let mut invalid = input("Nội dung", 10.0);
        invalid.id = Some("not-a-uuid".to_string());
        assert!(validate_rubric_criteria(vec![invalid]).is_err());
    }

    #[test]
    fn criterion_scores_must_cover_every_criterion_once_in_scale() {
        let criteria = vec![
            ("criterion-a".to_string(), 4.0),
            ("criterion-b".to_string(), 6.0),
        ];
        let score = |criterion_id: &str, value: f64| CriterionScoreInput {
            criterion_id: criterion_id.to_string(),
            score: value,
            comment: None,
        };
        let (scores, total) = validate_criterion_scores(
            vec![score("criterion-b", 5.5), score("criterion-a", 3.25)],
            &criteria,
        )
        .unwrap();
        assert_eq!(scores.len(), 2);
        assert_eq!(total, 8.75);
        // Missing, duplicated and unknown criteria are refused.
        assert!(validate_criterion_scores(vec![score("criterion-a", 1.0)], &criteria).is_err());
        assert!(validate_criterion_scores(
            vec![score("criterion-a", 1.0), score("criterion-a", 2.0)],
            &criteria
        )
        .is_err());
        assert!(validate_criterion_scores(
            vec![score("criterion-a", 1.0), score("criterion-x", 2.0)],
            &criteria
        )
        .is_err());
        // Above the criterion scale is out of range, like plain grading.
        assert_eq!(
            validate_criterion_scores(
                vec![score("criterion-a", 4.01), score("criterion-b", 1.0)],
                &criteria
            )
            .unwrap_err()
            .code,
            "GRADE_OUT_OF_RANGE"
        );
        assert!(validate_criterion_scores(
            vec![score("criterion-a", -1.0), score("criterion-b", 1.0)],
            &criteria
        )
        .is_err());
    }

    #[test]
    fn rubric_viewer_scopes_staff_student_and_parent() {
        use CallerAssignment::{Assigned, NotAssigned};
        use CallerEnrollment::{Enrolled, NotEnrolled};
        use ParentLink::{Linked, NotLinked};
        // Staff reach includes TA/CC assigned or center scope, even
        // for a draft assignment.
        assert_eq!(
            rubric_viewer(
                &roles(&["TA"]),
                Assigned,
                NotEnrolled,
                NotLinked,
                CallerExaminerAssignment::NotAssigned,
                "draft"
            ),
            Some(RubricViewer::Staff)
        );
        assert_eq!(
            rubric_viewer(
                &roles(&["ACADEMIC_MANAGER"]),
                NotAssigned,
                NotEnrolled,
                NotLinked,
                CallerExaminerAssignment::NotAssigned,
                "draft"
            ),
            Some(RubricViewer::Staff)
        );
        assert_eq!(
            rubric_viewer(
                &roles(&["TA"]),
                NotAssigned,
                NotEnrolled,
                NotLinked,
                CallerExaminerAssignment::NotAssigned,
                "published"
            ),
            None
        );
        // Student: enrolled and published only.
        assert_eq!(
            rubric_viewer(
                &roles(&["STUDENT"]),
                NotAssigned,
                Enrolled,
                NotLinked,
                CallerExaminerAssignment::NotAssigned,
                "published"
            ),
            Some(RubricViewer::Student)
        );
        assert_eq!(
            rubric_viewer(
                &roles(&["STUDENT"]),
                NotAssigned,
                Enrolled,
                NotLinked,
                CallerExaminerAssignment::NotAssigned,
                "draft"
            ),
            None
        );
        assert_eq!(
            rubric_viewer(
                &roles(&["STUDENT"]),
                NotAssigned,
                NotEnrolled,
                NotLinked,
                CallerExaminerAssignment::NotAssigned,
                "published"
            ),
            None
        );
        // Parent: linked child and published only; an unlinked
        // parent and a platform account see not-found.
        assert_eq!(
            rubric_viewer(
                &roles(&["PARENT"]),
                NotAssigned,
                NotEnrolled,
                Linked,
                CallerExaminerAssignment::NotAssigned,
                "published"
            ),
            Some(RubricViewer::Parent)
        );
        assert_eq!(
            rubric_viewer(
                &roles(&["PARENT"]),
                NotAssigned,
                NotEnrolled,
                Linked,
                CallerExaminerAssignment::NotAssigned,
                "draft"
            ),
            None
        );
        assert_eq!(
            rubric_viewer(
                &roles(&["PARENT"]),
                NotAssigned,
                NotEnrolled,
                NotLinked,
                CallerExaminerAssignment::NotAssigned,
                "published"
            ),
            None
        );
        assert_eq!(
            rubric_viewer(
                &roles(&["PLATFORM_ADMIN"]),
                Assigned,
                Enrolled,
                Linked,
                CallerExaminerAssignment::NotAssigned,
                "published"
            ),
            None
        );
    }

    #[test]
    fn average_percent_uses_visible_graded_cells() {
        assert_eq!(average_percent(&[]), None);
        assert_eq!(average_percent(&[(8.0, 10.0)]), Some(80.0));
        assert_eq!(average_percent(&[(8.0, 10.0), (45.0, 50.0)]), Some(85.0));
        assert_eq!(average_percent(&[(1.0, 3.0)]), Some(33.33));
    }

    #[test]
    fn weight_must_be_positive_and_capped() {
        assert_eq!(validate_weight(None).unwrap(), 1.0);
        assert_eq!(validate_weight(Some(1.0)).unwrap(), 1.0);
        assert_eq!(validate_weight(Some(0.5)).unwrap(), 0.5);
        assert_eq!(validate_weight(Some(2.555)).unwrap(), 2.56);
        assert_eq!(validate_weight(Some(100.0)).unwrap(), 100.0);
        assert!(validate_weight(Some(0.0)).is_err());
        assert!(validate_weight(Some(-1.0)).is_err());
        assert!(validate_weight(Some(100.01)).is_err());
        assert!(validate_weight(Some(f64::NAN)).is_err());
        assert!(validate_weight(Some(f64::INFINITY)).is_err());
        // Rounds to 0.00 at the stored precision: refused, so a
        // stored weight is always positive.
        assert!(validate_weight(Some(0.001)).is_err());
    }

    #[test]
    fn weighted_average_normalizes_each_scale_then_weights() {
        assert_eq!(weighted_average_percent(&[]), (None, 0.0));
        // Default weights reproduce the plain average exactly.
        assert_eq!(
            weighted_average_percent(&[(8.0, 10.0, 1.0), (45.0, 50.0, 1.0)]),
            (Some(85.0), 2.0)
        );
        // 80% at weight 3 and 90% at weight 1: (240 + 90) / 4.
        assert_eq!(
            weighted_average_percent(&[(8.0, 10.0, 3.0), (45.0, 50.0, 1.0)]),
            (Some(82.5), 4.0)
        );
        // A zero score still counts with its full weight.
        assert_eq!(
            weighted_average_percent(&[(0.0, 10.0, 2.0), (10.0, 10.0, 1.0)]),
            (Some(33.33), 3.0)
        );
        // Fractional weights and two-decimal rounding.
        assert_eq!(
            weighted_average_percent(&[(1.0, 3.0, 0.5)]),
            (Some(33.33), 0.5)
        );
    }

    #[test]
    fn best_quiz_attempt_picks_the_highest_percent() {
        assert_eq!(best_quiz_attempt(&[]), None);
        // Percent decides, not raw score: 9/10 beats 16/20
        // even though 16 is the larger score, because each
        // paper's max score follows the drawn questions.
        assert_eq!(
            best_quiz_attempt(&[(16.0, 20.0), (9.0, 10.0), (7.5, 10.0)]),
            Some((9.0, 10.0, 90.0))
        );
        // A tie keeps the earlier attempt; percent rounds to
        // two decimals for the gradebook averages.
        assert_eq!(
            best_quiz_attempt(&[(2.0, 3.0), (4.0, 6.0)]),
            Some((2.0, 3.0, 66.67))
        );
        assert_eq!(best_quiz_attempt(&[(0.0, 10.0)]), Some((0.0, 10.0, 0.0)));
    }

    #[test]
    fn gradebook_viewer_scopes_staff_student_and_parent() {
        use CallerAssignment::{Assigned, NotAssigned};
        use CallerEnrollment::{Enrolled, NotEnrolled};
        use ParentLink::{Linked, NotLinked};
        // Staff: managers whole center, TEACHER/TA assigned only.
        assert_eq!(
            gradebook_viewer(
                &roles(&["ACADEMIC_MANAGER"]),
                NotAssigned,
                NotEnrolled,
                NotLinked
            ),
            Some(GradebookViewer::Staff)
        );
        assert_eq!(
            gradebook_viewer(&roles(&["TA"]), Assigned, NotEnrolled, NotLinked),
            Some(GradebookViewer::Staff)
        );
        assert_eq!(
            gradebook_viewer(&roles(&["TA"]), NotAssigned, NotEnrolled, NotLinked),
            None
        );
        // Student: actively enrolled only.
        assert_eq!(
            gradebook_viewer(&roles(&["STUDENT"]), NotAssigned, Enrolled, NotLinked),
            Some(GradebookViewer::Student)
        );
        assert_eq!(
            gradebook_viewer(&roles(&["STUDENT"]), NotAssigned, NotEnrolled, NotLinked),
            None
        );
        // Parent: linked, actively enrolled child only; an unlinked
        // parent (or a child no longer enrolled, which the link
        // query reports as NotLinked) reads not-found.
        assert_eq!(
            gradebook_viewer(&roles(&["PARENT"]), NotAssigned, NotEnrolled, Linked),
            Some(GradebookViewer::Parent)
        );
        assert_eq!(
            gradebook_viewer(&roles(&["PARENT"]), NotAssigned, NotEnrolled, NotLinked),
            None
        );
        assert_eq!(
            gradebook_viewer(&roles(&["PLATFORM_ADMIN"]), Assigned, Enrolled, Linked),
            None
        );
        // Staff reach wins over a parent link on the same account,
        // so a teacher-parent still sees the class roster.
        assert_eq!(
            gradebook_viewer(
                &roles(&["TEACHER", "PARENT"]),
                Assigned,
                NotEnrolled,
                Linked
            ),
            Some(GradebookViewer::Staff)
        );
    }

    #[test]
    fn gradebook_weights_must_be_percents_summing_to_100() {
        // The architecture defaults and an even split pass.
        assert_eq!(
            validate_gradebook_weights(DEFAULT_GRADEBOOK_WEIGHTS).expect("defaults sum to 100"),
            [10, 30, 20, 40]
        );
        assert_eq!(
            validate_gradebook_weights([25, 25, 25, 25]).expect("even split sums to 100"),
            [25, 25, 25, 25]
        );
        // A component may be zero, and one component may take all.
        assert!(validate_gradebook_weights([0, 0, 0, 100]).is_ok());
        // A wrong total is its own 422, never normalized away.
        for weights in [[10, 30, 20, 39], [10, 30, 20, 41], [0, 0, 0, 0]] {
            let error = validate_gradebook_weights(weights).expect_err("total must be 100");
            assert_eq!(error.code, "GRADEBOOK_CONFIG_WEIGHTS_TOTAL_MISMATCH");
            assert_eq!(error.status, StatusCode::UNPROCESSABLE_ENTITY);
        }
        // Out-of-range parts are validation errors even when the
        // arithmetic total happens to be 100.
        for weights in [[-10, 30, 20, 60], [110, 0, 0, -10], [101, 0, 0, 0]] {
            let error = validate_gradebook_weights(weights).expect_err("part out of range");
            assert_eq!(error.code, "VALIDATION_FAILED");
        }
    }

    #[test]
    fn gradebook_config_scope_is_manager_or_teaching_teacher() {
        use CallerCourseTeaching::{DoesNotTeach, Teaches};
        // Managers reach every course of the center.
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER"] {
            assert_eq!(
                gradebook_config_reach(&roles(&[role]), DoesNotTeach),
                Some(GradebookConfigReach::Manager)
            );
        }
        // A teacher only a course of a class they teach/assist.
        assert_eq!(
            gradebook_config_reach(&roles(&["TEACHER"]), Teaches),
            Some(GradebookConfigReach::Teacher)
        );
        assert_eq!(
            gradebook_config_reach(&roles(&["TEACHER"]), DoesNotTeach),
            None
        );
        // Teaching a class opens nothing for other roles, and the
        // platform account reaches no tenant configuration.
        for role in [
            "CLASS_COORDINATOR",
            "TA",
            "EXAMINER",
            "STUDENT",
            "PARENT",
            "PLATFORM_ADMIN",
        ] {
            assert_eq!(gradebook_config_reach(&roles(&[role]), Teaches), None);
        }
        // Manager reach wins on a mixed-role account.
        assert_eq!(
            gradebook_config_reach(&roles(&["TEACHER", "ACADEMIC_MANAGER"]), DoesNotTeach),
            Some(GradebookConfigReach::Manager)
        );
    }

    #[test]
    fn proposal_review_is_four_eyes_manager_only() {
        // A manager reviews another proposer's weights.
        assert_eq!(
            proposal_review(
                GradebookConfigReach::Manager,
                ProposerRelation::IsNotProposer
            ),
            ProposalReview::Allowed
        );
        // The proposer never reviews their own proposal, manager
        // or not.
        assert_eq!(
            proposal_review(GradebookConfigReach::Manager, ProposerRelation::IsProposer),
            ProposalReview::SelfReview
        );
        // A teacher proposes but never reviews, even a colleague's
        // proposal for a course they also teach.
        assert_eq!(
            proposal_review(
                GradebookConfigReach::Teacher,
                ProposerRelation::IsNotProposer
            ),
            ProposalReview::NotManager
        );
        assert_eq!(
            proposal_review(GradebookConfigReach::Teacher, ProposerRelation::IsProposer),
            ProposalReview::NotManager
        );
    }
}
