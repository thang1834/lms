//! HTTP handlers for the internal pedagogy notebook and the
//! personal exercise template bank (phase 6, issue #10,
//! FR-PEDAGOGY-01 + FR-ASG-BANK-01).
//!
//! The pedagogy notebook is private per student: the teacher
//! and TA responsible for a student -- teaching or assisting a
//! class the student is actively enrolled in -- read every
//! note about that student so handover between them is
//! seamless, write their own notes, and edit or delete only
//! their own. A teacher or TA who is not responsible for the
//! student gets the same `STUDENT_NOT_FOUND` as a missing one,
//! and students/parents never reach these endpoints.
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER` hold read-only oversight of
//! the whole center (safeguarding and academic quality) but
//! never write; `CLASS_COORDINATOR` gets nothing, coordination
//! already has the care log for operational follow-up. That
//! manager decision is recorded in migration 0040 and RBAC
//! matrix section 3.3.
//!
//! The exercise template bank is personal: only the owner
//! (TEACHER or TA) reads or changes a template. Cloning a
//! template creates a real assignment in the existing
//! assignments module for a class the owner teaches (TEACHER
//! only, mirroring `assignments:create`, which excludes TA),
//! copying title, description, score scale, gradebook weight
//! and late policy, with deadline and draft/published chosen
//! at clone time (draft by default, so a clone never reaches
//! students before the teacher reviews it). Starter code and
//! test cases stay on the template: `assignments` has no
//! columns for them yet (the Monaco/code-editor slice owns
//! that) and test cases must never leak into the
//! student-visible description. `sourceTemplateId` on the
//! clone result and `cloneCount`/`lastClonedAt` on the
//! template keep the provenance.
//!
//! Scope mirrors the earlier teacher slices: the caller's
//! `center_id` scopes every row and platform accounts are
//! refused.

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

/// Roles with read-only oversight of the whole center's
/// pedagogy notebook. Deliberately narrower than the cockpit
/// manager set: no `CLASS_COORDINATOR`.
const OVERSIGHT_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Teaching staff roles that write notes and own templates.
const STAFF_ROLES: [&str; 2] = ["TEACHER", "TA"];
/// Note categories, mirrored by the CHECK constraint in 0040.
const NOTE_CATEGORIES: [&str; 5] = ["progress", "habit", "difficulty", "behavior", "other"];
/// Attention levels, mirrored by the CHECK constraint in 0040.
const ATTENTION_LEVELS: [&str; 3] = ["normal", "watch", "urgent"];
const MAX_NOTE_TITLE_CHARS: usize = 200;
const MAX_NOTE_CONTENT_CHARS: usize = 5000;
const MAX_TEMPLATE_TITLE_CHARS: usize = 200;
const MAX_TEMPLATE_DESCRIPTION_CHARS: usize = 5000;
const MAX_TEMPLATE_CODE_CHARS: usize = 20000;
const MAX_TEMPLATE_CATEGORY_CHARS: usize = 80;
const DEFAULT_MAX_SCORE: f64 = 10.0;
const MAX_MAX_SCORE: f64 = 1000.0;
const DEFAULT_WEIGHT: f64 = 1.0;
const MAX_WEIGHT: f64 = 100.0;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One student the caller may open the pedagogy notebook for,
/// with live note counts. For teaching staff this is only
/// students they are responsible for; oversight managers see
/// every active student of the center.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PedagogyStudent {
    pub student_id: String,
    pub student_name: String,
    pub student_email: String,
    /// Live pedagogy notes about this student.
    pub note_count: i64,
    /// Live notes flagged `watch` or `urgent`.
    pub attention_note_count: i64,
    /// Newest live note time, null when there are none.
    pub last_note_at: Option<String>,
    /// Codes of the classes through which the caller is
    /// responsible for the student; empty for oversight
    /// managers who are not teaching staff of the student.
    pub responsible_class_codes: Vec<String>,
}

/// One internal pedagogy note. `mine` marks the caller's own
/// notes, the only ones they may edit or delete.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PedagogyNote {
    pub id: String,
    pub student_id: String,
    pub student_name: String,
    pub author_id: String,
    pub author_name: String,
    /// Optional class the observation came from.
    pub class_id: Option<String>,
    pub class_code: Option<String>,
    /// `progress`, `habit`, `difficulty`, `behavior` or `other`.
    pub category: String,
    /// `normal`, `watch` or `urgent`.
    pub attention_level: String,
    pub title: Option<String>,
    pub content: String,
    pub pinned: bool,
    pub mine: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Body of create/update pedagogy note; update replaces the
/// whole note. `classId` optionally ties the observation to a
/// class the author teaches/assists and the student is
/// actively enrolled in.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PedagogyNoteRequest {
    pub class_id: Option<String>,
    /// Default `progress`.
    pub category: Option<String>,
    /// Default `normal`.
    pub attention_level: Option<String>,
    /// At most 200 characters.
    pub title: Option<String>,
    /// 1-5000 characters, internal only.
    pub content: String,
    /// Default false; pinned notes list first.
    pub pinned: Option<bool>,
}

/// Query of the pedagogy student list and note list.
#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct PedagogyStudentsQuery {
    /// Name or email fragment, case-insensitive.
    pub q: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// Query of one student's note list.
#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct PedagogyNotesQuery {
    /// Filter by note category.
    pub category: Option<String>,
    /// Filter by attention level.
    pub attention_level: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// One personal exercise template of the caller.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ExerciseTemplate {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    /// Starter code kept in the bank; not copied to students
    /// until assignments gain a starter-code column.
    pub starter_code: Option<String>,
    /// Test cases kept in the bank; never copied into the
    /// student-visible assignment description.
    pub test_cases: Option<String>,
    pub category: Option<String>,
    pub max_score: f64,
    pub weight: f64,
    pub allow_late: bool,
    pub clone_count: i64,
    pub last_cloned_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Body of create/update exercise template; update replaces
/// the whole template.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExerciseTemplateRequest {
    /// 1-200 characters, unique among the owner's live
    /// templates case-insensitively.
    pub title: String,
    /// At most 5000 characters.
    pub description: Option<String>,
    /// At most 20000 characters.
    pub starter_code: Option<String>,
    /// At most 20000 characters.
    pub test_cases: Option<String>,
    /// Free-form bank grouping, at most 80 characters.
    pub category: Option<String>,
    /// Score scale, greater than 0 and at most 1000; default 10.
    pub max_score: Option<f64>,
    /// Gradebook coefficient, greater than 0 and at most 100;
    /// default 1.
    pub weight: Option<f64>,
    /// Accept late submissions on clones; default true.
    pub allow_late: Option<bool>,
}

/// Query of the caller's template bank.
#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ExerciseTemplatesQuery {
    /// Title, description or category fragment,
    /// case-insensitive.
    pub q: Option<String>,
    /// Exact category filter.
    pub category: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// Body of cloning a template into a class the caller teaches.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloneExerciseTemplateRequest {
    /// Target class id; the caller must be its teacher.
    pub class_id: String,
    /// Deadline as an ISO-8601 timestamp with offset; omit for
    /// none.
    pub due_at: Option<String>,
    /// `draft` (default, staff only) or `published` (visible
    /// to students immediately).
    pub status: Option<String>,
    /// Optional title override for the cloned assignment;
    /// defaults to the template title.
    pub title: Option<String>,
}

/// The assignment created by cloning a template.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ClonedAssignment {
    pub assignment_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub title: String,
    /// `draft` or `published`.
    pub status: String,
    pub max_score: f64,
    pub weight: f64,
    pub due_at: Option<String>,
    pub allow_late: bool,
    /// Template this assignment was cloned from.
    pub source_template_id: String,
    /// The template's clone count after this clone.
    pub template_clone_count: i64,
}

// ---------------------------------------------------------------------
// Pure validation and scope rules (unit-tested)
// ---------------------------------------------------------------------

/// How the caller reaches the pedagogy notebook: oversight
/// managers read the whole center, teaching staff only their
/// responsible students, everyone else nothing. Oversight
/// wins over staff so a manager who also teaches still reads
/// center-wide, but writing additionally requires a staff
/// role and responsibility (checked per student).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NotebookReach {
    Oversight,
    Staff,
    None,
}

fn notebook_reach(roles: &[String]) -> NotebookReach {
    if has_role(roles, &OVERSIGHT_ROLES) {
        NotebookReach::Oversight
    } else if has_role(roles, &STAFF_ROLES) {
        NotebookReach::Staff
    } else {
        NotebookReach::None
    }
}

/// Whether the caller is responsible for a student through one
/// class: a TEACHER role counts the class-teacher assignment,
/// a TA role counts the assistant assignment, so a custom
/// permission grant alone never widens scope.
/// Which class assignment the caller holds, for the
/// responsibility rule.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ClassAssignment {
    Teacher,
    Assistant,
}

fn responsible_for_class(roles: &[String], assignment: ClassAssignment) -> bool {
    match assignment {
        ClassAssignment::Teacher => has_role(roles, &["TEACHER"]),
        ClassAssignment::Assistant => has_role(roles, &["TA"]),
    }
}

/// Whether the caller may edit or delete one note: only its
/// author, only while still responsible for the student, and
/// only with a teaching-staff role (oversight is read-only).
/// Whether the caller wrote the note in question.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NoteAuthorship {
    Author,
    Other,
}

/// Whether the caller is still responsible for the student.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StudentResponsibility {
    Responsible,
    NotResponsible,
}

fn can_modify_note(
    roles: &[String],
    authorship: NoteAuthorship,
    responsibility: StudentResponsibility,
) -> bool {
    authorship == NoteAuthorship::Author
        && responsibility == StudentResponsibility::Responsible
        && has_role(roles, &STAFF_ROLES)
}

/// Trims an optional text field: blank becomes `None`, over
/// the cap is a validation error naming the field.
fn clean_optional(
    raw: Option<&str>,
    max_chars: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) if value.chars().count() <= max_chars => Ok(Some(value.to_string())),
        Some(_) => Err(ApiError::validation(message)),
    }
}

/// One validated pedagogy note ready to store.
#[derive(Debug, PartialEq, Eq)]
struct ValidatedNote {
    class_id: Option<String>,
    category: String,
    attention_level: String,
    title: Option<String>,
    content: String,
    pinned: bool,
}

fn validate_note(body: &PedagogyNoteRequest) -> Result<ValidatedNote, ApiError> {
    let category = match body.category.as_deref().map(str::trim) {
        None | Some("") => "progress".to_string(),
        Some(value) if NOTE_CATEGORIES.contains(&value) => value.to_string(),
        Some(_) => {
            return Err(ApiError::validation(
                "category must be one of progress, habit, difficulty, behavior, other.",
            ))
        }
    };
    let attention_level = match body.attention_level.as_deref().map(str::trim) {
        None | Some("") => "normal".to_string(),
        Some(value) if ATTENTION_LEVELS.contains(&value) => value.to_string(),
        Some(_) => {
            return Err(ApiError::validation(
                "attentionLevel must be one of normal, watch, urgent.",
            ))
        }
    };
    let content = body.content.trim();
    if content.is_empty() || content.chars().count() > MAX_NOTE_CONTENT_CHARS {
        return Err(ApiError::validation(
            "content must be between 1 and 5000 characters.",
        ));
    }
    let class_id = match body.class_id.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) if uuid::Uuid::parse_str(value).is_ok() => Some(value.to_string()),
        Some(_) => return Err(ApiError::validation("classId must be a class id.")),
    };
    Ok(ValidatedNote {
        class_id,
        category,
        attention_level,
        title: clean_optional(
            body.title.as_deref(),
            MAX_NOTE_TITLE_CHARS,
            "title must be at most 200 characters.",
        )?,
        content: content.to_string(),
        pinned: body.pinned.unwrap_or(false),
    })
}

/// One validated exercise template ready to store.
#[derive(Debug, PartialEq)]
struct ValidatedTemplate {
    title: String,
    description: Option<String>,
    starter_code: Option<String>,
    test_cases: Option<String>,
    category: Option<String>,
    max_score: f64,
    weight: f64,
    allow_late: bool,
}

fn round_two_decimals(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// Score scale, same rule as assignments so a clone never
/// needs rescaling.
fn validate_max_score(raw: Option<f64>) -> Result<f64, ApiError> {
    let max_score = raw.unwrap_or(DEFAULT_MAX_SCORE);
    if !max_score.is_finite() || max_score <= 0.0 || max_score > MAX_MAX_SCORE {
        return Err(ApiError::validation(
            "maxScore must be greater than 0 and at most 1000.",
        ));
    }
    let max_score = round_two_decimals(max_score);
    if max_score <= 0.0 {
        return Err(ApiError::validation(
            "maxScore must be greater than 0 and at most 1000.",
        ));
    }
    Ok(max_score)
}

/// Gradebook coefficient, same rule as assignments.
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

fn validate_template(body: &ExerciseTemplateRequest) -> Result<ValidatedTemplate, ApiError> {
    let title = body.title.trim();
    if title.is_empty()
        || title.chars().count() > MAX_TEMPLATE_TITLE_CHARS
        || title.chars().any(char::is_control)
    {
        return Err(ApiError::validation(
            "title must be between 1 and 200 characters.",
        ));
    }
    Ok(ValidatedTemplate {
        title: title.to_string(),
        description: clean_optional(
            body.description.as_deref(),
            MAX_TEMPLATE_DESCRIPTION_CHARS,
            "description must be at most 5000 characters.",
        )?,
        starter_code: clean_optional(
            body.starter_code.as_deref(),
            MAX_TEMPLATE_CODE_CHARS,
            "starterCode must be at most 20000 characters.",
        )?,
        test_cases: clean_optional(
            body.test_cases.as_deref(),
            MAX_TEMPLATE_CODE_CHARS,
            "testCases must be at most 20000 characters.",
        )?,
        category: clean_optional(
            body.category.as_deref(),
            MAX_TEMPLATE_CATEGORY_CHARS,
            "category must be at most 80 characters.",
        )?,
        max_score: validate_max_score(body.max_score)?,
        weight: validate_weight(body.weight)?,
        allow_late: body.allow_late.unwrap_or(true),
    })
}

/// One validated clone request ready to apply.
#[derive(Debug, PartialEq, Eq)]
struct ValidatedClone {
    class_id: String,
    due_at: Option<String>,
    status: String,
    title: Option<String>,
}

/// Shape-checks an ISO-8601 timestamp with offset
/// (`2026-12-20T23:59:00+07:00` or `...Z`) so the database
/// cast that follows can never fail on user input; the same
/// rule the assignments module applies to deadlines.
fn is_iso_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < 17 {
        return false;
    }
    let digit = |index: usize| bytes.get(index).is_some_and(u8::is_ascii_digit);
    let shape = [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15]
        .iter()
        .all(|&index| digit(index))
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':';
    if !shape {
        return false;
    }
    let number =
        |from: usize, len: usize| -> i64 { value[from..from + len].parse().expect("digits") };
    let (month, day, hour, minute) = (number(5, 2), number(8, 2), number(11, 2), number(14, 2));
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return false;
    }
    let mut rest = &value[16..];
    if let Some(seconds) = rest.strip_prefix(':') {
        if seconds.len() < 2 || !seconds.as_bytes()[..2].iter().all(u8::is_ascii_digit) {
            return false;
        }
        if seconds[..2].parse::<i64>().expect("digits") > 60 {
            return false;
        }
        rest = &seconds[2..];
        if let Some(fraction) = rest.strip_prefix('.') {
            let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return false;
            }
            rest = &fraction[digits..];
        }
    }
    rest == "Z"
        || rest == "z"
        || (rest.len() == 6
            && (rest.starts_with('+') || rest.starts_with('-'))
            && rest.as_bytes()[3] == b':'
            && [1, 2, 4, 5]
                .iter()
                .all(|&index| rest.as_bytes()[index].is_ascii_digit()))
}

fn validate_clone(body: &CloneExerciseTemplateRequest) -> Result<ValidatedClone, ApiError> {
    let class_id = body.class_id.trim();
    if uuid::Uuid::parse_str(class_id).is_err() {
        return Err(ApiError::validation("classId must be a class id."));
    }
    let status = match body.status.as_deref().map(str::trim) {
        // Draft by default: a clone reaches students only when
        // the teacher explicitly publishes it.
        None | Some("" | "draft") => "draft".to_string(),
        Some("published") => "published".to_string(),
        Some(_) => return Err(ApiError::validation("status must be draft or published.")),
    };
    let due_at = clean_optional(
        body.due_at.as_deref(),
        40,
        "dueAt must be an ISO-8601 timestamp.",
    )?;
    if let Some(value) = &due_at {
        if !is_iso_timestamp(value) {
            return Err(ApiError::validation(
                "dueAt must be an ISO-8601 timestamp with offset.",
            ));
        }
    }
    let title = clean_optional(
        body.title.as_deref(),
        MAX_TEMPLATE_TITLE_CHARS,
        "title must be at most 200 characters.",
    )?;
    if title
        .as_deref()
        .is_some_and(|value| value.chars().any(char::is_control))
    {
        return Err(ApiError::validation(
            "title must be between 1 and 200 characters.",
        ));
    }
    Ok(ValidatedClone {
        class_id: class_id.to_string(),
        due_at,
        status,
        title,
    })
}

/// Escapes a search fragment for `ILIKE ... ESCAPE '\'` and
/// wraps it in `%...%`; blank search becomes `None`.
fn like_pattern(raw: Option<&str>) -> Option<String> {
    let value = raw.map(str::trim).filter(|value| !value.is_empty())?;
    let mut pattern = String::with_capacity(value.len() + 2);
    pattern.push('%');
    for ch in value.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    Some(pattern)
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn student_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "STUDENT_NOT_FOUND",
        "Student not found.",
    )
}

