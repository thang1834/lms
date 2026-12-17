//! HTTP handlers for the capstone defense council (phase 7,
//! issue #11, FR-EXAM-01/02/03).
//!
//! A student submits one capstone project per class with the
//! links the council reviews (repository, live demo, slides,
//! demo video). `SUPER_ADMIN`/`ACADEMIC_MANAGER` assign a
//! council of active `EXAMINER` or `TEACHER` accounts
//! (FR-EXAM-01) and schedule the defense (time plus a room or
//! an online link). Each assigned member then submits one
//! independent evaluation per defense round on the four
//! FR-EXAM-03 rubric criteria -- product completeness 30%,
//! technical architecture and code quality 25%, presentation
//! and Q&A 25%, creativity and practical value 20%, each
//! 0-100 with a required comment; the server computes the
//! weighted total. When every assigned member of the current
//! round has evaluated, the project finalizes in the same
//! transaction: `finalScore` is the mean of the members'
//! totals, `passed` at 50 or above and `revision_required`
//! below it. The 50-point pass mark is an explicit assumption
//! (the requirements fix the rubric weights, not a pass mark)
//! recorded in the docs for the owner to confirm. Updating a
//! `revision_required` project opens the next defense round;
//! earlier council assignments and evaluations stay readable
//! history and members may evaluate again in the new round.
//!
//! The aggregate is stored on the project and is not yet
//! folded into the class gradebook averages: that read model
//! averages assignment and quiz cells today and the approved
//! course component weights (migration 0029, final-project
//! share) have no component formula yet, so this slice does
//! not invent one and silently change existing averages.
//!
//! Scope mirrors the earlier slices: the caller's `center_id`
//! scopes every row, platform accounts are refused, and a
//! project outside the caller's scope answers the same
//! `CAPSTONE_PROJECT_NOT_FOUND` as a missing one. RBAC matrix
//! section 3.6: `capstone:read` for `SUPER_ADMIN`/
//! `ACADEMIC_MANAGER`/`CLASS_COORDINATOR` (whole center),
//! `TEACHER` (own class), `EXAMINER` (assigned projects
//! only), `STUDENT` (own project) and `PARENT` (linked
//! child); evaluations stay
//! hidden from student/parent until the round finalizes and
//! an examiner sees other members' sheets only after
//! finalization, so scoring stays independent.
//! `capstone:submit` is the student themself (an
//! `ACADEMIC_MANAGER` may submit on behalf of an enrolled
//! student), `capstone:manage` (council, scheduling) is
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER`, and `capstone:evaluate`
//! still requires a live council assignment for the current
//! round. `TA` and `PLATFORM_ADMIN` receive none of these.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::teacher::handler::{
    audit_tx, caller_roles, has_role, permission_denied, require_center,
};

/// Roles that read capstone projects; the handler narrows each
/// to its matrix scope (RBAC matrix 3.6).
const READ_ROLES: [&str; 7] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "EXAMINER",
    "STUDENT",
    "PARENT",
];
/// Roles that read every project of the center.
const OVERSIGHT_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that submit/update a project: the student themself,
/// or an academic manager on behalf of an enrolled student.
const SUBMIT_ROLES: [&str; 2] = ["ACADEMIC_MANAGER", "STUDENT"];
/// Roles that assign the council and schedule the defense
/// (FR-EXAM-01).
const MANAGE_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Roles that may hold a council seat and evaluate; the
/// handler additionally requires a live assignment.
const EVALUATE_ROLES: [&str; 3] = ["ACADEMIC_MANAGER", "TEACHER", "EXAMINER"];
/// Account roles a council seat can be assigned to.
const COUNCIL_MEMBER_ROLES: [&str; 2] = ["EXAMINER", "TEACHER"];

const PROJECT_STATUSES: [&str; 4] = [
    "submitted",
    "defense_scheduled",
    "passed",
    "revision_required",
];

const MAX_TITLE_CHARS: usize = 300;
const MAX_DESCRIPTION_CHARS: usize = 5000;
const MAX_URL_CHARS: usize = 1000;
const MAX_LOCATION_CHARS: usize = 300;
const MAX_COMMENT_CHARS: usize = 5000;
/// FR-EXAM-03 rubric weights, in criterion order: product
/// completeness, architecture/code quality, presentation/Q&A,
/// creativity/practical value.
const RUBRIC_WEIGHTS: [f64; 4] = [0.30, 0.25, 0.25, 0.20];
/// Council aggregate at or above this score passes. Explicit
/// assumption pending an owner decision (see module docs).
const PASS_THRESHOLD: f64 = 50.0;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One capstone project with its defense state. `finalScore`
/// is the council aggregate of the current round, present
/// only once the round finalized (`passed`/
/// `revision_required`).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CapstoneProject {
    pub id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub course_name: String,
    pub student_id: String,
    pub student_name: String,
    pub student_email: String,
    pub title: String,
    pub description: Option<String>,
    pub github_url: Option<String>,
    pub demo_url: Option<String>,
    pub slide_url: Option<String>,
    pub video_url: Option<String>,
    /// `submitted`, `defense_scheduled`, `passed` or
    /// `revision_required`.
    pub status: String,
    /// Current defense round, starting at 1; a revision opens
    /// the next round.
    pub defense_round: i32,
    pub defense_at: Option<String>,
    pub defense_location: Option<String>,
    pub defense_online_url: Option<String>,
    pub final_score: Option<f64>,
    /// Live council seats of the current round.
    pub council_count: i64,
    /// Evaluations submitted in the current round.
    pub evaluation_count: i64,
    /// True when the caller already evaluated the current
    /// round (council members only).
    pub my_evaluation_submitted: bool,
    pub submitted_at: String,
    pub created_at: String,
    pub updated_at: String,
}

/// One council seat of the current defense round.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CapstoneCouncilMember {
    pub examiner_user_id: String,
    pub examiner_name: String,
    pub examiner_email: String,
    /// Council-eligible roles the member holds (`EXAMINER`
    /// and/or `TEACHER`).
    pub roles: Vec<String>,
    pub assigned_at: String,
    /// True once the member submitted their evaluation for
    /// the current round.
    pub evaluated: bool,
}

/// One member's independent rubric evaluation. Scores are
/// 0-100 per criterion; `finalScore` is the server-computed
/// weighted total (30/25/25/20).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CapstoneEvaluation {
    pub id: String,
    pub project_id: String,
    pub defense_round: i32,
    pub examiner_user_id: String,
    pub examiner_name: String,
    pub score_completion: f64,
    pub score_architecture: f64,
    pub score_presentation: f64,
    pub score_creativity: f64,
    pub final_score: f64,
    pub comment: String,
    pub created_at: String,
}

/// Project detail: the project, its current-round council
/// and the evaluations the caller may see (independence and
/// finalization rules in the module docs).
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CapstoneProjectDetail {
    #[serde(flatten)]
    pub project: CapstoneProject,
    pub council: Vec<CapstoneCouncilMember>,
    pub evaluations: Vec<CapstoneEvaluation>,
}

/// Submit a capstone project. A student submits their own
/// (`studentId` omitted or themself); an academic manager
/// names the enrolled student.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateCapstoneProjectRequest {
    pub class_id: String,
    pub student_id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub github_url: Option<String>,
    pub demo_url: Option<String>,
    pub slide_url: Option<String>,
    pub video_url: Option<String>,
}

/// Replace the editable project fields. Allowed while
/// `submitted`; on a `revision_required` project this is the
/// resubmission that opens the next defense round.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCapstoneProjectRequest {
    pub title: String,
    pub description: Option<String>,
    pub github_url: Option<String>,
    pub demo_url: Option<String>,
    pub slide_url: Option<String>,
    pub video_url: Option<String>,
}

/// Assign one active EXAMINER/TEACHER account of the center
/// to the council of the current round.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssignCouncilMemberRequest {
    pub examiner_user_id: String,
}

/// One active EXAMINER/TEACHER account offered for council
/// assignment.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CapstoneCouncilCandidate {
    pub user_id: String,
    pub full_name: String,
    pub email: String,
    pub roles: Vec<String>,
}

/// Schedule (or reschedule, before any evaluation) the
/// defense: a time plus a room and/or an online link.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleDefenseRequest {
    /// RFC 3339 timestamp.
    pub defense_at: String,
    pub defense_location: Option<String>,
    pub defense_online_url: Option<String>,
}

/// One council evaluation: four criterion scores 0-100 and
/// the member's independent comment.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateCapstoneEvaluationRequest {
    pub score_completion: f64,
    pub score_architecture: f64,
    pub score_presentation: f64,
    pub score_creativity: f64,
    pub comment: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCapstoneProjectsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub class_id: Option<String>,
    /// `submitted`, `defense_scheduled`, `passed` or
    /// `revision_required`.
    pub status: Option<String>,
    /// Case-insensitive substring over title and student name.
    pub q: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCouncilCandidatesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Case-insensitive substring over name and email.
    pub q: Option<String>,
}

// ---------------------------------------------------------------------
// Pure validation and scoring
// ---------------------------------------------------------------------

fn round_two_decimals(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// Weighted total of one evaluation (FR-EXAM-03 weights).
fn weighted_total(scores: [f64; 4]) -> f64 {
    round_two_decimals(
        scores
            .iter()
            .zip(RUBRIC_WEIGHTS.iter())
            .map(|(score, weight)| score * weight)
            .sum(),
    )
}

/// Council aggregate: the mean of the members' weighted
/// totals, and whether it passes the documented threshold.
#[expect(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "a council has a handful of members, far below f64 integer precision"
)]
fn council_outcome(member_totals: &[f64]) -> Option<(f64, bool)> {
    if member_totals.is_empty() {
        return None;
    }
    let aggregate =
        round_two_decimals(member_totals.iter().sum::<f64>() / member_totals.len() as f64);
    Some((aggregate, aggregate >= PASS_THRESHOLD))
}

fn trimmed_required(raw: &str, max_chars: usize, field: &'static str) -> Result<String, ApiError> {
    let value = raw.trim();
    if value.is_empty() || value.chars().count() > max_chars {
        return Err(ApiError::validation(field));
    }
    Ok(value.to_string())
}

fn trimmed_optional(
    raw: Option<&str>,
    max_chars: usize,
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) if value.chars().count() <= max_chars => Ok(Some(value.to_string())),
        Some(_) => Err(ApiError::validation(field)),
    }
}

/// Optional http(s) link the council opens; anything else
/// (relative paths, other schemes) is refused so the defense
/// portal never renders an unsafe href.
fn validate_optional_url(
    raw: Option<&str>,
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    let Some(value) = trimmed_optional(raw, MAX_URL_CHARS, field)? else {
        return Ok(None);
    };
    let rest = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"));
    match rest {
        Some(rest)
            if !rest.is_empty()
                && !value
                    .chars()
                    .any(|ch| ch.is_whitespace() || ch.is_control()) =>
        {
            Ok(Some(value))
        }
        _ => Err(ApiError::validation(field)),
    }
}

/// Validated editable project fields, shared by create and
/// update.
struct ProjectFields {
    title: String,
    description: Option<String>,
    github_url: Option<String>,
    demo_url: Option<String>,
    slide_url: Option<String>,
    video_url: Option<String>,
}

fn validate_project_fields(
    title: &str,
    description: Option<&str>,
    github_url: Option<&str>,
    demo_url: Option<&str>,
    slide_url: Option<&str>,
    video_url: Option<&str>,
) -> Result<ProjectFields, ApiError> {
    Ok(ProjectFields {
        title: trimmed_required(
            title,
            MAX_TITLE_CHARS,
            "title must be between 1 and 300 characters.",
        )?,
        description: trimmed_optional(
            description,
            MAX_DESCRIPTION_CHARS,
            "description must be at most 5000 characters.",
        )?,
        github_url: validate_optional_url(
            github_url,
            "githubUrl must be an http(s) URL of at most 1000 characters.",
        )?,
        demo_url: validate_optional_url(
            demo_url,
            "demoUrl must be an http(s) URL of at most 1000 characters.",
        )?,
        slide_url: validate_optional_url(
            slide_url,
            "slideUrl must be an http(s) URL of at most 1000 characters.",
        )?,
        video_url: validate_optional_url(
            video_url,
            "videoUrl must be an http(s) URL of at most 1000 characters.",
        )?,
    })
}

/// Validates the four criterion scores and the comment of
/// one evaluation; returns the scores in rubric order.
fn validate_evaluation(
    request: &CreateCapstoneEvaluationRequest,
) -> Result<([f64; 4], String), ApiError> {
    let scores = [
        request.score_completion,
        request.score_architecture,
        request.score_presentation,
        request.score_creativity,
    ];
    if scores
        .iter()
        .any(|score| !score.is_finite() || !(0.0..=100.0).contains(score))
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "GRADE_OUT_OF_RANGE",
            "Each rubric score must be between 0 and 100.",
        ));
    }
    let comment = trimmed_required(
        &request.comment,
        MAX_COMMENT_CHARS,
        "comment must be between 1 and 5000 characters.",
    )?;
    Ok((scores.map(round_two_decimals), comment))
}

/// Shape check for an RFC 3339 timestamp; PostgreSQL parses
/// the value itself on insert. Mirrors the exams module.
fn validate_timestamp(raw: &str, field: &'static str) -> Result<String, ApiError> {
    let value = raw.trim();
    let bytes = value.as_bytes();
    let digit = |index: usize| bytes.get(index).is_some_and(u8::is_ascii_digit);
    let shape_ok = value.len() >= 20
        && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
            .iter()
            .all(|index| digit(*index))
        && bytes.get(4) == Some(&b'-')
        && bytes.get(7) == Some(&b'-')
        && bytes.get(10) == Some(&b'T')
        && bytes.get(13) == Some(&b':')
        && bytes.get(16) == Some(&b':');
    if !shape_ok {
        return Err(ApiError::validation(field));
    }
    let part = |from: usize, to: usize| -> i64 { value[from..to].parse().unwrap_or(-1) };
    let (month, day, hour, minute, second) = (
        part(5, 7),
        part(8, 10),
        part(11, 13),
        part(14, 16),
        part(17, 19),
    );
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return Err(ApiError::validation(field));
    }
    Ok(value.to_string())
}

/// How the caller relates to one project; decides read scope
/// and which evaluations are visible.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ProjectViewer {
    /// `SUPER_ADMIN`/`ACADEMIC_MANAGER`/`CLASS_COORDINATOR`,
    /// whole center.
    Oversight,
    /// Teacher of the project's class.
    ClassTeacher,
    /// Live council assignment (any round).
    CouncilMember,
    /// The student who submitted the project.
    OwnStudent,
    /// Parent linked to the student.
    LinkedParent,
    None,
}

/// Relation facts for one project, loaded by the scope
/// query; the role half is checked in [`project_viewer`] so
/// a custom permission grant alone never widens scope.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent relation facts resolved by the scope query"
)]
struct ProjectRelation {
    class_teacher: bool,
    council_assigned: bool,
    own: bool,
    parent_linked: bool,
}

fn project_viewer(roles: &[String], relation: &ProjectRelation) -> ProjectViewer {
    if has_role(roles, &OVERSIGHT_ROLES) {
        ProjectViewer::Oversight
    } else if relation.class_teacher && has_role(roles, &["TEACHER"]) {
        ProjectViewer::ClassTeacher
    } else if relation.council_assigned && has_role(roles, &COUNCIL_MEMBER_ROLES) {
        ProjectViewer::CouncilMember
    } else if relation.own && has_role(roles, &["STUDENT"]) {
        ProjectViewer::OwnStudent
    } else if relation.parent_linked && has_role(roles, &["PARENT"]) {
        ProjectViewer::LinkedParent
    } else {
        ProjectViewer::None
    }
}

/// Whether one evaluation sheet is visible to the viewer.
/// Oversight and the class teacher always see every sheet;
/// a council member sees their own sheets and, once a round
/// finalized, that round's other sheets; the student and a
/// linked parent see a round's sheets only after it
/// finalized, never partial scoring.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "finalization and authorship are independent visibility facts"
)]
fn evaluation_visible(
    viewer: ProjectViewer,
    evaluation_round: i32,
    current_round: i32,
    current_round_finalized: bool,
    mine: bool,
) -> bool {
    let round_finalized = evaluation_round < current_round
        || (evaluation_round == current_round && current_round_finalized);
    match viewer {
        ProjectViewer::Oversight | ProjectViewer::ClassTeacher => true,
        ProjectViewer::CouncilMember => mine || round_finalized,
        ProjectViewer::OwnStudent | ProjectViewer::LinkedParent => round_finalized,
        ProjectViewer::None => false,
    }
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn project_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CAPSTONE_PROJECT_NOT_FOUND",
        "Capstone project was not found.",
    )
}

fn class_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "CLASS_NOT_FOUND", "Class not found.")
}

fn user_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "USER_NOT_FOUND", "User not found.")
}

fn invalid_state(message: &'static str) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "INVALID_STATE_TRANSITION",
        message,
    )
}

/// Requires the given permission, a center scope and one of
/// the matrix roles; returns caller, center id and roles.
async fn require_capstone(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<(Authorized, String, Vec<String>), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_role(&roles, allowed_roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id, roles))
}

/// List scope predicate shared by the count and the page
/// queries: $1 center, $2 caller, $3..$7 role flags, $8
/// class, $9 status, $10 search.
const PROJECT_LIST_SCOPE: &str = "p.center_id = $1::uuid AND p.deleted_at IS NULL \
         AND c.deleted_at IS NULL AND co.deleted_at IS NULL \
         AND ($3 OR ($4 AND c.teacher_id = $2::uuid) \
              OR ($5 AND EXISTS(SELECT 1 \
                    FROM capstone_council_members m \
                    WHERE m.project_id = p.id \
                      AND m.examiner_user_id = $2::uuid \
                      AND m.deleted_at IS NULL)) \
              OR ($6 AND p.student_id = $2::uuid) \
              OR ($7 AND EXISTS(SELECT 1 \
                    FROM parent_student_links psl \
                    WHERE psl.parent_user_id = $2::uuid \
                      AND psl.student_user_id = p.student_id \
                      AND psl.center_id = $1::uuid \
                      AND psl.deleted_at IS NULL))) \
         AND ($8::uuid IS NULL OR p.class_id = $8::uuid) \
         AND ($9::text IS NULL OR p.status = $9) \
         AND ($10::text IS NULL OR p.title ILIKE '%' || $10 || '%' \
              OR su.full_name ILIKE '%' || $10 || '%')";

/// Council-candidate scope: $1 center, $2 search.
const CANDIDATE_SCOPE: &str = "u.center_id = $1::uuid \
         AND u.status = 'active' \
         AND EXISTS(SELECT 1 FROM user_roles ur \
               JOIN roles r ON r.id = ur.role_id \
               WHERE ur.user_id = u.id \
                 AND r.code IN ('EXAMINER', 'TEACHER')) \
         AND ($2::text IS NULL OR u.full_name ILIKE '%' || $2 || '%' \
              OR u.email ILIKE '%' || $2 || '%')";

const PROJECT_COLUMNS: &str = "p.id::text AS id, p.class_id::text AS class_id, \
     c.code AS class_code, c.name AS class_name, \
     co.name AS course_name, \
     p.student_id::text AS student_id, \
     su.full_name AS student_name, su.email AS student_email, \
     p.title, p.description, p.github_url, p.demo_url, \
     p.slide_url, p.video_url, p.status, p.defense_round, \
     p.defense_at::text AS defense_at, p.defense_location, \
     p.defense_online_url, p.final_score::float8 AS final_score, \
     (SELECT count(*) FROM capstone_council_members m \
       WHERE m.project_id = p.id \
         AND m.defense_round = p.defense_round \
         AND m.deleted_at IS NULL) AS council_count, \
     (SELECT count(*) FROM capstone_evaluations e \
       WHERE e.project_id = p.id \
         AND e.defense_round = p.defense_round \
         AND e.deleted_at IS NULL) AS evaluation_count, \
     EXISTS(SELECT 1 FROM capstone_evaluations e \
       WHERE e.project_id = p.id \
         AND e.defense_round = p.defense_round \
         AND e.examiner_user_id = $CALLER::uuid \
         AND e.deleted_at IS NULL) AS my_evaluation_submitted, \
     p.submitted_at::text AS submitted_at, \
     p.created_at::text AS created_at, \
     p.updated_at::text AS updated_at";

fn project_from_row(row: &sqlx::postgres::PgRow) -> Result<CapstoneProject, ApiError> {
    Ok(CapstoneProject {
        id: row.try_get("id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        course_name: row.try_get("course_name")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        student_email: row.try_get("student_email")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        github_url: row.try_get("github_url")?,
        demo_url: row.try_get("demo_url")?,
        slide_url: row.try_get("slide_url")?,
        video_url: row.try_get("video_url")?,
        status: row.try_get("status")?,
        defense_round: row.try_get("defense_round")?,
        defense_at: row.try_get("defense_at")?,
        defense_location: row.try_get("defense_location")?,
        defense_online_url: row.try_get("defense_online_url")?,
        final_score: row.try_get("final_score")?,
        council_count: row.try_get("council_count")?,
        evaluation_count: row.try_get("evaluation_count")?,
        my_evaluation_submitted: row.try_get("my_evaluation_submitted")?,
        submitted_at: row.try_get("submitted_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// One live project plus the caller's relation facts.
struct ProjectScope {
    project: CapstoneProject,
    relation: ProjectRelation,
}

/// Loads one live project of the center. A missing or
/// other-center project answers `CAPSTONE_PROJECT_NOT_FOUND`;
/// callers then decide which viewers their endpoint accepts,
/// answering the same not-found outside it.
async fn load_project_scope(
    state: &AppState,
    center_id: &str,
    project_id: &str,
    caller: &Authorized,
) -> Result<ProjectScope, ApiError> {
    if uuid::Uuid::parse_str(project_id).is_err() {
        return Err(project_not_found());
    }
    let columns = PROJECT_COLUMNS.replace("$CALLER", "$3");
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {columns}, \
             COALESCE(c.teacher_id = $3::uuid, false) \
                 AS caller_class_teacher, \
             EXISTS(SELECT 1 FROM capstone_council_members m \
               WHERE m.project_id = p.id \
                 AND m.examiner_user_id = $3::uuid \
                 AND m.deleted_at IS NULL) \
                 AS caller_council_assigned, \
             EXISTS(SELECT 1 FROM parent_student_links psl \
               WHERE psl.parent_user_id = $3::uuid \
                 AND psl.student_user_id = p.student_id \
                 AND psl.center_id = $2::uuid \
                 AND psl.deleted_at IS NULL) \
                 AS caller_parent_linked \
         FROM capstone_projects p \
         JOIN classes c ON c.id = p.class_id \
         JOIN courses co ON co.id = c.course_id \
         JOIN users su ON su.id = p.student_id \
         WHERE p.id = $1::uuid AND p.center_id = $2::uuid \
           AND p.deleted_at IS NULL AND c.deleted_at IS NULL \
           AND co.deleted_at IS NULL"
    )))
    .bind(project_id)
    .bind(center_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(project_not_found());
    };
    let project = project_from_row(&row)?;
    Ok(ProjectScope {
        relation: ProjectRelation {
            class_teacher: row.try_get("caller_class_teacher")?,
            council_assigned: row.try_get("caller_council_assigned")?,
            own: project.student_id == caller.user_id(),
            parent_linked: row.try_get("caller_parent_linked")?,
        },
        project,
    })
}

/// Loads the current-round council and the evaluations the
/// viewer may see, for the detail response.
async fn load_project_detail(
    state: &AppState,
    center_id: &str,
    scope: &ProjectScope,
    viewer: ProjectViewer,
    caller_user_id: &str,
) -> Result<CapstoneProjectDetail, ApiError> {
    let council_rows = sqlx::query(
        "SELECT m.examiner_user_id::text AS examiner_user_id, \
             u.full_name AS examiner_name, u.email AS examiner_email, \
             m.created_at::text AS assigned_at, \
             EXISTS(SELECT 1 FROM capstone_evaluations e \
               WHERE e.project_id = m.project_id \
                 AND e.defense_round = m.defense_round \
                 AND e.examiner_user_id = m.examiner_user_id \
                 AND e.deleted_at IS NULL) AS evaluated, \
             COALESCE((SELECT string_agg(r.code, ',' ORDER BY r.code) \
               FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
               WHERE ur.user_id = m.examiner_user_id \
                 AND r.code IN ('EXAMINER', 'TEACHER')), '') AS roles \
         FROM capstone_council_members m \
         JOIN users u ON u.id = m.examiner_user_id \
         WHERE m.project_id = $1::uuid AND m.center_id = $2::uuid \
           AND m.defense_round = $3 AND m.deleted_at IS NULL \
         ORDER BY m.created_at, m.id",
    )
    .bind(&scope.project.id)
    .bind(center_id)
    .bind(scope.project.defense_round)
    .fetch_all(&state.pool)
    .await?;
    let mut council = Vec::with_capacity(council_rows.len());
    for row in &council_rows {
        let roles: String = row.try_get("roles")?;
        council.push(CapstoneCouncilMember {
            examiner_user_id: row.try_get("examiner_user_id")?,
            examiner_name: row.try_get("examiner_name")?,
            examiner_email: row.try_get("examiner_email")?,
            roles: roles
                .split(',')
                .filter(|role| !role.is_empty())
                .map(str::to_string)
                .collect(),
            assigned_at: row.try_get("assigned_at")?,
            evaluated: row.try_get("evaluated")?,
        });
    }
    let evaluation_rows = sqlx::query(
        "SELECT e.id::text AS id, e.project_id::text AS project_id, \
             e.defense_round, \
             e.examiner_user_id::text AS examiner_user_id, \
             u.full_name AS examiner_name, \
             e.score_completion::float8 AS score_completion, \
             e.score_architecture::float8 AS score_architecture, \
             e.score_presentation::float8 AS score_presentation, \
             e.score_creativity::float8 AS score_creativity, \
             e.final_score::float8 AS final_score, e.comment, \
             e.created_at::text AS created_at \
         FROM capstone_evaluations e \
         JOIN users u ON u.id = e.examiner_user_id \
         WHERE e.project_id = $1::uuid AND e.center_id = $2::uuid \
           AND e.deleted_at IS NULL \
         ORDER BY e.defense_round, e.created_at, e.id",
    )
    .bind(&scope.project.id)
    .bind(center_id)
    .fetch_all(&state.pool)
    .await?;
    let finalized = matches!(
        scope.project.status.as_str(),
        "passed" | "revision_required"
    );
    let mut evaluations = Vec::new();
    for row in &evaluation_rows {
        let defense_round: i32 = row.try_get("defense_round")?;
        let examiner_user_id: String = row.try_get("examiner_user_id")?;
        if !evaluation_visible(
            viewer,
            defense_round,
            scope.project.defense_round,
            finalized,
            examiner_user_id == caller_user_id,
        ) {
            continue;
        }
        evaluations.push(CapstoneEvaluation {
            id: row.try_get("id")?,
            project_id: row.try_get("project_id")?,
            defense_round,
            examiner_user_id,
            examiner_name: row.try_get("examiner_name")?,
            score_completion: row.try_get("score_completion")?,
            score_architecture: row.try_get("score_architecture")?,
            score_presentation: row.try_get("score_presentation")?,
            score_creativity: row.try_get("score_creativity")?,
            final_score: row.try_get("final_score")?,
            comment: row.try_get("comment")?,
            created_at: row.try_get("created_at")?,
        });
    }
    Ok(CapstoneProjectDetail {
        project: scope.project.clone(),
        council,
        evaluations,
    })
}

/// Locks the project row inside a transaction and returns
/// its mutable state, so council changes, scheduling and
/// evaluations serialize per project and the finalization
/// check cannot race a council change.
struct LockedProject {
    class_id: String,
    student_id: String,
    status: String,
    defense_round: i32,
}

async fn lock_project(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    project_id: &str,
) -> Result<LockedProject, ApiError> {
    if uuid::Uuid::parse_str(project_id).is_err() {
        return Err(project_not_found());
    }
    let row = sqlx::query(
        "SELECT class_id::text AS class_id, \
             student_id::text AS student_id, status, defense_round \
         FROM capstone_projects \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(project_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Err(project_not_found());
    };
    Ok(LockedProject {
        class_id: row.try_get("class_id")?,
        student_id: row.try_get("student_id")?,
        status: row.try_get("status")?,
        defense_round: row.try_get("defense_round")?,
    })
}

/// Finalizes the current round when every live council
/// member has evaluated: stores the aggregate and the
/// pass/revision status and audits it, in the caller's
/// transaction. A no-op while members are still missing or
/// the round already finalized.
async fn maybe_finalize(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    project_id: &str,
    locked: &LockedProject,
) -> Result<(), ApiError> {
    if locked.status != "defense_scheduled" {
        return Ok(());
    }
    let council_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM capstone_council_members \
         WHERE project_id = $1::uuid AND defense_round = $2 \
           AND deleted_at IS NULL",
    )
    .bind(project_id)
    .bind(locked.defense_round)
    .fetch_one(&mut **tx)
    .await?;
    if council_count == 0 {
        return Ok(());
    }
    let totals: Vec<f64> = sqlx::query_scalar(
        "SELECT final_score::float8 FROM capstone_evaluations \
         WHERE project_id = $1::uuid AND defense_round = $2 \
           AND deleted_at IS NULL",
    )
    .bind(project_id)
    .bind(locked.defense_round)
    .fetch_all(&mut **tx)
    .await?;
    if i64::try_from(totals.len()).unwrap_or(i64::MAX) < council_count {
        return Ok(());
    }
    let Some((aggregate, passed)) = council_outcome(&totals) else {
        return Ok(());
    };
    sqlx::query(
        "UPDATE capstone_projects \
         SET status = $3, final_score = $4::numeric, \
             updated_at = now(), updated_by = $5::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(project_id)
    .bind(center_id)
    .bind(if passed {
        "passed"
    } else {
        "revision_required"
    })
    .bind(aggregate)
    .bind(actor_user_id)
    .execute(&mut **tx)
    .await?;
    audit_tx(
        tx,
        center_id,
        actor_user_id,
        "capstone.defense_finalized",
        "capstone_project",
        project_id,
    )
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/capstone/projects` — projects in the
/// caller's matrix scope, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/capstone/projects",
    tag = "capstone",
    description = "List capstone projects in the caller's scope, newest first, paginated page/perPage (default 20, max 100), filtered by classId, status (submitted/defense_scheduled/passed/revision_required) and free-text q over title and student name. SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR see the whole center, TEACHER their own classes, EXAMINER only projects they hold a council seat on, STUDENT their own project and PARENT a linked child's. Requires permission capstone:read.",
    params(ListCapstoneProjectsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of capstone projects", body = Envelope<Vec<CapstoneProject>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_capstone_projects(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListCapstoneProjectsQuery>,
) -> Result<Json<Envelope<Vec<CapstoneProject>>>, ApiError> {
    let (caller, center_id, roles) =
        require_capstone(&state, &headers, "capstone:read", &READ_ROLES).await?;
    if let Some(status) = query.status.as_deref() {
        if !PROJECT_STATUSES.contains(&status) {
            return Err(ApiError::validation(
                "status must be submitted, defense_scheduled, passed or revision_required.",
            ));
        }
    }
    let class_id = match query.class_id.as_deref() {
        Some(raw) if uuid::Uuid::parse_str(raw).is_ok() => Some(raw.to_string()),
        Some(_) => {
            return Ok(Envelope::paged(
                Vec::new(),
                page_meta(1, normalize_pagination(query.page, query.per_page).1, 0),
            ));
        }
        None => None,
    };
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let oversight = has_role(&roles, &OVERSIGHT_ROLES);
    let teacher = has_role(&roles, &["TEACHER"]);
    let examiner = has_role(&roles, &COUNCIL_MEMBER_ROLES);
    let student = has_role(&roles, &["STUDENT"]);
    let parent = has_role(&roles, &["PARENT"]);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM capstone_projects p \
         JOIN classes c ON c.id = p.class_id \
         JOIN courses co ON co.id = c.course_id \
         JOIN users su ON su.id = p.student_id \
         WHERE {PROJECT_LIST_SCOPE}"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(oversight)
    .bind(teacher)
    .bind(examiner)
    .bind(student)
    .bind(parent)
    .bind(class_id.as_deref())
    .bind(query.status.as_deref())
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let columns = PROJECT_COLUMNS.replace("$CALLER", "$2");
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {columns} FROM capstone_projects p \
         JOIN classes c ON c.id = p.class_id \
         JOIN courses co ON co.id = c.course_id \
         JOIN users su ON su.id = p.student_id \
         WHERE {PROJECT_LIST_SCOPE} \
         ORDER BY p.created_at DESC, p.id DESC \
         LIMIT $11 OFFSET $12"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(oversight)
    .bind(teacher)
    .bind(examiner)
    .bind(student)
    .bind(parent)
    .bind(class_id.as_deref())
    .bind(query.status.as_deref())
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut projects = Vec::with_capacity(rows.len());
    for row in &rows {
        projects.push(project_from_row(row)?);
    }
    Ok(Envelope::paged(projects, page_meta(page, per_page, total)))
}

