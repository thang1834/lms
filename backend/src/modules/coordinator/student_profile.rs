//! HTTP handlers for the student profile 360 (phase 5,
//! feature 39, issue #23): one staff screen per student,
//! computed on read from the data the center already keeps
//! -- identity and guardian links, enrollment history
//! (active, deferred, completed and withdrawn), attendance
//! counts with the attended rate, assignment submission and
//! grading summary, tuition invoice totals with outstanding
//! and overdue debt, care-log summary with the next
//! follow-up, issued certificates, and the staff annotations
//! of migration `0080_student_profile_360` (goal, support,
//! risk, achievement or general, optionally pinned,
//! archived instead of deleted). The list endpoint returns
//! the same headline numbers per student, paginated, so the
//! web page can search and open a profile in one flow.
//! Nothing is snapshotted: every number reconciles with its
//! source table.
//!
//! Boundary: read model plus annotations only. This slice
//! does not edit enrollments, attendance, grades, invoices
//! or care logs (their own endpoints keep that), sends no
//! notification, and exposes no student/parent self view --
//! the profile mixes staff-only notes with tuition debt, so
//! `STUDENT` and `PARENT` are not granted in this slice.
//! Guardian rows carry name and relationship only, never the
//! guardian's email.
//!
//! Assumptions pending the owner's word: the five note
//! categories, pinning, archive/reactivate instead of
//! delete, the risk-flag thresholds below (attendance rate
//! under 70% once at least 5 sessions are marked, any
//! outstanding or overdue tuition, an overdue care
//! follow-up from the latest care log, no active
//! enrollment), the attended rate counting `present` plus
//! `late` over every marked session (excused absences stay
//! in the denominator, as in the analytics KPI slice), the
//! assignment average over graded submissions only, void
//! invoices excluded from every tuition number, and the
//! role grants below.
//!
//! RBAC: `student-profile:read` (list, detail) goes to
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR` over the whole center plus `TEACHER`
//! and `TA` narrowed in the query to students actively
//! enrolled in a class they teach or assist;
//! `student-profile:annotate` (create, update notes) goes
//! to the same set without `TA`, with the same narrowing
//! for `TEACHER`. Every handler additionally requires a
//! matrix role plus a center scope, so a custom role holding
//! the permission alone and a platform-level account reach
//! nothing; every query is locked to the caller's
//! `center_id`. A student outside that scope -- missing,
//! other-center, without the `STUDENT` role, or not in a
//! class of a narrowed caller -- answers
//! `STUDENT_NOT_FOUND`; a note outside the student answers
//! `STUDENT_PROFILE_NOTE_NOT_FOUND`. Audit rows carry
//! category, pinned flag and status only -- never the note
//! text.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Staff annotation categories, in display order.
const NOTE_CATEGORIES: [&str; 5] = ["goal", "support", "risk", "achievement", "general"];
/// Annotation lifecycle statuses.
const NOTE_STATUSES: [&str; 2] = ["active", "archived"];
/// Roles that see every student of the center.
const WHOLE_CENTER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may read a profile (narrowed for TEACHER/TA).
const READER_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
];
/// Roles that may annotate a profile (narrowed for TEACHER).
const ANNOTATOR_ROLES: [&str; 4] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
];
/// Attendance risk flag: rate below this percent once at
/// least `LOW_ATTENDANCE_MIN_MARKED` sessions are marked.
const LOW_ATTENDANCE_RATE_PERCENT: i64 = 70;
const LOW_ATTENDANCE_MIN_MARKED: i64 = 5;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One student row of the profile list, with the headline
/// numbers of the 360 view.
#[derive(Serialize, ToSchema, Clone, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StudentProfileSummary {
    pub student_id: String,
    pub full_name: String,
    pub email: String,
    /// Account status (`active` unless deactivated).
    pub status: String,
    pub active_enrollment_count: i64,
    /// `(present + late) / marked` as a whole percent, or
    /// `null` when no session is marked yet.
    pub attendance_rate_percent: Option<i64>,
    /// Non-void invoice total minus paid amount, in VND.
    pub outstanding_amount_vnd: i64,
    pub overdue_invoice_count: i64,
    pub pinned_note_count: i64,
    /// Computed flags: `low_attendance`,
    /// `outstanding_tuition`, `overdue_tuition`,
    /// `care_follow_up_overdue`, `no_active_enrollment`.
    pub risk_flags: Vec<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListStudentProfilesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Case-insensitive search over full name and email.
    pub q: Option<String>,
    /// Optional account-status filter.
    pub status: Option<String>,
}

/// One linked guardian (name and relationship only).
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProfileGuardian {
    pub parent_user_id: String,
    pub full_name: String,
    /// `father`, `mother`, `guardian` or `other`.
    pub relationship: String,
}

/// One enrollment of the student, history included.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProfileEnrollment {
    pub enrollment_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub course_code: String,
    pub course_name: String,
    /// `active`, `deferred`, `completed` or `withdrawn`.
    pub status: String,
    pub enrolled_at: String,
    pub withdrawn_at: Option<String>,
}

/// Attendance counts over every marked session.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProfileAttendance {
    pub present: i64,
    pub absent: i64,
    pub excused: i64,
    pub late: i64,
    pub marked: i64,
    /// `(present + late) / marked` whole percent, `null`
    /// when nothing is marked yet.
    pub rate_percent: Option<i64>,
}

/// Assignment submission and grading summary.
#[derive(Serialize, ToSchema, Clone, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProfileAssignments {
    pub submitted_count: i64,
    pub graded_count: i64,
    pub late_count: i64,
    /// Mean score of graded submissions (two decimals),
    /// `null` when nothing is graded yet.
    pub average_score: Option<f64>,
}

/// Tuition totals over non-void invoices.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProfileTuition {
    pub invoice_count: i64,
    pub total_amount_vnd: i64,
    pub paid_amount_vnd: i64,
    pub outstanding_amount_vnd: i64,
    pub overdue_invoice_count: i64,
    /// Earliest due date still unpaid, `null` when settled.
    pub next_due_date: Option<String>,
}

/// Care-log summary from the latest log.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProfileCare {
    pub log_count: i64,
    pub last_log_at: Option<String>,
    pub next_follow_up_at: Option<String>,
    pub follow_up_overdue: bool,
}

/// One certificate of the student.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProfileCertificate {
    pub certificate_code: String,
    /// `issued` or `revoked`.
    pub status: String,
    pub grade_classification: Option<String>,
    pub issued_at: String,
}

/// One staff annotation on the profile.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StudentProfileNote {
    pub id: String,
    pub student_id: String,
    /// `goal`, `support`, `risk`, `achievement` or
    /// `general`.
    pub category: String,
    pub note: String,
    pub pinned: bool,
    /// `active` or `archived`.
    pub status: String,
    pub archived_at: Option<String>,
    pub created_by: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// The full 360 profile of one student.
#[derive(Serialize, ToSchema, Clone, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StudentProfile360 {
    pub student_id: String,
    pub full_name: String,
    pub email: String,
    pub status: String,
    pub created_at: String,
    pub guardians: Vec<ProfileGuardian>,
    pub enrollments: Vec<ProfileEnrollment>,
    pub attendance: ProfileAttendance,
    pub assignments: ProfileAssignments,
    pub tuition: ProfileTuition,
    pub care: ProfileCare,
    pub certificates: Vec<ProfileCertificate>,
    /// Active staff notes, pinned first, newest first.
    pub notes: Vec<StudentProfileNote>,
    pub active_note_count: i64,
    pub risk_flags: Vec<String>,
}

/// Create one staff annotation on a student profile.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateStudentProfileNoteRequest {
    /// One of `goal`, `support`, `risk`, `achievement`,
    /// `general`.
    pub category: String,
    /// Note text, 1-2000 characters; staff-only.
    pub note: String,
    /// Pin the note to the top of the profile.
    pub pinned: Option<bool>,
}

/// Update one staff annotation; at least one field is
/// required. `status` archives or reactivates the note.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStudentProfileNoteRequest {
    pub category: Option<String>,
    pub note: Option<String>,
    pub pinned: Option<bool>,
    /// `active` or `archived`.
    pub status: Option<String>,
}

// ---------------------------------------------------------------------
// Validation and risk flags (pure, unit-tested)
// ---------------------------------------------------------------------

fn validate_choice(message: &'static str, raw: &str, allowed: &[&str]) -> Result<String, ApiError> {
    let value = raw.trim();
    if allowed.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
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
    raw: Option<&str>,
    max_chars: usize,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => validate_required_text(message, value, max_chars).map(Some),
    }
}

struct ValidatedNoteCreate {
    category: String,
    note: String,
    pinned: bool,
}

fn validate_note_create(
    request: &CreateStudentProfileNoteRequest,
) -> Result<ValidatedNoteCreate, ApiError> {
    Ok(ValidatedNoteCreate {
        category: validate_choice(
            "category must be one of goal, support, risk, achievement, general.",
            &request.category,
            &NOTE_CATEGORIES,
        )?,
        note: validate_required_text("note must be 1-2000 characters.", &request.note, 2000)?,
        pinned: request.pinned.unwrap_or(false),
    })
}

struct ValidatedNoteUpdate {
    category: Option<String>,
    note: Option<String>,
    pinned: Option<bool>,
    status: Option<String>,
}

fn validate_note_update(
    request: &UpdateStudentProfileNoteRequest,
) -> Result<ValidatedNoteUpdate, ApiError> {
    if request.category.is_none()
        && request.note.is_none()
        && request.pinned.is_none()
        && request.status.is_none()
    {
        return Err(ApiError::validation(
            "Provide at least one of category, note, pinned, status.",
        ));
    }
    Ok(ValidatedNoteUpdate {
        category: request
            .category
            .as_deref()
            .map(|value| {
                validate_choice(
                    "category must be one of goal, support, risk, achievement, general.",
                    value,
                    &NOTE_CATEGORIES,
                )
            })
            .transpose()?,
        note: request
            .note
            .as_deref()
            .map(|value| validate_required_text("note must be 1-2000 characters.", value, 2000))
            .transpose()?,
        pinned: request.pinned,
        status: request
            .status
            .as_deref()
            .map(|value| {
                validate_choice("status must be active or archived.", value, &NOTE_STATUSES)
            })
            .transpose()?,
    })
}

/// Whole-percent attended rate, `None` before any session
/// is marked. Excused absences stay in the denominator.
fn attendance_rate_percent(attended: i64, marked: i64) -> Option<i64> {
    if marked <= 0 {
        None
    } else {
        Some(attended * 100 / marked)
    }
}

/// Inputs of the headline risk flags, grouped so the list
/// and detail reads share one computation.
#[derive(Clone, Copy)]
struct RiskInputs<'a> {
    active_enrollment_count: i64,
    attendance: &'a ProfileAttendance,
    outstanding_amount_vnd: i64,
    overdue_invoice_count: i64,
    follow_up_overdue: bool,
}

/// Headline risk flags of one profile, in a stable order
/// for the web badges.
fn risk_flags(inputs: RiskInputs<'_>) -> Vec<String> {
    let mut flags = Vec::new();
    if inputs.attendance.marked >= LOW_ATTENDANCE_MIN_MARKED
        && inputs
            .attendance
            .rate_percent
            .is_some_and(|rate| rate < LOW_ATTENDANCE_RATE_PERCENT)
    {
        flags.push("low_attendance".to_string());
    }
    if inputs.outstanding_amount_vnd > 0 {
        flags.push("outstanding_tuition".to_string());
    }
    if inputs.overdue_invoice_count > 0 {
        flags.push("overdue_tuition".to_string());
    }
    if inputs.follow_up_overdue {
        flags.push("care_follow_up_overdue".to_string());
    }
    if inputs.active_enrollment_count == 0 {
        flags.push("no_active_enrollment".to_string());
    }
    flags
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
        "STUDENT_PROFILE_NOTE_NOT_FOUND",
        "Student profile note not found.",
    )
}

struct Caller {
    authorized: Authorized,
    center_id: String,
    whole_center: bool,
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing, and a
/// platform-level account has no center to scope to.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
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
    let allowed: &[&str] = if permission == "student-profile:annotate" {
        &ANNOTATOR_ROLES
    } else {
        &READER_ROLES
    };
    if !roles.iter().any(|role| allowed.contains(&role.as_str())) {
        return Err(permission_denied());
    }
    let whole_center = roles
        .iter()
        .any(|role| WHOLE_CENTER_ROLES.contains(&role.as_str()));
    Ok(Caller {
        authorized,
        center_id,
        whole_center,
    })
}

fn validate_uuid(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(student_not_found())
    }
}

/// Scope fragment for one student alias `u`: whole-center
/// callers see every student of the center; TEACHER/TA only
/// students actively enrolled in a class they teach or
/// assist. Binds: `$scope_whole` bool, `$scope_user` uuid --
/// callers place the fragment after their own parameters by
/// numbering, so this returns the fragment for explicit
/// parameter positions.
fn student_scope_fragment(whole_param: &str, user_param: &str) -> String {
    format!(
        "({whole_param} OR EXISTS ( \
            SELECT 1 FROM enrollments se \
            JOIN classes sc ON sc.id = se.class_id \
             AND sc.center_id = se.center_id \
            WHERE se.student_id = u.id \
              AND se.center_id = u.center_id \
              AND se.status = 'active' \
              AND se.deleted_at IS NULL \
              AND sc.deleted_at IS NULL \
              AND (sc.teacher_id = {user_param}::uuid \
                   OR sc.assistant_id = {user_param}::uuid)))"
    )
}

/// Confirms one student is inside the caller's scope and
/// returns identity fields; anything outside scope answers
/// the same not-found.
async fn fetch_student_identity(
    pool: &sqlx::PgPool,
    caller: &Caller,
    student_id: &str,
) -> Result<(String, String, String, String), ApiError> {
    let scope = student_scope_fragment("$3", "$4");
    let row = sqlx::query_as::<_, (String, String, String, String)>(sqlx::AssertSqlSafe(format!(
        "SELECT u.full_name, u.email, u.status, \
                u.created_at::text \
         FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id AND r.code = 'STUDENT' \
         WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
           AND {scope}"
    )))
    .bind(student_id)
    .bind(&caller.center_id)
    .bind(caller.whole_center)
    .bind(caller.authorized.user_id())
    .fetch_optional(pool)
    .await?;
    row.ok_or_else(student_not_found)
}

/// Audit row inside the caller's transaction. Metadata
/// carries category, pinned flag and status only -- never
/// the note text.
struct AuditEntry<'a> {
    action: &'a str,
    category: &'a str,
    pinned: bool,
    status: &'a str,
}

async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    note_id: &str,
    entry: AuditEntry<'_>,
) -> Result<(), ApiError> {
    let metadata = serde_json::json!({
        "category": entry.category,
        "pinned": entry.pinned,
        "status": entry.status,
    })
    .to_string();
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, 'student_profile_note', $4, $5::jsonb)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(entry.action)
    .bind(note_id)
    .bind(metadata)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

const NOTE_SELECT: &str = "SELECT n.id::text AS id, \
    n.student_id::text AS student_id, n.category, n.note, \
    n.pinned, n.status, n.archived_at::text AS archived_at, \
    n.created_by::text AS created_by, \
    cu.full_name AS created_by_name, \
    n.created_at::text AS created_at, \
    n.updated_at::text AS updated_at \
    FROM student_profile_notes n \
    LEFT JOIN users cu ON cu.id = n.created_by";

fn note_from_row(row: &sqlx::postgres::PgRow) -> Result<StudentProfileNote, ApiError> {
    use sqlx::Row;
    Ok(StudentProfileNote {
        id: row.try_get("id")?,
        student_id: row.try_get("student_id")?,
        category: row.try_get("category")?,
        note: row.try_get("note")?,
        pinned: row.try_get("pinned")?,
        status: row.try_get("status")?,
        archived_at: row.try_get("archived_at")?,
        created_by: row.try_get("created_by")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_note(
    pool: &sqlx::PgPool,
    center_id: &str,
    student_id: &str,
    note_id: &str,
) -> Result<StudentProfileNote, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{NOTE_SELECT} WHERE n.id = $1::uuid \
           AND n.center_id = $2::uuid \
           AND n.student_id = $3::uuid \
           AND n.deleted_at IS NULL"
    )))
    .bind(note_id)
    .bind(center_id)
    .bind(student_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => note_from_row(&row),
        None => Err(note_not_found()),
    }
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/coordinator/student-profiles` -- students
/// of the caller's scope with headline 360 numbers.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/student-profiles",
    tag = "coordinator",
    description = "List students with the headline numbers of the student profile 360 (phase 5, feature 39): active enrollment count, attendance rate percent ((present+late)/marked, null before any marked session), outstanding and overdue tuition over non-void invoices, pinned staff-note count and computed risk flags (low_attendance under 70% once 5 sessions are marked, outstanding_tuition, overdue_tuition, care_follow_up_overdue, no_active_enrollment). Optional q (name/email search) and status filters, paginated page/perPage (default 20, max 100), ordered by full name. Requires permission student-profile:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR whole center; TEACHER/TA only students actively enrolled in a class they teach or assist).",
    params(ListStudentProfilesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of student profile summaries with meta", body = Envelope<Vec<StudentProfileSummary>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_student_profiles(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListStudentProfilesQuery>,
) -> Result<Json<Envelope<Vec<StudentProfileSummary>>>, ApiError> {
    let caller = authorize(&state, &headers, "student-profile:read").await?;
    let search =
        validate_optional_text("q must be at most 200 characters.", query.q.as_deref(), 200)?
            .map(|value| format!("%{}%", value.replace('%', "\\%").replace('_', "\\_")));
    let status = validate_optional_text(
        "status must be at most 50 characters.",
        query.status.as_deref(),
        50,
    )?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = student_scope_fragment("$4", "$5");
    let filters = format!(
        "u.center_id = $1::uuid \
         AND ($2::text IS NULL OR u.full_name ILIKE $2 OR u.email ILIKE $2) \
         AND ($3::text IS NULL OR u.status = $3) \
         AND {scope}"
    );
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id AND r.code = 'STUDENT' \
         WHERE {filters}"
    )))
    .bind(&caller.center_id)
    .bind(search.as_deref())
    .bind(status.as_deref())
    .bind(caller.whole_center)
    .bind(caller.authorized.user_id())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT u.id::text AS student_id, u.full_name, u.email, \
                u.status, \
                (SELECT count(*) FROM enrollments e \
                  WHERE e.center_id = u.center_id \
                    AND e.student_id = u.id \
                    AND e.status = 'active' \
                    AND e.deleted_at IS NULL)::bigint \
                    AS active_enrollment_count, \
                (SELECT count(*) FROM student_attendance a \
                  WHERE a.center_id = u.center_id \
                    AND a.student_id = u.id \
                    AND a.deleted_at IS NULL \
                    AND a.status IN ('present', 'late'))::bigint \
                    AS attended, \
                (SELECT count(*) FROM student_attendance a \
                  WHERE a.center_id = u.center_id \
                    AND a.student_id = u.id \
                    AND a.deleted_at IS NULL)::bigint AS marked, \
                COALESCE((SELECT sum(i.total_amount_vnd \
                                     - i.paid_amount_vnd) \
                           FROM tuition_invoices i \
                           WHERE i.center_id = u.center_id \
                             AND i.student_id = u.id \
                             AND i.deleted_at IS NULL \
                             AND i.status <> 'void'), 0)::bigint \
                    AS outstanding_amount_vnd, \
                (SELECT count(*) FROM tuition_invoices i \
                  WHERE i.center_id = u.center_id \
                    AND i.student_id = u.id \
                    AND i.deleted_at IS NULL \
                    AND i.status IN ('unpaid', 'partially_paid') \
                    AND i.due_date < CURRENT_DATE)::bigint \
                    AS overdue_invoice_count, \
                (SELECT count(*) FROM student_profile_notes n \
                  WHERE n.center_id = u.center_id \
                    AND n.student_id = u.id \
                    AND n.deleted_at IS NULL \
                    AND n.status = 'active' \
                    AND n.pinned)::bigint AS pinned_note_count, \
                COALESCE((SELECT c.next_follow_up_at < now() \
                           FROM student_care_logs c \
                           WHERE c.center_id = u.center_id \
                             AND c.student_id = u.id \
                             AND c.deleted_at IS NULL \
                           ORDER BY c.created_at DESC LIMIT 1), \
                         false) AS follow_up_overdue \
         FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id AND r.code = 'STUDENT' \
         WHERE {filters} \
         ORDER BY u.full_name, u.id LIMIT $6 OFFSET $7"
    )))
    .bind(&caller.center_id)
    .bind(search.as_deref())
    .bind(status.as_deref())
    .bind(caller.whole_center)
    .bind(caller.authorized.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;

    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        use sqlx::Row;
        let attended: i64 = row.try_get("attended")?;
        let marked: i64 = row.try_get("marked")?;
        let attendance = ProfileAttendance {
            present: 0,
            absent: 0,
            excused: 0,
            late: 0,
            marked,
            rate_percent: attendance_rate_percent(attended, marked),
        };
        let active_enrollment_count: i64 = row.try_get("active_enrollment_count")?;
        let outstanding_amount_vnd: i64 = row.try_get("outstanding_amount_vnd")?;
        let overdue_invoice_count: i64 = row.try_get("overdue_invoice_count")?;
        let follow_up_overdue: bool = row.try_get("follow_up_overdue")?;
        items.push(StudentProfileSummary {
            student_id: row.try_get("student_id")?,
            full_name: row.try_get("full_name")?,
            email: row.try_get("email")?,
            status: row.try_get("status")?,
            active_enrollment_count,
            attendance_rate_percent: attendance.rate_percent,
            outstanding_amount_vnd,
            overdue_invoice_count,
            pinned_note_count: row.try_get("pinned_note_count")?,
            risk_flags: risk_flags(RiskInputs {
                active_enrollment_count,
                attendance: &attendance,
                outstanding_amount_vnd,
                overdue_invoice_count,
                follow_up_overdue,
            }),
        });
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `GET /api/v1/coordinator/student-profiles/{studentId}`
/// -- the full 360 profile of one student in scope.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/student-profiles/{studentId}",
    tag = "coordinator",
    description = "The student profile 360 of one student (phase 5, feature 39), computed on read: identity, linked guardians (name and relationship only), enrollment history (active/deferred/completed/withdrawn with class and course), attendance counts with attended rate, assignment submitted/graded/late counts with the mean graded score, tuition totals over non-void invoices (total, paid, outstanding, overdue count, next due date), care-log summary with next follow-up, certificates, active staff notes pinned first, and computed risk flags. Anything outside the caller's scope answers STUDENT_NOT_FOUND. Requires permission student-profile:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR whole center; TEACHER/TA only students actively enrolled in a class they teach or assist).",
    params(("studentId" = String, Path, description = "Student user id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The student profile 360", body = Envelope<StudentProfile360>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_student_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(student_id): Path<String>,
) -> Result<Json<Envelope<StudentProfile360>>, ApiError> {
    let caller = authorize(&state, &headers, "student-profile:read").await?;
    let student_id = validate_uuid(&student_id)?;
    let (full_name, email, status, created_at) =
        fetch_student_identity(&state.pool, &caller, &student_id).await?;
    let pool = &state.pool;
    let center_id = &caller.center_id;

    let guardian_rows = sqlx::query(
        "SELECT l.parent_user_id::text AS parent_user_id, \
                p.full_name, l.relationship \
         FROM parent_student_links l \
         JOIN users p ON p.id = l.parent_user_id \
         WHERE l.center_id = $1::uuid \
           AND l.student_user_id = $2::uuid \
           AND l.deleted_at IS NULL \
         ORDER BY p.full_name",
    )
    .bind(center_id)
    .bind(&student_id)
    .fetch_all(pool)
    .await?;
    let guardians = guardian_rows
        .iter()
        .map(|row| {
            use sqlx::Row;
            Ok(ProfileGuardian {
                parent_user_id: row.try_get("parent_user_id")?,
                full_name: row.try_get("full_name")?,
                relationship: row.try_get("relationship")?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    // Withdrawn enrollments are soft-deleted rows (migration
    // 0017), so history reads every status regardless of
    // deleted_at; there is no other enrollment delete.
    let enrollment_rows = sqlx::query(
        "SELECT e.id::text AS enrollment_id, \
                e.class_id::text AS class_id, \
                c.code AS class_code, c.name AS class_name, \
                co.code AS course_code, co.name AS course_name, \
                e.status, e.enrolled_at::text AS enrolled_at, \
                e.withdrawn_at::text AS withdrawn_at \
         FROM enrollments e \
         JOIN classes c ON c.id = e.class_id \
          AND c.center_id = e.center_id \
         JOIN courses co ON co.id = c.course_id \
          AND co.center_id = c.center_id \
         WHERE e.center_id = $1::uuid \
           AND e.student_id = $2::uuid \
         ORDER BY e.enrolled_at DESC",
    )
    .bind(center_id)
    .bind(&student_id)
    .fetch_all(pool)
    .await?;
    let enrollments = enrollment_rows
        .iter()
        .map(|row| {
            use sqlx::Row;
            Ok(ProfileEnrollment {
                enrollment_id: row.try_get("enrollment_id")?,
                class_id: row.try_get("class_id")?,
                class_code: row.try_get("class_code")?,
                class_name: row.try_get("class_name")?,
                course_code: row.try_get("course_code")?,
                course_name: row.try_get("course_name")?,
                status: row.try_get("status")?,
                enrolled_at: row.try_get("enrolled_at")?,
                withdrawn_at: row.try_get("withdrawn_at")?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    let active_enrollment_count = i64::try_from(
        enrollments
            .iter()
            .filter(|enrollment| enrollment.status == "active")
            .count(),
    )
    .unwrap_or(i64::MAX);

    let attendance_row = sqlx::query_as::<_, (i64, i64, i64, i64)>(
        "SELECT count(*) FILTER (WHERE status = 'present')::bigint, \
                count(*) FILTER (WHERE status = 'absent')::bigint, \
                count(*) FILTER (WHERE status = 'excused')::bigint, \
                count(*) FILTER (WHERE status = 'late')::bigint \
         FROM student_attendance \
         WHERE center_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(&student_id)
    .fetch_one(pool)
    .await?;
    let (present, absent, excused, late) = attendance_row;
    let marked = present + absent + excused + late;
    let attendance = ProfileAttendance {
        present,
        absent,
        excused,
        late,
        marked,
        rate_percent: attendance_rate_percent(present + late, marked),
    };

    let assignment_row = sqlx::query_as::<_, (i64, i64, i64, Option<f64>)>(
        "SELECT count(*)::bigint, \
                count(*) FILTER (WHERE graded_at IS NOT NULL)::bigint, \
                count(*) FILTER (WHERE is_late)::bigint, \
                avg(score)::float8 \
         FROM assignment_submissions \
         WHERE center_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(&student_id)
    .fetch_one(pool)
    .await?;
    let assignments = ProfileAssignments {
        submitted_count: assignment_row.0,
        graded_count: assignment_row.1,
        late_count: assignment_row.2,
        average_score: assignment_row
            .3
            .map(|average| (average * 100.0).round() / 100.0),
    };

    let tuition_row = sqlx::query_as::<_, (i64, i64, i64, i64, Option<String>)>(
        "SELECT count(*)::bigint, \
                COALESCE(sum(total_amount_vnd), 0)::bigint, \
                COALESCE(sum(paid_amount_vnd), 0)::bigint, \
                count(*) FILTER ( \
                    WHERE status IN ('unpaid', 'partially_paid') \
                      AND due_date < CURRENT_DATE)::bigint, \
                min(due_date) FILTER ( \
                    WHERE status IN ('unpaid', 'partially_paid'))::text \
         FROM tuition_invoices \
         WHERE center_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL AND status <> 'void'",
    )
    .bind(center_id)
    .bind(&student_id)
    .fetch_one(pool)
    .await?;
    let tuition = ProfileTuition {
        invoice_count: tuition_row.0,
        total_amount_vnd: tuition_row.1,
        paid_amount_vnd: tuition_row.2,
        outstanding_amount_vnd: tuition_row.1 - tuition_row.2,
        overdue_invoice_count: tuition_row.3,
        next_due_date: tuition_row.4,
    };

    let care_row = sqlx::query_as::<_, (i64, Option<String>, Option<String>, bool)>(
        "SELECT (SELECT count(*) FROM student_care_logs \
                  WHERE center_id = $1::uuid \
                    AND student_id = $2::uuid \
                    AND deleted_at IS NULL)::bigint, \
                latest.created_at::text, \
                latest.next_follow_up_at::text, \
                COALESCE(latest.next_follow_up_at < now(), false) \
         FROM (SELECT created_at, next_follow_up_at \
                FROM student_care_logs \
                WHERE center_id = $1::uuid \
                  AND student_id = $2::uuid \
                  AND deleted_at IS NULL \
                ORDER BY created_at DESC LIMIT 1) latest \
         RIGHT JOIN (SELECT 1) one ON true",
    )
    .bind(center_id)
    .bind(&student_id)
    .fetch_one(pool)
    .await?;
    let care = ProfileCare {
        log_count: care_row.0,
        last_log_at: care_row.1,
        next_follow_up_at: care_row.2,
        follow_up_overdue: care_row.3,
    };

    let certificate_rows = sqlx::query(
        "SELECT certificate_code, status, grade_classification, \
                issued_at::text AS issued_at \
         FROM certificates \
         WHERE center_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL \
         ORDER BY issued_at DESC LIMIT 20",
    )
    .bind(center_id)
    .bind(&student_id)
    .fetch_all(pool)
    .await?;
    let certificates = certificate_rows
        .iter()
        .map(|row| {
            use sqlx::Row;
            Ok(ProfileCertificate {
                certificate_code: row.try_get("certificate_code")?,
                status: row.try_get("status")?,
                grade_classification: row.try_get("grade_classification")?,
                issued_at: row.try_get("issued_at")?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    let note_rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{NOTE_SELECT} WHERE n.center_id = $1::uuid \
           AND n.student_id = $2::uuid \
           AND n.deleted_at IS NULL AND n.status = 'active' \
         ORDER BY n.pinned DESC, n.created_at DESC LIMIT 100"
    )))
    .bind(center_id)
    .bind(&student_id)
    .fetch_all(pool)
    .await?;
    let notes = note_rows
        .iter()
        .map(note_from_row)
        .collect::<Result<Vec<_>, ApiError>>()?;
    let active_note_count = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM student_profile_notes \
         WHERE center_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL AND status = 'active'",
    )
    .bind(center_id)
    .bind(&student_id)
    .fetch_one(pool)
    .await?;

    let flags = risk_flags(RiskInputs {
        active_enrollment_count,
        attendance: &attendance,
        outstanding_amount_vnd: tuition.outstanding_amount_vnd,
        overdue_invoice_count: tuition.overdue_invoice_count,
        follow_up_overdue: care.follow_up_overdue,
    });
    Ok(Envelope::ok(StudentProfile360 {
        student_id,
        full_name,
        email,
        status,
        created_at,
        guardians,
        enrollments,
        attendance,
        assignments,
        tuition,
        care,
        certificates,
        notes,
        active_note_count,
        risk_flags: flags,
    }))
}

/// `POST /api/v1/coordinator/student-profiles/{studentId}/notes`
/// -- adds one staff annotation to the profile.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/student-profiles/{studentId}/notes",
    tag = "coordinator",
    description = "Add one staff annotation to a student profile 360 (phase 5, feature 39): category one of goal/support/risk/achievement/general, note 1-2000 characters, optional pinned flag. Notes are staff-only working notes, never returned to student or parent accounts and never written to the audit log. A student outside the caller's scope answers STUDENT_NOT_FOUND. Requires permission student-profile:annotate (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR whole center; TEACHER only students actively enrolled in a class they teach or assist).",
    params(("studentId" = String, Path, description = "Student user id")),
    request_body = CreateStudentProfileNoteRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created staff note", body = Envelope<StudentProfileNote>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_student_profile_note(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(student_id): Path<String>,
    Json(request): Json<CreateStudentProfileNoteRequest>,
) -> Result<(StatusCode, Json<Envelope<StudentProfileNote>>), ApiError> {
    let caller = authorize(&state, &headers, "student-profile:annotate").await?;
    let student_id = validate_uuid(&student_id)?;
    let create = validate_note_create(&request)?;
    fetch_student_identity(&state.pool, &caller, &student_id).await?;

    let mut tx = state.pool.begin().await?;
    let note_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO student_profile_notes \
             (center_id, student_id, category, note, pinned, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&student_id)
    .bind(&create.category)
    .bind(&create.note)
    .bind(create.pinned)
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &note_id,
        AuditEntry {
            action: "coordinator.student_profile_note_created",
            category: &create.category,
            pinned: create.pinned,
            status: "active",
        },
    )
    .await?;
    tx.commit().await?;

    let created = fetch_note(&state.pool, &caller.center_id, &student_id, &note_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `PUT /api/v1/coordinator/student-profiles/{studentId}/notes/{noteId}`
/// -- updates, pins, archives or reactivates one note.
#[utoipa::path(
    put,
    path = "/api/v1/coordinator/student-profiles/{studentId}/notes/{noteId}",
    tag = "coordinator",
    description = "Update one staff annotation on a student profile 360 (phase 5, feature 39): any of category, note (1-2000 characters), pinned and status (active/archived -- archiving replaces deletion and an archived note can be reactivated); at least one field is required. A student outside the caller's scope answers STUDENT_NOT_FOUND, a note that is not on that student STUDENT_PROFILE_NOTE_NOT_FOUND. Requires permission student-profile:annotate (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR whole center; TEACHER only students actively enrolled in a class they teach or assist).",
    params(("studentId" = String, Path, description = "Student user id"), ("noteId" = String, Path, description = "Note id")),
    request_body = UpdateStudentProfileNoteRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The note after the update", body = Envelope<StudentProfileNote>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_student_profile_note(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((student_id, note_id)): Path<(String, String)>,
    Json(request): Json<UpdateStudentProfileNoteRequest>,
) -> Result<Json<Envelope<StudentProfileNote>>, ApiError> {
    let caller = authorize(&state, &headers, "student-profile:annotate").await?;
    let student_id = validate_uuid(&student_id)?;
    let note_id = uuid::Uuid::parse_str(note_id.trim())
        .map(|_| note_id.trim().to_string())
        .map_err(|_| note_not_found())?;
    let update = validate_note_update(&request)?;
    fetch_student_identity(&state.pool, &caller, &student_id).await?;

    let mut tx = state.pool.begin().await?;
    let current = sqlx::query_as::<_, (String, bool, String)>(
        "SELECT category, pinned, status \
         FROM student_profile_notes \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND student_id = $3::uuid AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(&note_id)
    .bind(&caller.center_id)
    .bind(&student_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(note_not_found)?;
    let category = update.category.unwrap_or(current.0);
    let pinned = update.pinned.unwrap_or(current.1);
    let status = update.status.unwrap_or(current.2);
    sqlx::query(
        "UPDATE student_profile_notes \
         SET category = $4, \
             note = COALESCE($5, note), \
             pinned = $6, status = $7, \
             archived_at = CASE \
                 WHEN $7 = 'archived' \
                     THEN COALESCE(archived_at, now()) \
                 ELSE NULL END, \
             updated_at = now(), updated_by = $8::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND student_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(&note_id)
    .bind(&caller.center_id)
    .bind(&student_id)
    .bind(&category)
    .bind(update.note.as_deref())
    .bind(pinned)
    .bind(&status)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &note_id,
        AuditEntry {
            action: "coordinator.student_profile_note_updated",
            category: &category,
            pinned,
            status: &status,
        },
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_note(&state.pool, &caller.center_id, &student_id, &note_id).await?;
    Ok(Envelope::ok(updated))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attendance(marked: i64, rate_percent: Option<i64>) -> ProfileAttendance {
        ProfileAttendance {
            present: 0,
            absent: 0,
            excused: 0,
            late: 0,
            marked,
            rate_percent,
        }
    }

    #[test]
    fn note_create_validation_trims_and_accepts_every_category() {
        for category in NOTE_CATEGORIES {
            let request = CreateStudentProfileNoteRequest {
                category: category.to_string(),
                note: "  Mục tiêu đạt B2 cuối khoá.  ".to_string(),
                pinned: None,
            };
            let validated = validate_note_create(&request).expect("valid note");
            assert_eq!(validated.category, category);
            assert_eq!(validated.note, "Mục tiêu đạt B2 cuối khoá.");
            assert!(!validated.pinned);
        }
    }

    #[test]
    fn note_create_validation_rejects_bad_input() {
        let bad_category = CreateStudentProfileNoteRequest {
            category: "finance".to_string(),
            note: "Ghi chú".to_string(),
            pinned: Some(true),
        };
        assert!(validate_note_create(&bad_category).is_err());

        let blank_note = CreateStudentProfileNoteRequest {
            category: "goal".to_string(),
            note: "   ".to_string(),
            pinned: None,
        };
        assert!(validate_note_create(&blank_note).is_err());

        let long_note = CreateStudentProfileNoteRequest {
            category: "goal".to_string(),
            note: "a".repeat(2001),
            pinned: None,
        };
        assert!(validate_note_create(&long_note).is_err());
    }

    #[test]
    fn note_update_validation_needs_a_field_and_known_status() {
        let empty = UpdateStudentProfileNoteRequest {
            category: None,
            note: None,
            pinned: None,
            status: None,
        };
        assert!(validate_note_update(&empty).is_err());

        let archive = UpdateStudentProfileNoteRequest {
            category: None,
            note: None,
            pinned: None,
            status: Some("archived".to_string()),
        };
        let validated = validate_note_update(&archive).expect("archive");
        assert_eq!(validated.status.as_deref(), Some("archived"));

        let bad_status = UpdateStudentProfileNoteRequest {
            category: None,
            note: None,
            pinned: Some(true),
            status: Some("deleted".to_string()),
        };
        assert!(validate_note_update(&bad_status).is_err());
    }

    #[test]
    fn attendance_rate_counts_present_and_late_over_marked() {
        assert_eq!(attendance_rate_percent(0, 0), None);
        assert_eq!(attendance_rate_percent(9, 10), Some(90));
        assert_eq!(attendance_rate_percent(2, 3), Some(66));
        assert_eq!(attendance_rate_percent(0, 5), Some(0));
    }

    #[test]
    fn risk_flags_follow_thresholds_and_stable_order() {
        // Small samples never flag low attendance.
        let flags = risk_flags(RiskInputs {
            active_enrollment_count: 1,
            attendance: &attendance(4, Some(50)),
            outstanding_amount_vnd: 0,
            overdue_invoice_count: 0,
            follow_up_overdue: false,
        });
        assert_eq!(flags, Vec::<String>::new());
        // At the threshold rate there is no flag either.
        let flags = risk_flags(RiskInputs {
            active_enrollment_count: 1,
            attendance: &attendance(10, Some(70)),
            outstanding_amount_vnd: 0,
            overdue_invoice_count: 0,
            follow_up_overdue: false,
        });
        assert_eq!(flags, Vec::<String>::new());
        // Every flag at once, in display order.
        let flags = risk_flags(RiskInputs {
            active_enrollment_count: 0,
            attendance: &attendance(10, Some(60)),
            outstanding_amount_vnd: 500_000,
            overdue_invoice_count: 2,
            follow_up_overdue: true,
        });
        assert_eq!(
            flags,
            [
                "low_attendance",
                "outstanding_tuition",
                "overdue_tuition",
                "care_follow_up_overdue",
                "no_active_enrollment",
            ]
        );
        // Settled tuition and a healthy profile flag nothing.
        let flags = risk_flags(RiskInputs {
            active_enrollment_count: 2,
            attendance: &attendance(10, Some(95)),
            outstanding_amount_vnd: 0,
            overdue_invoice_count: 0,
            follow_up_overdue: false,
        });
        assert_eq!(flags, Vec::<String>::new());
    }
}