fn note_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "PEDAGOGY_NOTE_NOT_FOUND",
        "Pedagogy note not found.",
    )
}

fn template_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "EXERCISE_TEMPLATE_NOT_FOUND",
        "Exercise template not found.",
    )
}

fn class_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "CLASS_NOT_FOUND", "Class not found.")
}

fn template_title_taken() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "EXERCISE_TEMPLATE_TITLE_TAKEN",
        "An exercise template with this title already exists in your bank.",
    )
}

/// Requires the given permission, a center scope and one of
/// the allowed matrix roles; returns the caller, their center
/// id and their role codes.
async fn require_pedagogy(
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

/// Whether the caller is responsible for the student through
/// any live class with an active enrollment, applying the
/// role/assignment rule of `responsible_for_class` in SQL:
/// `$4` = caller may count class-teacher assignments
/// (TEACHER role), `$5` = assistant assignments (TA role).
const RESPONSIBLE_EXISTS: &str = "EXISTS ( \
     SELECT 1 FROM enrollments e \
     JOIN classes c ON c.id = e.class_id \
     WHERE e.center_id = $2::uuid AND e.student_id = $1::uuid \
       AND e.status = 'active' AND e.deleted_at IS NULL \
       AND c.deleted_at IS NULL \
       AND (($4 AND c.teacher_id = $3::uuid) \
         OR ($5 AND c.assistant_id = $3::uuid)))";

/// Resolves whether the caller may open one student's
/// notebook, and whether they are responsible staff of the
/// student. A student who is not an active STUDENT of the
/// center, or whom staff is not responsible for, answers
/// `STUDENT_NOT_FOUND` so existence never leaks.
async fn student_access(
    state: &AppState,
    center_id: &str,
    student_id: &str,
    caller: &Authorized,
    roles: &[String],
) -> Result<bool, ApiError> {
    if uuid::Uuid::parse_str(student_id).is_err() {
        return Err(student_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RESPONSIBLE_EXISTS} AS responsible \
         FROM users u \
         WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
           AND u.status = 'active' \
           AND EXISTS (SELECT 1 FROM user_roles ur \
                       JOIN roles r ON r.id = ur.role_id \
                           AND r.code = 'STUDENT' \
                       WHERE ur.user_id = u.id)"
    )))
    .bind(student_id)
    .bind(center_id)
    .bind(caller.user_id())
    .bind(responsible_for_class(roles, ClassAssignment::Teacher))
    .bind(responsible_for_class(roles, ClassAssignment::Assistant))
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(student_not_found());
    };
    let responsible: bool = row.try_get("responsible")?;
    match notebook_reach(roles) {
        NotebookReach::Oversight => Ok(responsible),
        NotebookReach::Staff if responsible => Ok(true),
        _ => Err(student_not_found()),
    }
}