/// `POST /api/v1/capstone/projects` — submit one project for
/// a class the student is enrolled in.
#[utoipa::path(
    post,
    path = "/api/v1/capstone/projects",
    tag = "capstone",
    description = "Submit one capstone project for a class: title 1-300 characters, optional description up to 5000 and optional http(s) githubUrl/demoUrl/slideUrl/videoUrl links the council reviews. A STUDENT submits their own project for a class they are actively or completed enrolled in (studentId omitted or themself); an ACADEMIC_MANAGER names the enrolled student in studentId. One live project per (class, student): a second answers 409 CAPSTONE_PROJECT_EXISTS. A class outside the center answers CLASS_NOT_FOUND, a cancelled class 422 INVALID_STATE_TRANSITION. Requires permission capstone:submit.",
    request_body = CreateCapstoneProjectRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Submitted capstone project", body = Envelope<CapstoneProjectDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_capstone_project(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateCapstoneProjectRequest>,
) -> Result<(StatusCode, Json<Envelope<CapstoneProjectDetail>>), ApiError> {
    let (caller, center_id, roles) =
        require_capstone(&state, &headers, "capstone:submit", &SUBMIT_ROLES).await?;
    let fields = validate_project_fields(
        &body.title,
        body.description.as_deref(),
        body.github_url.as_deref(),
        body.demo_url.as_deref(),
        body.slide_url.as_deref(),
        body.video_url.as_deref(),
    )?;
    let manager = has_role(&roles, &["ACADEMIC_MANAGER"]);
    let student_id = match (manager, body.student_id.as_deref()) {
        (true, Some(raw)) if uuid::Uuid::parse_str(raw).is_ok() => raw.to_string(),
        (true, _) => {
            return Err(ApiError::validation(
                "studentId is required when submitting on behalf of a student.",
            ));
        }
        (false, None) => caller.user_id().to_string(),
        (false, Some(raw)) if raw == caller.user_id() => raw.to_string(),
        (false, Some(_)) => return Err(permission_denied()),
    };
    if uuid::Uuid::parse_str(&body.class_id).is_err() {
        return Err(class_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let class_status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM classes \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&body.class_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(class_status) = class_status else {
        return Err(class_not_found());
    };
    if class_status == "cancelled" {
        return Err(invalid_state(
            "A cancelled class cannot receive a capstone project.",
        ));
    }
    let enrolled: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments \
           WHERE class_id = $1::uuid AND student_id = $2::uuid \
             AND center_id = $3::uuid AND deleted_at IS NULL \
             AND status IN ('active', 'completed'))",
    )
    .bind(&body.class_id)
    .bind(&student_id)
    .bind(&center_id)
    .fetch_one(&mut *tx)
    .await?;
    if !enrolled {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "NOT_ENROLLED_IN_CLASS",
            "The student is not enrolled in this class.",
        ));
    }
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM capstone_projects \
         WHERE class_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&body.class_id)
    .bind(&student_id)
    .fetch_optional(&mut *tx)
    .await?;
    if existing.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "CAPSTONE_PROJECT_EXISTS",
            "This student already has a capstone project in the class.",
        ));
    }
    let project_id: String = sqlx::query_scalar(
        "INSERT INTO capstone_projects \
             (center_id, class_id, student_id, title, description, \
              github_url, demo_url, slide_url, video_url, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, $7, $8, \
                 $9, $10::uuid, $10::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&body.class_id)
    .bind(&student_id)
    .bind(&fields.title)
    .bind(fields.description.as_deref())
    .bind(fields.github_url.as_deref())
    .bind(fields.demo_url.as_deref())
    .bind(fields.slide_url.as_deref())
    .bind(fields.video_url.as_deref())
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "capstone.project_submitted",
        "capstone_project",
        &project_id,
    )
    .await?;
    tx.commit().await?;
    let scope = load_project_scope(&state, &center_id, &project_id, &caller).await?;
    let viewer = project_viewer(&roles, &scope.relation);
    let detail = load_project_detail(&state, &center_id, &scope, viewer, caller.user_id()).await?;
    Ok((StatusCode::CREATED, Envelope::ok(detail)))
}