/// Validates the optional class context of a note: the class
/// must be live in the center, taught/assisted by the author
/// under their staff role, with the student actively
/// enrolled. Anything else answers `CLASS_NOT_FOUND`.
async fn validate_note_class(
    state: &AppState,
    center_id: &str,
    student_id: &str,
    class_id: &str,
    caller: &Authorized,
    roles: &[String],
) -> Result<(), ApiError> {
    let ok: Option<bool> = sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM enrollments e \
             WHERE e.class_id = c.id AND e.student_id = $3::uuid \
               AND e.status = 'active' AND e.deleted_at IS NULL) \
         FROM classes c \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL \
           AND (($5 AND c.teacher_id = $4::uuid) \
             OR ($6 AND c.assistant_id = $4::uuid))",
    )
    .bind(class_id)
    .bind(center_id)
    .bind(student_id)
    .bind(caller.user_id())
    .bind(responsible_for_class(roles, ClassAssignment::Teacher))
    .bind(responsible_for_class(roles, ClassAssignment::Assistant))
    .fetch_optional(&state.pool)
    .await?;
    match ok {
        Some(true) => Ok(()),
        _ => Err(class_not_found()),
    }
}

const NOTE_COLUMNS: &str = "n.id::text AS id, n.student_id::text AS student_id, \
     su.full_name AS student_name, n.author_id::text AS author_id, \
     au.full_name AS author_name, n.class_id::text AS class_id, \
     c.code AS class_code, n.category, n.attention_level, n.title, \
     n.content, n.pinned, n.created_at::text AS created_at, \
     n.updated_at::text AS updated_at";

const NOTE_JOINS: &str = "FROM pedagogy_notes n \
     JOIN users su ON su.id = n.student_id \
     JOIN users au ON au.id = n.author_id \
     LEFT JOIN classes c ON c.id = n.class_id";

fn row_to_note(row: &sqlx::postgres::PgRow, caller_id: &str) -> Result<PedagogyNote, ApiError> {
    let author_id: String = row.try_get("author_id")?;
    Ok(PedagogyNote {
        id: row.try_get("id")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        mine: author_id == caller_id,
        author_id,
        author_name: row.try_get("author_name")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        category: row.try_get("category")?,
        attention_level: row.try_get("attention_level")?,
        title: row.try_get("title")?,
        content: row.try_get("content")?,
        pinned: row.try_get("pinned")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Loads one live note of the center by id, without any scope
/// decision; callers check student access and authorship.
async fn load_note(
    state: &AppState,
    center_id: &str,
    note_id: &str,
    caller_id: &str,
) -> Result<PedagogyNote, ApiError> {
    if uuid::Uuid::parse_str(note_id).is_err() {
        return Err(note_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {NOTE_COLUMNS} {NOTE_JOINS} \
         WHERE n.id = $1::uuid AND n.center_id = $2::uuid \
           AND n.deleted_at IS NULL"
    )))
    .bind(note_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => row_to_note(&row, caller_id),
        None => Err(note_not_found()),
    }
}

/// Loads a note the caller may modify: it must exist, the
/// caller must be its author, and the caller must still be
/// responsible staff of the student. Every other case answers
/// `PEDAGOGY_NOTE_NOT_FOUND`.
async fn load_modifiable_note(
    state: &AppState,
    center_id: &str,
    note_id: &str,
    caller: &Authorized,
    roles: &[String],
) -> Result<PedagogyNote, ApiError> {
    let note = load_note(state, center_id, note_id, caller.user_id()).await?;
    // Reuse the student-access rule: staff no longer
    // responsible answers STUDENT_NOT_FOUND there, which for a
    // note mutation must read as the note not existing.
    let responsible = student_access(state, center_id, &note.student_id, caller, roles)
        .await
        .unwrap_or(false);
    let authorship = if note.mine {
        NoteAuthorship::Author
    } else {
        NoteAuthorship::Other
    };
    let responsibility = if responsible {
        StudentResponsibility::Responsible
    } else {
        StudentResponsibility::NotResponsible
    };
    if !can_modify_note(roles, authorship, responsibility) {
        return Err(note_not_found());
    }
    Ok(note)
}

// ---------------------------------------------------------------------
// Pedagogy notebook endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/teacher/pedagogy/students` — students whose
/// notebook the caller may open.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/pedagogy/students",
    tag = "teacher",
    description = "Students whose internal pedagogy notebook the caller may open (FR-PEDAGOGY-01), paginated page/perPage (default 20, max 100), name order, optional q name/email fragment. TEACHER/TA see only students actively enrolled in a class they teach/assist, with the responsible class codes; SUPER_ADMIN/ACADEMIC_MANAGER see every active student of the center read-only. Each row carries live note counts, watch/urgent counts and the newest note time. Requires permission pedagogy:read; CLASS_COORDINATOR/EXAMINER/STUDENT/PARENT receive none of this.",
    params(PedagogyStudentsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of students with notebook counts", body = Envelope<Vec<PedagogyStudent>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_pedagogy_students(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<PedagogyStudentsQuery>,
) -> Result<Json<Envelope<Vec<PedagogyStudent>>>, ApiError> {
    let (caller, center_id, roles) = require_pedagogy(
        &state,
        &headers,
        "pedagogy:read",
        &["SUPER_ADMIN", "ACADEMIC_MANAGER", "TEACHER", "TA"],
    )
    .await?;
    let oversight = notebook_reach(&roles) == NotebookReach::Oversight;
    let pattern = like_pattern(query.q.as_deref());
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    // $1 center, $2 caller, $3 oversight, $4 may-teach,
    // $5 may-assist, $6 search pattern.
    let base = "FROM users u \
         WHERE u.center_id = $1::uuid AND u.status = 'active' \
           AND EXISTS (SELECT 1 FROM user_roles ur \
                       JOIN roles r ON r.id = ur.role_id \
                           AND r.code = 'STUDENT' \
                       WHERE ur.user_id = u.id) \
           AND ($3 OR EXISTS ( \
               SELECT 1 FROM enrollments e \
               JOIN classes c ON c.id = e.class_id \
               WHERE e.center_id = $1::uuid AND e.student_id = u.id \
                 AND e.status = 'active' AND e.deleted_at IS NULL \
                 AND c.deleted_at IS NULL \
                 AND (($4 AND c.teacher_id = $2::uuid) \
                   OR ($5 AND c.assistant_id = $2::uuid)))) \
           AND ($6::text IS NULL OR u.full_name ILIKE $6 ESCAPE '\\' \
                OR u.email ILIKE $6 ESCAPE '\\')";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*)::bigint {base}"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(oversight)
    .bind(responsible_for_class(&roles, ClassAssignment::Teacher))
    .bind(responsible_for_class(&roles, ClassAssignment::Assistant))
    .bind(&pattern)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT u.id::text AS student_id, u.full_name AS student_name, \
             u.email AS student_email, \
             (SELECT count(*)::bigint FROM pedagogy_notes n \
              WHERE n.center_id = $1::uuid AND n.student_id = u.id \
                AND n.deleted_at IS NULL) AS note_count, \
             (SELECT count(*)::bigint FROM pedagogy_notes n \
              WHERE n.center_id = $1::uuid AND n.student_id = u.id \
                AND n.deleted_at IS NULL \
                AND n.attention_level IN ('watch', 'urgent')) \
                 AS attention_note_count, \
             (SELECT max(n.created_at)::text FROM pedagogy_notes n \
              WHERE n.center_id = $1::uuid AND n.student_id = u.id \
                AND n.deleted_at IS NULL) AS last_note_at, \
             COALESCE((SELECT array_agg(DISTINCT c.code) \
                       FROM enrollments e \
                       JOIN classes c ON c.id = e.class_id \
                       WHERE e.center_id = $1::uuid \
                         AND e.student_id = u.id \
                         AND e.status = 'active' \
                         AND e.deleted_at IS NULL \
                         AND c.deleted_at IS NULL \
                         AND (($4 AND c.teacher_id = $2::uuid) \
                           OR ($5 AND c.assistant_id = $2::uuid))), \
                      ARRAY[]::text[]) AS responsible_class_codes \
         {base} \
         ORDER BY u.full_name, u.id \
         LIMIT $7 OFFSET $8"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(oversight)
    .bind(responsible_for_class(&roles, ClassAssignment::Teacher))
    .bind(responsible_for_class(&roles, ClassAssignment::Assistant))
    .bind(&pattern)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        let mut codes: Vec<String> = row.try_get("responsible_class_codes")?;
        codes.sort();
        items.push(PedagogyStudent {
            student_id: row.try_get("student_id")?,
            student_name: row.try_get("student_name")?,
            student_email: row.try_get("student_email")?,
            note_count: row.try_get("note_count")?,
            attention_note_count: row.try_get("attention_note_count")?,
            last_note_at: row.try_get("last_note_at")?,
            responsible_class_codes: codes,
        });
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `GET /api/v1/teacher/pedagogy/students/{studentId}/notes`
/// — one student's notebook.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/pedagogy/students/{studentId}/notes",
    tag = "teacher",
    description = "One student's internal pedagogy notes (FR-PEDAGOGY-01), pinned first then newest, paginated page/perPage (default 20, max 100), optional category/attentionLevel filters. Only teaching staff responsible for the student (teaching/assisting a class with an active enrollment) and read-only SUPER_ADMIN/ACADEMIC_MANAGER oversight may read; anyone else, including another teacher, answers 404 STUDENT_NOT_FOUND like a missing student. Requires permission pedagogy:read.",
    params(("studentId" = String, Path, description = "Student user id"), PedagogyNotesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of pedagogy notes", body = Envelope<Vec<PedagogyNote>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_pedagogy_notes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(student_id): Path<String>,
    Query(query): Query<PedagogyNotesQuery>,
) -> Result<Json<Envelope<Vec<PedagogyNote>>>, ApiError> {
    let (caller, center_id, roles) = require_pedagogy(
        &state,
        &headers,
        "pedagogy:read",
        &["SUPER_ADMIN", "ACADEMIC_MANAGER", "TEACHER", "TA"],
    )
    .await?;
    let student_id = student_id.trim();
    student_access(&state, &center_id, student_id, &caller, &roles).await?;
    let category = match query.category.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) if NOTE_CATEGORIES.contains(&value) => Some(value.to_string()),
        Some(_) => {
            return Err(ApiError::validation(
                "category must be one of progress, habit, difficulty, behavior, other.",
            ))
        }
    };
    let attention_level = match query.attention_level.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) if ATTENTION_LEVELS.contains(&value) => Some(value.to_string()),
        Some(_) => {
            return Err(ApiError::validation(
                "attentionLevel must be one of normal, watch, urgent.",
            ))
        }
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let base = "FROM pedagogy_notes n \
         WHERE n.center_id = $1::uuid AND n.student_id = $2::uuid \
           AND n.deleted_at IS NULL \
           AND ($3::text IS NULL OR n.category = $3) \
           AND ($4::text IS NULL OR n.attention_level = $4)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*)::bigint {base}"
    )))
    .bind(&center_id)
    .bind(student_id)
    .bind(&category)
    .bind(&attention_level)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {NOTE_COLUMNS} {NOTE_JOINS} \
         WHERE n.center_id = $1::uuid AND n.student_id = $2::uuid \
           AND n.deleted_at IS NULL \
           AND ($3::text IS NULL OR n.category = $3) \
           AND ($4::text IS NULL OR n.attention_level = $4) \
         ORDER BY n.pinned DESC, n.created_at DESC, n.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(student_id)
    .bind(&category)
    .bind(&attention_level)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let items = rows
        .iter()
        .map(|row| row_to_note(row, caller.user_id()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `POST /api/v1/teacher/pedagogy/students/{studentId}/notes`
/// — add a note to one student's notebook.
#[utoipa::path(
    post,
    path = "/api/v1/teacher/pedagogy/students/{studentId}/notes",
    tag = "teacher",
    description = "Add an internal pedagogy note about a student the caller is responsible for (FR-PEDAGOGY-01): category progress/habit/difficulty/behavior/other (default progress), attentionLevel normal/watch/urgent (default normal), optional title up to 200 characters, content 1-5000 characters, pinned flag, and optional classId context (a class the author teaches/assists with the student actively enrolled, else 404 CLASS_NOT_FOUND). Oversight managers are read-only and answer PERMISSION_DENIED; staff not responsible for the student answer 404 STUDENT_NOT_FOUND. Requires permission pedagogy:write (TEACHER/TA).",
    params(("studentId" = String, Path, description = "Student user id")),
    request_body = PedagogyNoteRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Created pedagogy note", body = Envelope<PedagogyNote>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_pedagogy_note(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(student_id): Path<String>,
    Json(body): Json<PedagogyNoteRequest>,
) -> Result<Json<Envelope<PedagogyNote>>, ApiError> {
    let (caller, center_id, roles) =
        require_pedagogy(&state, &headers, "pedagogy:write", &STAFF_ROLES).await?;
    let student_id = student_id.trim();
    student_access(&state, &center_id, student_id, &caller, &roles).await?;
    let validated = validate_note(&body)?;
    if let Some(class_id) = &validated.class_id {
        validate_note_class(&state, &center_id, student_id, class_id, &caller, &roles).await?;
    }
    let mut tx = state.pool.begin().await?;
    let note_id: String = sqlx::query_scalar(
        "INSERT INTO pedagogy_notes ( \
             center_id, student_id, author_id, class_id, category, \
             attention_level, title, content, pinned, \
             created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, \
                 $7, $8, $9, $3::uuid, $3::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(student_id)
    .bind(caller.user_id())
    .bind(&validated.class_id)
    .bind(&validated.category)
    .bind(&validated.attention_level)
    .bind(&validated.title)
    .bind(&validated.content)
    .bind(validated.pinned)
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "pedagogy_note.created",
        "pedagogy_note",
        &note_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_note(&state, &center_id, &note_id, caller.user_id()).await?,
    ))
}