/// `GET /api/v1/capstone/projects/{id}` — detail with the
/// current council and the evaluations the caller may see.
#[utoipa::path(
    get,
    path = "/api/v1/capstone/projects/{id}",
    tag = "capstone",
    description = "One capstone project with its current-round council and the evaluations the caller may see: oversight and the class teacher see every sheet, a council member their own sheets plus a finalized round's other sheets, the student and a linked parent a round's sheets only after it finalized. A project outside the caller's scope answers CAPSTONE_PROJECT_NOT_FOUND. Requires permission capstone:read.",
    params(("id" = String, Path, description = "Capstone project id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Capstone project detail", body = Envelope<CapstoneProjectDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_capstone_project(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
) -> Result<Json<Envelope<CapstoneProjectDetail>>, ApiError> {
    let (caller, center_id, roles) =
        require_capstone(&state, &headers, "capstone:read", &READ_ROLES).await?;
    let scope = load_project_scope(&state, &center_id, &project_id, &caller).await?;
    let viewer = project_viewer(&roles, &scope.relation);
    if viewer == ProjectViewer::None {
        return Err(project_not_found());
    }
    Ok(Envelope::ok(
        load_project_detail(&state, &center_id, &scope, viewer, caller.user_id()).await?,
    ))
}

/// `PUT /api/v1/capstone/projects/{id}` — replace the
/// editable fields; a revision resubmission opens the next
/// defense round.
#[utoipa::path(
    put,
    path = "/api/v1/capstone/projects/{id}",
    tag = "capstone",
    description = "Replace the editable fields (title, description, githubUrl/demoUrl/slideUrl/videoUrl) of a capstone project. The student themself or an ACADEMIC_MANAGER, only while submitted; on a revision_required project this resubmits and opens the next defense round (schedule and final score cleared, earlier council and evaluations kept as history). A defense_scheduled or passed project answers 422 INVALID_STATE_TRANSITION, another student's project CAPSTONE_PROJECT_NOT_FOUND. Requires permission capstone:submit.",
    params(("id" = String, Path, description = "Capstone project id (UUID)")),
    request_body = UpdateCapstoneProjectRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated capstone project", body = Envelope<CapstoneProjectDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_capstone_project(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Json(body): Json<UpdateCapstoneProjectRequest>,
) -> Result<Json<Envelope<CapstoneProjectDetail>>, ApiError> {
    let (caller, center_id, roles) =
        require_capstone(&state, &headers, "capstone:submit", &SUBMIT_ROLES).await?;
    let fields = validate_project_fields(
        &body.title,
        body.description.as_deref(),
        body.github_url.as_deref(),
        body.demo_url.as_deref(),
        body.slide_url.as_deref(),
        body.video_url.as_deref(),
    )?;
    let manager = has_role(&roles, &["ACADEMIC_MANAGER"]);
    let mut tx = state.pool.begin().await?;
    let locked = lock_project(&mut tx, &center_id, &project_id).await?;
    if !manager && locked.student_id != caller.user_id() {
        return Err(project_not_found());
    }
    let resubmission = match locked.status.as_str() {
        "submitted" => false,
        "revision_required" => true,
        _ => {
            return Err(invalid_state(
                "Only a submitted or revision-required project can be updated.",
            ));
        }
    };
    sqlx::query(
        "UPDATE capstone_projects \
         SET title = $3, description = $4, github_url = $5, \
             demo_url = $6, slide_url = $7, video_url = $8, \
             status = 'submitted', \
             defense_round = defense_round + $9, \
             defense_at = CASE WHEN $9 = 1 THEN NULL ELSE defense_at END, \
             defense_location = CASE WHEN $9 = 1 THEN NULL \
                 ELSE defense_location END, \
             defense_online_url = CASE WHEN $9 = 1 THEN NULL \
                 ELSE defense_online_url END, \
             final_score = CASE WHEN $9 = 1 THEN NULL ELSE final_score END, \
             submitted_at = now(), updated_at = now(), \
             updated_by = $10::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&project_id)
    .bind(&center_id)
    .bind(&fields.title)
    .bind(fields.description.as_deref())
    .bind(fields.github_url.as_deref())
    .bind(fields.demo_url.as_deref())
    .bind(fields.slide_url.as_deref())
    .bind(fields.video_url.as_deref())
    .bind(i32::from(resubmission))
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        if resubmission {
            "capstone.project_resubmitted"
        } else {
            "capstone.project_updated"
        },
        "capstone_project",
        &project_id,
    )
    .await?;
    tx.commit().await?;
    let scope = load_project_scope(&state, &center_id, &project_id, &caller).await?;
    let viewer = project_viewer(&roles, &scope.relation);
    Ok(Envelope::ok(
        load_project_detail(&state, &center_id, &scope, viewer, caller.user_id()).await?,
    ))
}

/// `GET /api/v1/capstone/council-candidates` — active
/// EXAMINER/TEACHER accounts a council seat can go to.
#[utoipa::path(
    get,
    path = "/api/v1/capstone/council-candidates",
    tag = "capstone",
    description = "List active EXAMINER or TEACHER accounts of the caller's center that can hold a council seat, name order, paginated page/perPage (default 20, max 100), filtered by free-text q over name and email. Requires permission capstone:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(ListCouncilCandidatesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of council candidates", body = Envelope<Vec<CapstoneCouncilCandidate>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_council_candidates(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListCouncilCandidatesQuery>,
) -> Result<Json<Envelope<Vec<CapstoneCouncilCandidate>>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_capstone(&state, &headers, "capstone:manage", &MANAGE_ROLES).await?;
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM users u WHERE {CANDIDATE_SCOPE}"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT u.id::text AS user_id, u.full_name, u.email, \
             COALESCE((SELECT string_agg(r.code, ',' ORDER BY r.code) \
               FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
               WHERE ur.user_id = u.id \
                 AND r.code IN ('EXAMINER', 'TEACHER')), '') AS roles \
         FROM users u WHERE {CANDIDATE_SCOPE} \
         ORDER BY u.full_name, u.id \
         LIMIT $3 OFFSET $4"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut candidates = Vec::with_capacity(rows.len());
    for row in &rows {
        let roles: String = row.try_get("roles")?;
        candidates.push(CapstoneCouncilCandidate {
            user_id: row.try_get("user_id")?,
            full_name: row.try_get("full_name")?,
            email: row.try_get("email")?,
            roles: roles
                .split(',')
                .filter(|role| !role.is_empty())
                .map(str::to_string)
                .collect(),
        });
    }
    Ok(Envelope::paged(
        candidates,
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/capstone/projects/{id}/council` — assign
/// one council member for the current round.
#[utoipa::path(
    post,
    path = "/api/v1/capstone/projects/{id}/council",
    tag = "capstone",
    description = "Assign one active EXAMINER or TEACHER account of the center to the defense council of the project's current round. The project's own student cannot sit on the council. A duplicate live seat answers 409 CAPSTONE_COUNCIL_ALREADY_ASSIGNED, a finalized project 422 INVALID_STATE_TRANSITION, an account outside the center or without an eligible role USER_NOT_FOUND. Requires permission capstone:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Capstone project id (UUID)")),
    request_body = AssignCouncilMemberRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Project detail with the updated council", body = Envelope<CapstoneProjectDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn assign_council_member(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Json(body): Json<AssignCouncilMemberRequest>,
) -> Result<(StatusCode, Json<Envelope<CapstoneProjectDetail>>), ApiError> {
    let (caller, center_id, roles) =
        require_capstone(&state, &headers, "capstone:manage", &MANAGE_ROLES).await?;
    if uuid::Uuid::parse_str(&body.examiner_user_id).is_err() {
        return Err(user_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let locked = lock_project(&mut tx, &center_id, &project_id).await?;
    if !matches!(locked.status.as_str(), "submitted" | "defense_scheduled") {
        return Err(invalid_state(
            "The council of a finalized project cannot change.",
        ));
    }
    if body.examiner_user_id == locked.student_id {
        return Err(ApiError::validation(
            "The project's student cannot sit on its council.",
        ));
    }
    let eligible: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users u \
           WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
             AND u.status = 'active' \
             AND EXISTS(SELECT 1 FROM user_roles ur \
                   JOIN roles r ON r.id = ur.role_id \
                   WHERE ur.user_id = u.id \
                     AND r.code IN ('EXAMINER', 'TEACHER')))",
    )
    .bind(&body.examiner_user_id)
    .bind(&center_id)
    .fetch_one(&mut *tx)
    .await?;
    if !eligible {
        return Err(user_not_found());
    }
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM capstone_council_members \
         WHERE project_id = $1::uuid AND defense_round = $2 \
           AND examiner_user_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(&project_id)
    .bind(locked.defense_round)
    .bind(&body.examiner_user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if existing.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "CAPSTONE_COUNCIL_ALREADY_ASSIGNED",
            "This examiner already sits on the council for this round.",
        ));
    }
    sqlx::query(
        "INSERT INTO capstone_council_members \
             (center_id, class_id, project_id, examiner_user_id, \
              defense_round, assigned_by, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, \
                 $6::uuid, $6::uuid, $6::uuid)",
    )
    .bind(&center_id)
    .bind(&locked.class_id)
    .bind(&project_id)
    .bind(&body.examiner_user_id)
    .bind(locked.defense_round)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "capstone.council_assigned",
        "capstone_project",
        &project_id,
    )
    .await?;
    tx.commit().await?;
    let scope = load_project_scope(&state, &center_id, &project_id, &caller).await?;
    let viewer = project_viewer(&roles, &scope.relation);
    let detail = load_project_detail(&state, &center_id, &scope, viewer, caller.user_id()).await?;
    Ok((StatusCode::CREATED, Envelope::ok(detail)))
}

/// `DELETE /api/v1/capstone/projects/{id}/council/{examinerUserId}`
/// — remove a council seat that has not evaluated yet.
#[utoipa::path(
    delete,
    path = "/api/v1/capstone/projects/{id}/council/{examinerUserId}",
    tag = "capstone",
    description = "Remove one council seat of the current round (soft delete, so the member can be assigned again later). A member who already evaluated cannot be removed (422 INVALID_STATE_TRANSITION); removing the last unevaluated member finalizes the round when every remaining member has evaluated. A seat that does not exist answers CAPSTONE_PROJECT_NOT_FOUND. Requires permission capstone:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Capstone project id (UUID)"), ("examinerUserId" = String, Path, description = "Council member user id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Project detail with the updated council", body = Envelope<CapstoneProjectDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn remove_council_member(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((project_id, examiner_user_id)): Path<(String, String)>,
) -> Result<Json<Envelope<CapstoneProjectDetail>>, ApiError> {
    let (caller, center_id, roles) =
        require_capstone(&state, &headers, "capstone:manage", &MANAGE_ROLES).await?;
    if uuid::Uuid::parse_str(&examiner_user_id).is_err() {
        return Err(project_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let locked = lock_project(&mut tx, &center_id, &project_id).await?;
    if !matches!(locked.status.as_str(), "submitted" | "defense_scheduled") {
        return Err(invalid_state(
            "The council of a finalized project cannot change.",
        ));
    }
    let evaluated: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM capstone_evaluations \
           WHERE project_id = $1::uuid AND defense_round = $2 \
             AND examiner_user_id = $3::uuid AND deleted_at IS NULL)",
    )
    .bind(&project_id)
    .bind(locked.defense_round)
    .bind(&examiner_user_id)
    .fetch_one(&mut *tx)
    .await?;
    if evaluated {
        return Err(invalid_state(
            "A council member who already evaluated cannot be removed.",
        ));
    }
    let removed: Option<String> = sqlx::query_scalar(
        "UPDATE capstone_council_members \
         SET deleted_at = now(), deleted_by = $4::uuid, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE project_id = $1::uuid AND center_id = $2::uuid \
           AND defense_round = $3 \
           AND examiner_user_id = $5::uuid AND deleted_at IS NULL \
         RETURNING id::text",
    )
    .bind(&project_id)
    .bind(&center_id)
    .bind(locked.defense_round)
    .bind(caller.user_id())
    .bind(&examiner_user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if removed.is_none() {
        return Err(project_not_found());
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "capstone.council_removed",
        "capstone_project",
        &project_id,
    )
    .await?;
    maybe_finalize(&mut tx, &center_id, caller.user_id(), &project_id, &locked).await?;
    tx.commit().await?;
    let scope = load_project_scope(&state, &center_id, &project_id, &caller).await?;
    let viewer = project_viewer(&roles, &scope.relation);
    Ok(Envelope::ok(
        load_project_detail(&state, &center_id, &scope, viewer, caller.user_id()).await?,
    ))
}

/// `POST /api/v1/capstone/projects/{id}/schedule` — schedule
/// the defense once a council exists.
#[utoipa::path(
    post,
    path = "/api/v1/capstone/projects/{id}/schedule",
    tag = "capstone",
    description = "Schedule the defense of a submitted project (or reschedule before any evaluation): defenseAt RFC 3339 plus a defenseLocation room and/or an http(s) defenseOnlineUrl, at least one of the two. The current round needs at least one council member first (409 CAPSTONE_COUNCIL_EMPTY); a finalized project or one with evaluations already submitted answers 422 INVALID_STATE_TRANSITION. Requires permission capstone:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Capstone project id (UUID)")),
    request_body = ScheduleDefenseRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Project detail with the defense schedule", body = Envelope<CapstoneProjectDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn schedule_defense(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Json(body): Json<ScheduleDefenseRequest>,
) -> Result<Json<Envelope<CapstoneProjectDetail>>, ApiError> {
    let (caller, center_id, roles) =
        require_capstone(&state, &headers, "capstone:manage", &MANAGE_ROLES).await?;
    let defense_at =
        validate_timestamp(&body.defense_at, "defenseAt must be an RFC 3339 timestamp.")?;
    let location = trimmed_optional(
        body.defense_location.as_deref(),
        MAX_LOCATION_CHARS,
        "defenseLocation must be at most 300 characters.",
    )?;
    let online_url = validate_optional_url(
        body.defense_online_url.as_deref(),
        "defenseOnlineUrl must be an http(s) URL of at most 1000 characters.",
    )?;
    if location.is_none() && online_url.is_none() {
        return Err(ApiError::validation(
            "defenseLocation or defenseOnlineUrl is required.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    let locked = lock_project(&mut tx, &center_id, &project_id).await?;
    if !matches!(locked.status.as_str(), "submitted" | "defense_scheduled") {
        return Err(invalid_state(
            "Only a submitted project can be scheduled for defense.",
        ));
    }
    let council_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM capstone_council_members \
         WHERE project_id = $1::uuid AND defense_round = $2 \
           AND deleted_at IS NULL",
    )
    .bind(&project_id)
    .bind(locked.defense_round)
    .fetch_one(&mut *tx)
    .await?;
    if council_count == 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "CAPSTONE_COUNCIL_EMPTY",
            "Assign at least one council member before scheduling.",
        ));
    }
    let evaluation_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM capstone_evaluations \
         WHERE project_id = $1::uuid AND defense_round = $2 \
           AND deleted_at IS NULL",
    )
    .bind(&project_id)
    .bind(locked.defense_round)
    .fetch_one(&mut *tx)
    .await?;
    if evaluation_count > 0 {
        return Err(invalid_state(
            "The defense cannot move after evaluations were submitted.",
        ));
    }
    sqlx::query(
        "UPDATE capstone_projects \
         SET status = 'defense_scheduled', \
             defense_at = $3::timestamptz, defense_location = $4, \
             defense_online_url = $5, updated_at = now(), \
             updated_by = $6::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&project_id)
    .bind(&center_id)
    .bind(&defense_at)
    .bind(location.as_deref())
    .bind(online_url.as_deref())
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "capstone.defense_scheduled",
        "capstone_project",
        &project_id,
    )
    .await?;
    tx.commit().await?;
    let scope = load_project_scope(&state, &center_id, &project_id, &caller).await?;
    let viewer = project_viewer(&roles, &scope.relation);
    Ok(Envelope::ok(
        load_project_detail(&state, &center_id, &scope, viewer, caller.user_id()).await?,
    ))
}

/// `POST /api/v1/capstone/projects/{id}/evaluations` — one
/// council member's independent rubric evaluation.
#[utoipa::path(
    post,
    path = "/api/v1/capstone/projects/{id}/evaluations",
    tag = "capstone",
    description = "Submit the caller's independent council evaluation for the current defense round: scoreCompletion (30%), scoreArchitecture (25%), scorePresentation (25%) and scoreCreativity (20%), each 0-100 (422 GRADE_OUT_OF_RANGE outside), plus a required comment up to 5000 characters; the server computes the weighted finalScore. Only a member assigned to the current round of a defense_scheduled project can evaluate (anyone else answers CAPSTONE_PROJECT_NOT_FOUND); a second sheet answers 409 CAPSTONE_ALREADY_EVALUATED and an unscheduled defense 409 CAPSTONE_DEFENSE_NOT_SCHEDULED. When the last assigned member submits, the project finalizes with the council mean, passed at 50 or above. Requires permission capstone:evaluate.",
    params(("id" = String, Path, description = "Capstone project id (UUID)")),
    request_body = CreateCapstoneEvaluationRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Project detail after the evaluation", body = Envelope<CapstoneProjectDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_capstone_evaluation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Json(body): Json<CreateCapstoneEvaluationRequest>,
) -> Result<(StatusCode, Json<Envelope<CapstoneProjectDetail>>), ApiError> {
    let (caller, center_id, roles) =
        require_capstone(&state, &headers, "capstone:evaluate", &EVALUATE_ROLES).await?;
    let (scores, comment) = validate_evaluation(&body)?;
    let mut tx = state.pool.begin().await?;
    let locked = lock_project(&mut tx, &center_id, &project_id).await?;
    let assigned: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM capstone_council_members \
           WHERE project_id = $1::uuid AND defense_round = $2 \
             AND examiner_user_id = $3::uuid AND deleted_at IS NULL)",
    )
    .bind(&project_id)
    .bind(locked.defense_round)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    if !assigned {
        return Err(project_not_found());
    }
    if locked.status != "defense_scheduled" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "CAPSTONE_DEFENSE_NOT_SCHEDULED",
            "The defense is not scheduled for evaluation yet.",
        ));
    }
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM capstone_evaluations \
         WHERE project_id = $1::uuid AND defense_round = $2 \
           AND examiner_user_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(&project_id)
    .bind(locked.defense_round)
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    if existing.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "CAPSTONE_ALREADY_EVALUATED",
            "You already submitted an evaluation for this project.",
        ));
    }
    sqlx::query(
        "INSERT INTO capstone_evaluations \
             (center_id, class_id, project_id, examiner_user_id, \
              defense_round, score_completion, score_architecture, \
              score_presentation, score_creativity, final_score, \
              comment, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, \
                 $6::numeric, $7::numeric, $8::numeric, \
                 $9::numeric, $10::numeric, $11, $4::uuid, $4::uuid)",
    )
    .bind(&center_id)
    .bind(&locked.class_id)
    .bind(&project_id)
    .bind(caller.user_id())
    .bind(locked.defense_round)
    .bind(scores[0])
    .bind(scores[1])
    .bind(scores[2])
    .bind(scores[3])
    .bind(weighted_total(scores))
    .bind(&comment)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "capstone.evaluation_submitted",
        "capstone_project",
        &project_id,
    )
    .await?;
    maybe_finalize(&mut tx, &center_id, caller.user_id(), &project_id, &locked).await?;
    tx.commit().await?;
    let scope = load_project_scope(&state, &center_id, &project_id, &caller).await?;
    // The evaluator reads back as a council member even when
    // their only role is ACADEMIC_MANAGER.
    let viewer = match project_viewer(&roles, &scope.relation) {
        ProjectViewer::None => ProjectViewer::CouncilMember,
        viewer => viewer,
    };
    let detail = load_project_detail(&state, &center_id, &scope, viewer, caller.user_id()).await?;
    Ok((StatusCode::CREATED, Envelope::ok(detail)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rubric_weights_sum_to_one_and_weight_the_total() {
        assert!((RUBRIC_WEIGHTS.iter().sum::<f64>() - 1.0).abs() < f64::EPSILON);
        // 80*.30 + 70*.25 + 90*.25 + 60*.20 = 24+17.5+22.5+12.
        assert_eq!(weighted_total([80.0, 70.0, 90.0, 60.0]), 76.0);
        assert_eq!(weighted_total([100.0, 100.0, 100.0, 100.0]), 100.0);
        assert_eq!(weighted_total([0.0, 0.0, 0.0, 0.0]), 0.0);
    }

    #[test]
    fn council_outcome_means_members_and_applies_threshold() {
        assert_eq!(council_outcome(&[]), None);
        assert_eq!(council_outcome(&[76.0, 64.0]), Some((70.0, true)));
        assert_eq!(council_outcome(&[50.0]), Some((50.0, true)));
        assert_eq!(council_outcome(&[49.99, 50.0]), Some((50.0, true)));
        assert_eq!(council_outcome(&[40.0, 55.0]), Some((47.5, false)));
    }

    #[test]
    fn evaluation_validation_bounds_scores_and_comment() {
        let valid = CreateCapstoneEvaluationRequest {
            score_completion: 80.0,
            score_architecture: 70.5,
            score_presentation: 90.0,
            score_creativity: 60.0,
            comment: "  Tốt  ".to_string(),
        };
        let (scores, comment) = validate_evaluation(&valid).expect("valid evaluation");
        assert_eq!(scores, [80.0, 70.5, 90.0, 60.0]);
        assert_eq!(comment, "Tốt");
        for bad_score in [-1.0, 100.01, f64::NAN, f64::INFINITY] {
            let request = CreateCapstoneEvaluationRequest {
                score_completion: bad_score,
                ..CreateCapstoneEvaluationRequest {
                    score_completion: 0.0,
                    score_architecture: 0.0,
                    score_presentation: 0.0,
                    score_creativity: 0.0,
                    comment: "x".to_string(),
                }
            };
            assert!(validate_evaluation(&request).is_err());
        }
        let blank_comment = CreateCapstoneEvaluationRequest {
            score_completion: 1.0,
            score_architecture: 1.0,
            score_presentation: 1.0,
            score_creativity: 1.0,
            comment: "   ".to_string(),
        };
        assert!(validate_evaluation(&blank_comment).is_err());
    }

    #[test]
    fn project_links_must_be_http_urls() {
        assert_eq!(
            validate_optional_url(Some(" https://github.com/a/b "), "x").expect("https link"),
            Some("https://github.com/a/b".to_string())
        );
        assert_eq!(validate_optional_url(Some(""), "x").expect("blank"), None);
        assert_eq!(validate_optional_url(None, "x").expect("missing"), None);
        for bad in [
            "github.com/a/b",
            "javascript:alert(1)",
            "ftp://example.com/x",
            "https://exa mple.com",
            "https://",
        ] {
            assert!(validate_optional_url(Some(bad), "x").is_err(), "{bad}");
        }
    }

    #[test]
    fn viewer_scope_needs_both_role_and_relation() {
        let relation = ProjectRelation {
            class_teacher: true,
            council_assigned: true,
            own: true,
            parent_linked: true,
        };
        let roles = |codes: &[&str]| {
            codes
                .iter()
                .map(std::string::ToString::to_string)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            project_viewer(&roles(&["SUPER_ADMIN"]), &relation),
            ProjectViewer::Oversight
        );
        assert_eq!(
            project_viewer(&roles(&["TEACHER"]), &relation),
            ProjectViewer::ClassTeacher
        );
        assert_eq!(
            project_viewer(&roles(&["EXAMINER"]), &relation),
            ProjectViewer::CouncilMember
        );
        assert_eq!(
            project_viewer(&roles(&["STUDENT"]), &relation),
            ProjectViewer::OwnStudent
        );
        assert_eq!(
            project_viewer(&roles(&["PARENT"]), &relation),
            ProjectViewer::LinkedParent
        );
        // A custom role with the permission but no matrix role
        // reaches nothing, and a matrix role without the
        // relation reaches nothing either.
        assert_eq!(
            project_viewer(&roles(&["CUSTOM"]), &relation),
            ProjectViewer::None
        );
        let unrelated = ProjectRelation {
            class_teacher: false,
            council_assigned: false,
            own: false,
            parent_linked: false,
        };
        assert_eq!(
            project_viewer(&roles(&["EXAMINER", "STUDENT", "PARENT"]), &unrelated),
            ProjectViewer::None
        );
    }

    #[test]
    fn evaluations_hide_until_the_round_finalizes() {
        // Current round, not finalized: only oversight, the
        // class teacher and the sheet's author see it.
        assert!(evaluation_visible(
            ProjectViewer::Oversight,
            1,
            1,
            false,
            false
        ));
        assert!(evaluation_visible(
            ProjectViewer::ClassTeacher,
            1,
            1,
            false,
            false
        ));
        assert!(evaluation_visible(
            ProjectViewer::CouncilMember,
            1,
            1,
            false,
            true
        ));
        assert!(!evaluation_visible(
            ProjectViewer::CouncilMember,
            1,
            1,
            false,
            false
        ));
        assert!(!evaluation_visible(
            ProjectViewer::OwnStudent,
            1,
            1,
            false,
            false
        ));
        assert!(!evaluation_visible(
            ProjectViewer::LinkedParent,
            1,
            1,
            false,
            false
        ));
        // Finalized current round and any earlier round are
        // visible to everyone in scope.
        for viewer in [
            ProjectViewer::CouncilMember,
            ProjectViewer::OwnStudent,
            ProjectViewer::LinkedParent,
        ] {
            assert!(evaluation_visible(viewer, 1, 1, true, false));
            assert!(evaluation_visible(viewer, 1, 2, false, false));
        }
        assert!(!evaluation_visible(ProjectViewer::None, 1, 1, true, true));
    }

    #[test]
    fn defense_timestamp_shape_is_checked() {
        assert!(validate_timestamp("2026-12-20T09:00:00+07:00", "x").is_ok());
        assert!(validate_timestamp("2026-12-20 09:00:00", "x").is_err());
        assert!(validate_timestamp("2026-13-20T09:00:00Z", "x").is_err());
        assert!(validate_timestamp("tomorrow", "x").is_err());
    }
}