/// `PUT /api/v1/teacher/pedagogy/notes/{id}` — replace one of
/// the caller's own notes.
#[utoipa::path(
    put,
    path = "/api/v1/teacher/pedagogy/notes/{id}",
    tag = "teacher",
    description = "Replace one of the caller's own pedagogy notes (FR-PEDAGOGY-01), same body and validation as creation. Only the author may edit, and only while still responsible for the student; another author's note, a note about a student the caller no longer teaches/assists, and a missing note all answer 404 PEDAGOGY_NOTE_NOT_FOUND. Requires permission pedagogy:write (TEACHER/TA); oversight managers never edit.",
    params(("id" = String, Path, description = "Pedagogy note id")),
    request_body = PedagogyNoteRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated pedagogy note", body = Envelope<PedagogyNote>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_pedagogy_note(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(note_id): Path<String>,
    Json(body): Json<PedagogyNoteRequest>,
) -> Result<Json<Envelope<PedagogyNote>>, ApiError> {
    let (caller, center_id, roles) =
        require_pedagogy(&state, &headers, "pedagogy:write", &STAFF_ROLES).await?;
    let note_id = note_id.trim();
    let current = load_modifiable_note(&state, &center_id, note_id, &caller, &roles).await?;
    let validated = validate_note(&body)?;
    if let Some(class_id) = &validated.class_id {
        validate_note_class(
            &state,
            &center_id,
            &current.student_id,
            class_id,
            &caller,
            &roles,
        )
        .await?;
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE pedagogy_notes \
         SET class_id = $3::uuid, category = $4, attention_level = $5, \
             title = $6, content = $7, pinned = $8, \
             updated_at = now(), updated_by = $9::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND author_id = $9::uuid AND deleted_at IS NULL",
    )
    .bind(note_id)
    .bind(&center_id)
    .bind(&validated.class_id)
    .bind(&validated.category)
    .bind(&validated.attention_level)
    .bind(&validated.title)
    .bind(&validated.content)
    .bind(validated.pinned)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "pedagogy_note.updated",
        "pedagogy_note",
        note_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_note(&state, &center_id, note_id, caller.user_id()).await?,
    ))
}

/// `DELETE /api/v1/teacher/pedagogy/notes/{id}` — soft-delete
/// one of the caller's own notes.
#[utoipa::path(
    delete,
    path = "/api/v1/teacher/pedagogy/notes/{id}",
    tag = "teacher",
    description = "Soft-delete one of the caller's own pedagogy notes (FR-PEDAGOGY-01). Only the author may delete, and only while still responsible for the student; anything else answers 404 PEDAGOGY_NOTE_NOT_FOUND. Requires permission pedagogy:write (TEACHER/TA).",
    params(("id" = String, Path, description = "Pedagogy note id")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_pedagogy_note(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(note_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let (caller, center_id, roles) =
        require_pedagogy(&state, &headers, "pedagogy:write", &STAFF_ROLES).await?;
    let note_id = note_id.trim();
    load_modifiable_note(&state, &center_id, note_id, &caller, &roles).await?;
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE pedagogy_notes \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND author_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(note_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "pedagogy_note.deleted",
        "pedagogy_note",
        note_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------
// Exercise template bank endpoints
// ---------------------------------------------------------------------

const TEMPLATE_COLUMNS: &str = "id::text AS id, title, description, starter_code, \
     test_cases, category, max_score::float8 AS max_score, \
     weight::float8 AS weight, allow_late, \
     clone_count::bigint AS clone_count, \
     last_cloned_at::text AS last_cloned_at, \
     created_at::text AS created_at, updated_at::text AS updated_at";

fn row_to_template(row: &sqlx::postgres::PgRow) -> Result<ExerciseTemplate, ApiError> {
    Ok(ExerciseTemplate {
        id: row.try_get("id")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        starter_code: row.try_get("starter_code")?,
        test_cases: row.try_get("test_cases")?,
        category: row.try_get("category")?,
        max_score: row.try_get("max_score")?,
        weight: row.try_get("weight")?,
        allow_late: row.try_get("allow_late")?,
        clone_count: row.try_get("clone_count")?,
        last_cloned_at: row.try_get("last_cloned_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Loads one live template owned by the caller; another
/// owner's template answers the same not-found as a missing
/// one, the bank is personal.
async fn load_own_template(
    state: &AppState,
    center_id: &str,
    owner_id: &str,
    template_id: &str,
) -> Result<ExerciseTemplate, ApiError> {
    if uuid::Uuid::parse_str(template_id).is_err() {
        return Err(template_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {TEMPLATE_COLUMNS} FROM exercise_templates \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND owner_id = $3::uuid AND deleted_at IS NULL"
    )))
    .bind(template_id)
    .bind(center_id)
    .bind(owner_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => row_to_template(&row),
        None => Err(template_not_found()),
    }
}

/// Maps the owner-title partial unique index violation to the
/// friendly conflict; other database errors pass through.
fn map_template_write_error(error: sqlx::Error) -> ApiError {
    match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            template_title_taken()
        }
        _ => ApiError::from(error),
    }
}

/// `GET /api/v1/teacher/exercise-templates` — the caller's
/// own template bank.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/exercise-templates",
    tag = "teacher",
    description = "The caller's personal exercise template bank (FR-ASG-BANK-01), most recently updated first, paginated page/perPage (default 20, max 100), optional q title/description/category fragment and exact category filter. Only the owner's templates are ever listed. Requires permission exercise-template:read (TEACHER/TA).",
    params(ExerciseTemplatesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of own exercise templates", body = Envelope<Vec<ExerciseTemplate>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_exercise_templates(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ExerciseTemplatesQuery>,
) -> Result<Json<Envelope<Vec<ExerciseTemplate>>>, ApiError> {
    let (caller, center_id, _roles) =
        require_pedagogy(&state, &headers, "exercise-template:read", &STAFF_ROLES).await?;
    let pattern = like_pattern(query.q.as_deref());
    let category = clean_optional(
        query.category.as_deref(),
        MAX_TEMPLATE_CATEGORY_CHARS,
        "category must be at most 80 characters.",
    )?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let base = "FROM exercise_templates \
         WHERE center_id = $1::uuid AND owner_id = $2::uuid \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR title ILIKE $3 ESCAPE '\\' \
                OR description ILIKE $3 ESCAPE '\\' \
                OR category ILIKE $3 ESCAPE '\\') \
           AND ($4::text IS NULL OR category = $4)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*)::bigint {base}"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&pattern)
    .bind(&category)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {TEMPLATE_COLUMNS} {base} \
         ORDER BY updated_at DESC, id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&pattern)
    .bind(&category)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let items = rows
        .iter()
        .map(row_to_template)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `POST /api/v1/teacher/exercise-templates` — add a template
/// to the caller's bank.
#[utoipa::path(
    post,
    path = "/api/v1/teacher/exercise-templates",
    tag = "teacher",
    description = "Add an exercise template to the caller's personal bank (FR-ASG-BANK-01): title 1-200 characters (unique among the owner's live templates case-insensitively, else 409 EXERCISE_TEMPLATE_TITLE_TAKEN), optional description up to 5000, starterCode/testCases up to 20000 each, category up to 80, maxScore greater than 0 and at most 1000 (default 10), weight greater than 0 and at most 100 (default 1), allowLate default true. Requires permission exercise-template:write (TEACHER/TA).",
    request_body = ExerciseTemplateRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Created exercise template", body = Envelope<ExerciseTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_exercise_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ExerciseTemplateRequest>,
) -> Result<Json<Envelope<ExerciseTemplate>>, ApiError> {
    let (caller, center_id, _roles) =
        require_pedagogy(&state, &headers, "exercise-template:write", &STAFF_ROLES).await?;
    let validated = validate_template(&body)?;
    let mut tx = state.pool.begin().await?;
    let template_id: String = sqlx::query_scalar(
        "INSERT INTO exercise_templates ( \
             center_id, owner_id, title, description, starter_code, \
             test_cases, category, max_score, weight, allow_late, \
             created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, \
                 $8::numeric, $9::numeric, $10, $2::uuid, $2::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&validated.title)
    .bind(&validated.description)
    .bind(&validated.starter_code)
    .bind(&validated.test_cases)
    .bind(&validated.category)
    .bind(validated.max_score)
    .bind(validated.weight)
    .bind(validated.allow_late)
    .fetch_one(&mut *tx)
    .await
    .map_err(map_template_write_error)?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "exercise_template.created",
        "exercise_template",
        &template_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_own_template(&state, &center_id, caller.user_id(), &template_id).await?,
    ))
}

/// `GET /api/v1/teacher/exercise-templates/{id}` — one of the
/// caller's own templates.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/exercise-templates/{id}",
    tag = "teacher",
    description = "One of the caller's own exercise templates (FR-ASG-BANK-01). Another owner's template answers 404 EXERCISE_TEMPLATE_NOT_FOUND like a missing one. Requires permission exercise-template:read (TEACHER/TA).",
    params(("id" = String, Path, description = "Exercise template id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Own exercise template", body = Envelope<ExerciseTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_exercise_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<Json<Envelope<ExerciseTemplate>>, ApiError> {
    let (caller, center_id, _roles) =
        require_pedagogy(&state, &headers, "exercise-template:read", &STAFF_ROLES).await?;
    Ok(Envelope::ok(
        load_own_template(&state, &center_id, caller.user_id(), template_id.trim()).await?,
    ))
}

/// `PUT /api/v1/teacher/exercise-templates/{id}` — replace
/// one of the caller's own templates.
#[utoipa::path(
    put,
    path = "/api/v1/teacher/exercise-templates/{id}",
    tag = "teacher",
    description = "Replace one of the caller's own exercise templates (FR-ASG-BANK-01), same body and validation as creation; renaming onto another live template's title answers 409 EXERCISE_TEMPLATE_TITLE_TAKEN, another owner's template 404 EXERCISE_TEMPLATE_NOT_FOUND. Already-cloned assignments keep their copied fields and are not changed. Requires permission exercise-template:write (TEACHER/TA).",
    params(("id" = String, Path, description = "Exercise template id")),
    request_body = ExerciseTemplateRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated exercise template", body = Envelope<ExerciseTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_exercise_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    Json(body): Json<ExerciseTemplateRequest>,
) -> Result<Json<Envelope<ExerciseTemplate>>, ApiError> {
    let (caller, center_id, _roles) =
        require_pedagogy(&state, &headers, "exercise-template:write", &STAFF_ROLES).await?;
    let template_id = template_id.trim();
    load_own_template(&state, &center_id, caller.user_id(), template_id).await?;
    let validated = validate_template(&body)?;
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE exercise_templates \
         SET title = $4, description = $5, starter_code = $6, \
             test_cases = $7, category = $8, max_score = $9::numeric, \
             weight = $10::numeric, allow_late = $11, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND owner_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(template_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&validated.title)
    .bind(&validated.description)
    .bind(&validated.starter_code)
    .bind(&validated.test_cases)
    .bind(&validated.category)
    .bind(validated.max_score)
    .bind(validated.weight)
    .bind(validated.allow_late)
    .execute(&mut *tx)
    .await
    .map_err(map_template_write_error)?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "exercise_template.updated",
        "exercise_template",
        template_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_own_template(&state, &center_id, caller.user_id(), template_id).await?,
    ))
}

/// `DELETE /api/v1/teacher/exercise-templates/{id}` —
/// soft-delete one of the caller's own templates.
#[utoipa::path(
    delete,
    path = "/api/v1/teacher/exercise-templates/{id}",
    tag = "teacher",
    description = "Soft-delete one of the caller's own exercise templates (FR-ASG-BANK-01); its title becomes reusable and already-cloned assignments stay untouched. Another owner's template answers 404 EXERCISE_TEMPLATE_NOT_FOUND. Requires permission exercise-template:write (TEACHER/TA).",
    params(("id" = String, Path, description = "Exercise template id")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_exercise_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let (caller, center_id, _roles) =
        require_pedagogy(&state, &headers, "exercise-template:write", &STAFF_ROLES).await?;
    let template_id = template_id.trim();
    load_own_template(&state, &center_id, caller.user_id(), template_id).await?;
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE exercise_templates \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND owner_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(template_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "exercise_template.deleted",
        "exercise_template",
        template_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/teacher/exercise-templates/{id}/clone` —
/// clone a template into a class as a real assignment.
#[utoipa::path(
    post,
    path = "/api/v1/teacher/exercise-templates/{id}/clone",
    tag = "teacher",
    description = "Clone one of the caller's own exercise templates into a class they teach as a real assignment (FR-ASG-BANK-01 one-click reuse): copies title (optional override), description, maxScore, weight and allowLate, with dueAt and status chosen here (draft by default so students see it only after the teacher publishes). Starter code and test cases stay in the bank -- assignments have no columns for them yet and test cases must not leak to students. The clone records sourceTemplateId and bumps the template cloneCount. A class the caller does not teach answers 404 CLASS_NOT_FOUND, a cancelled class 422 INVALID_STATE_TRANSITION, another owner's template 404 EXERCISE_TEMPLATE_NOT_FOUND. Requires permission exercise-template:clone (TEACHER only, mirroring assignments:create).",
    params(("id" = String, Path, description = "Exercise template id")),
    request_body = CloneExerciseTemplateRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Cloned assignment", body = Envelope<ClonedAssignment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn clone_exercise_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    Json(body): Json<CloneExerciseTemplateRequest>,
) -> Result<Json<Envelope<ClonedAssignment>>, ApiError> {
    let (caller, center_id, _roles) =
        require_pedagogy(&state, &headers, "exercise-template:clone", &["TEACHER"]).await?;
    let template_id = template_id.trim();
    let template = load_own_template(&state, &center_id, caller.user_id(), template_id).await?;
    let validated = validate_clone(&body)?;
    // The target class must be live in the center and taught
    // by the caller; assisting is not enough because
    // assignments:create excludes TA.
    let class_row = sqlx::query(
        "SELECT code, name, status FROM classes \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND teacher_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(&validated.class_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    let Some(class_row) = class_row else {
        return Err(class_not_found());
    };
    let class_code: String = class_row.try_get("code")?;
    let class_name: String = class_row.try_get("name")?;
    if class_row.try_get::<String, _>("status")? == "cancelled" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Class was cancelled.",
        ));
    }
    let title = validated.title.unwrap_or_else(|| template.title.clone());
    let mut tx = state.pool.begin().await?;
    // Lock the template row so concurrent clones serialize
    // the clone counter, and re-check it is still the
    // caller's live template inside the transaction.
    let locked: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM exercise_templates \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND owner_id = $3::uuid AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(template_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    if locked.is_none() {
        return Err(template_not_found());
    }
    let assignment_id: String = sqlx::query_scalar(
        "INSERT INTO assignments ( \
             center_id, class_id, title, description, status, \
             max_score, weight, due_at, allow_late, \
             source_template_id, created_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::numeric, \
                 $7::numeric, $8::timestamptz, $9, $10::uuid, \
                 $11::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&validated.class_id)
    .bind(&title)
    .bind(&template.description)
    .bind(&validated.status)
    .bind(template.max_score)
    .bind(template.weight)
    .bind(&validated.due_at)
    .bind(template.allow_late)
    .bind(template_id)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    let clone_count: i64 = sqlx::query_scalar(
        "UPDATE exercise_templates \
         SET clone_count = clone_count + 1, last_cloned_at = now(), \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
         RETURNING clone_count::bigint",
    )
    .bind(template_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "exercise_template.cloned",
        "exercise_template",
        template_id,
    )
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
    Ok(Envelope::ok(ClonedAssignment {
        assignment_id,
        class_id: validated.class_id,
        class_code,
        class_name,
        title,
        status: validated.status,
        max_score: template.max_score,
        weight: template.weight,
        due_at: validated.due_at,
        allow_late: template.allow_late,
        source_template_id: template_id.to_string(),
        template_clone_count: clone_count,
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        can_modify_note, is_iso_timestamp, like_pattern, notebook_reach, responsible_for_class,
        validate_clone, validate_note, validate_template, ClassAssignment,
        CloneExerciseTemplateRequest, ExerciseTemplateRequest, NoteAuthorship, NotebookReach,
        PedagogyNoteRequest, StudentResponsibility,
    };

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(ToString::to_string).collect()
    }

    fn note_body(content: &str) -> PedagogyNoteRequest {
        PedagogyNoteRequest {
            class_id: None,
            category: None,
            attention_level: None,
            title: None,
            content: content.to_string(),
            pinned: None,
        }
    }

    fn template_body(title: &str) -> ExerciseTemplateRequest {
        ExerciseTemplateRequest {
            title: title.to_string(),
            description: None,
            starter_code: None,
            test_cases: None,
            category: None,
            max_score: None,
            weight: None,
            allow_late: None,
        }
    }

    #[test]
    fn notebook_reach_oversight_staff_and_others() {
        assert_eq!(
            notebook_reach(&roles(&["SUPER_ADMIN"])),
            NotebookReach::Oversight
        );
        assert_eq!(
            notebook_reach(&roles(&["ACADEMIC_MANAGER", "TEACHER"])),
            NotebookReach::Oversight,
            "oversight wins over staff"
        );
        assert_eq!(notebook_reach(&roles(&["TEACHER"])), NotebookReach::Staff);
        assert_eq!(notebook_reach(&roles(&["TA"])), NotebookReach::Staff);
        for code in ["CLASS_COORDINATOR", "EXAMINER", "STUDENT", "PARENT"] {
            assert_eq!(
                notebook_reach(&roles(&[code])),
                NotebookReach::None,
                "{code} gets no notebook"
            );
        }
    }

    #[test]
    fn responsibility_needs_matching_role_and_assignment() {
        assert!(responsible_for_class(
            &roles(&["TEACHER"]),
            ClassAssignment::Teacher
        ));
        assert!(responsible_for_class(
            &roles(&["TA"]),
            ClassAssignment::Assistant
        ));
        assert!(
            !responsible_for_class(&roles(&["TEACHER"]), ClassAssignment::Assistant),
            "teacher role does not count an assistant assignment"
        );
        assert!(
            !responsible_for_class(&roles(&["TA"]), ClassAssignment::Teacher),
            "TA role does not count a teacher assignment"
        );
        assert!(
            responsible_for_class(&roles(&["TEACHER", "TA"]), ClassAssignment::Assistant),
            "both roles count either assignment"
        );
    }

    #[test]
    fn only_author_still_responsible_staff_modifies_a_note() {
        assert!(can_modify_note(
            &roles(&["TEACHER"]),
            NoteAuthorship::Author,
            StudentResponsibility::Responsible
        ));
        assert!(can_modify_note(
            &roles(&["TA"]),
            NoteAuthorship::Author,
            StudentResponsibility::Responsible
        ));
        assert!(
            !can_modify_note(
                &roles(&["TEACHER"]),
                NoteAuthorship::Other,
                StudentResponsibility::Responsible
            ),
            "another author's note is read-only"
        );
        assert!(
            !can_modify_note(
                &roles(&["TEACHER"]),
                NoteAuthorship::Author,
                StudentResponsibility::NotResponsible
            ),
            "no longer responsible loses edit"
        );
        assert!(
            !can_modify_note(
                &roles(&["ACADEMIC_MANAGER"]),
                NoteAuthorship::Author,
                StudentResponsibility::Responsible
            ),
            "oversight never writes"
        );
    }

    #[test]
    fn validate_note_defaults_trims_and_rejects_bad_shape() {
        let mut body = note_body("  Cần kèm thêm phần vòng lặp.  ");
        body.title = Some("  Quan sát tuần 3  ".to_string());
        body.pinned = Some(true);
        let note = validate_note(&body).expect("valid note");
        assert_eq!(note.category, "progress");
        assert_eq!(note.attention_level, "normal");
        assert_eq!(note.title.as_deref(), Some("Quan sát tuần 3"));
        assert_eq!(note.content, "Cần kèm thêm phần vòng lặp.");
        assert!(note.pinned);

        assert!(validate_note(&note_body("   ")).is_err(), "blank content");
        assert!(
            validate_note(&note_body(&"x".repeat(5001))).is_err(),
            "content over cap"
        );
        let mut bad_category = note_body("Nội dung");
        bad_category.category = Some("health".to_string());
        assert!(validate_note(&bad_category).is_err(), "unknown category");
        let mut bad_attention = note_body("Nội dung");
        bad_attention.attention_level = Some("critical".to_string());
        assert!(validate_note(&bad_attention).is_err(), "unknown level");
        let mut bad_class = note_body("Nội dung");
        bad_class.class_id = Some("not-a-uuid".to_string());
        assert!(validate_note(&bad_class).is_err(), "class id shape");
    }

    #[test]
    fn validate_template_defaults_and_score_rules() {
        let template = validate_template(&template_body("  Bài vòng lặp  ")).expect("valid");
        assert_eq!(template.title, "Bài vòng lặp");
        assert_eq!(template.max_score, 10.0);
        assert_eq!(template.weight, 1.0);
        assert!(template.allow_late);

        assert!(
            validate_template(&template_body(" ")).is_err(),
            "blank title"
        );
        let mut bad_score = template_body("Bài");
        bad_score.max_score = Some(0.0);
        assert!(validate_template(&bad_score).is_err(), "zero max score");
        let mut tiny_score = template_body("Bài");
        tiny_score.max_score = Some(0.001);
        assert!(
            validate_template(&tiny_score).is_err(),
            "rounds to zero score"
        );
        let mut bad_weight = template_body("Bài");
        bad_weight.weight = Some(101.0);
        assert!(validate_template(&bad_weight).is_err(), "weight over cap");
        let mut long_code = template_body("Bài");
        long_code.starter_code = Some("x".repeat(20001));
        assert!(validate_template(&long_code).is_err(), "starter code cap");
    }

    #[test]
    fn validate_clone_defaults_to_draft_and_checks_deadline() {
        let class_id = "00000000-0000-4000-8000-000000000001";
        let clone = validate_clone(&CloneExerciseTemplateRequest {
            class_id: class_id.to_string(),
            due_at: None,
            status: None,
            title: None,
        })
        .expect("valid clone");
        assert_eq!(clone.status, "draft", "clone defaults to draft");

        let published = validate_clone(&CloneExerciseTemplateRequest {
            class_id: class_id.to_string(),
            due_at: Some("2026-12-20T23:59:00+07:00".to_string()),
            status: Some("published".to_string()),
            title: Some("  Bài tập tuần 5  ".to_string()),
        })
        .expect("published clone");
        assert_eq!(published.status, "published");
        assert_eq!(published.title.as_deref(), Some("Bài tập tuần 5"));

        for body in [
            CloneExerciseTemplateRequest {
                class_id: "nope".to_string(),
                due_at: None,
                status: None,
                title: None,
            },
            CloneExerciseTemplateRequest {
                class_id: class_id.to_string(),
                due_at: Some("20/12/2026".to_string()),
                status: None,
                title: None,
            },
            CloneExerciseTemplateRequest {
                class_id: class_id.to_string(),
                due_at: None,
                status: Some("archived".to_string()),
                title: None,
            },
        ] {
            assert!(validate_clone(&body).is_err(), "invalid clone shape");
        }
    }

    #[test]
    fn iso_timestamp_and_like_pattern_shapes() {
        for raw in [
            "2026-12-20T23:59:00+07:00",
            "2026-12-20T16:59:00Z",
            "2026-12-20T23:59+07:00",
        ] {
            assert!(is_iso_timestamp(raw), "{raw} accepted");
        }
        for raw in ["2026-12-20 23:59:00+07:00", "2026-13-20T23:59:00Z", ""] {
            assert!(!is_iso_timestamp(raw), "{raw} refused");
        }
        assert_eq!(like_pattern(None), None);
        assert_eq!(like_pattern(Some("  ")), None);
        assert_eq!(like_pattern(Some("a%b_c")).as_deref(), Some("%a\\%b\\_c%"));
    }
}
