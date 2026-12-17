//! HTTP handlers for teacher salary grades and monthly
//! payroll (phase 8, issue #12, FR-PAYROLL-01/02).
//!
//! Managers (`SUPER_ADMIN`/`ACADEMIC_MANAGER`) configure
//! salary grades (base hourly rate, evening/weekend
//! multiplier, KPI bonus rate, late penalty per minute)
//! and assign one grade to each teacher/TA. Generating a
//! monthly run scans the `teacher_attendance` timesheet
//! for sessions starting in that month
//! (`Asia/Ho_Chi_Minh`), including substitute sessions
//! (the substitute checked in under their own id,
//! FR-SCH-03), and writes one payslip line per staff
//! member plus one session line per paid session pointing
//! back at its attendance row, so every đồng is traceable
//! to its source session. Grade terms are snapshotted on
//! the line: later grade edits never rewrite a generated
//! run. Staff without an active grade and sessions
//! without a check-out are left out and reported in
//! `skippedStaff`, never guessed.
//!
//! The run moves `draft -> approved -> paid`. Approval
//! and payment are four-eyes: whoever generated the run
//! can neither approve nor pay it (RBAC matrix 3.7,
//! `403 PAYROLL_SELF_APPROVAL`). While draft, a manager
//! may set a manual allowance per line (the "+ Phụ cấp"
//! term of FR-PAYROLL-02) or soft-delete the whole run
//! and regenerate; an approved or paid run is immutable.
//! Teachers/TAs see only their own grade and, once the
//! run is approved or paid, their own payslip. The
//! printable payslip is self-contained HTML the browser
//! can print or save as PDF; binary PDF with an
//! electronic seal is the FR-PDF-01 engine and payslip
//! email waits for a notification channel, so neither is
//! part of this slice.
//!
//! Money is integer VND; ratio terms are integer basis
//! points (10000 = 1.0x / 100%) and every amount floors
//! to whole đồng, so no float touches pay. Explicit
//! assumptions waiting for the owner's decision: a
//! session is overtime when it starts at or after 18:00
//! local time or on a Saturday/Sunday and all its paid
//! minutes take the multiplier; paid minutes are the
//! checked-out actual duration; the late penalty is
//! `lateMinutes` times the grade's per-minute penalty,
//! capped at the session amount; the KPI bonus is the
//! grade's `kpiBonusRateBp` share of the base amount when
//! the month's average session feedback for sessions the
//! staff member taught is at least 4.5 stars; a future
//! month cannot be generated. Every write records an
//! audit entry in the same transaction, the caller's
//! `center_id` scopes every row, platform accounts are
//! refused, and a record outside the caller's scope
//! answers the same not-found code as a missing one.

use std::collections::BTreeMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::discounts::handler::normalize_code;
use crate::modules::teacher::handler::{
    audit_tx, caller_roles, has_role, permission_denied, require_center,
};

/// Roles that configure grades and run payroll.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Roles that read grades/payroll in their own scope.
const READ_ROLES: [&str; 4] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "TEACHER", "TA"];
const PAYROLL_STATUSES: [&str; 3] = ["draft", "approved", "paid"];
/// Fixed board timezone, like the coordinator board and
/// teacher availability: payroll months and the overtime
/// evening cutoff are local wall-clock concepts.
const PAYROLL_TIMEZONE: &str = "Asia/Ho_Chi_Minh";
/// A session starting at or after this local hour is an
/// overtime (evening) session. Assumption, see module docs.
const OVERTIME_START_HOUR: i64 = 18;
/// KPI bonus threshold: average feedback of 4.50 stars,
/// in hundredths (FR-PAYROLL-02).
const KPI_MIN_AVERAGE_X100: i64 = 450;
const MAX_NAME_CHARS: usize = 160;
const MAX_NOTE_CHARS: usize = 500;
const MAX_HOURLY_RATE_VND: i64 = 100_000_000;
const MAX_LATE_PENALTY_PER_MINUTE_VND: i64 = 10_000_000;
const MAX_ALLOWANCE_VND: i64 = 1_000_000_000;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One salary grade of the center. Money is integer VND;
/// `overtimeMultiplierBp` and `kpiBonusRateBp` are basis
/// points (10000 = 1.0x / 100%).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SalaryGrade {
    pub id: String,
    /// Code unique among live grades of the center, for
    /// example `GRADE_STANDARD`.
    pub code: String,
    pub name: String,
    /// Integer VND per teaching hour.
    pub base_hourly_rate_vnd: i64,
    /// Evening/weekend multiplier in basis points.
    pub overtime_multiplier_bp: i64,
    /// KPI bonus share of the base amount in basis points.
    pub kpi_bonus_rate_bp: i64,
    /// Integer VND deducted per late minute.
    pub late_penalty_per_minute_vnd: i64,
    pub is_active: bool,
    /// Live teachers/TAs currently assigned this grade.
    pub assigned_staff_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// Create or fully update a salary grade. On update the
/// code cannot change (omit it or send the same code).
/// Editing a grade never rewrites generated payroll runs:
/// their lines snapshot the terms.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SalaryGradeRequest {
    /// Required on create; on update omit or repeat the
    /// current code. Normalized to upper-case.
    pub code: Option<String>,
    pub name: String,
    pub base_hourly_rate_vnd: i64,
    /// 10000-30000; defaults to 10000 (no uplift).
    pub overtime_multiplier_bp: Option<i64>,
    /// 0-10000; defaults to 0 (no KPI bonus).
    pub kpi_bonus_rate_bp: Option<i64>,
    /// Defaults to 0 (no late deduction).
    pub late_penalty_per_minute_vnd: Option<i64>,
    pub is_active: Option<bool>,
}

/// One teacher/TA and the grade assigned to them; the
/// grade fields are null while nobody assigned one yet.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SalaryGradeAssignment {
    pub staff_user_id: String,
    pub staff_name: String,
    /// `TEACHER` and/or `TA`.
    pub staff_roles: Vec<String>,
    pub salary_grade_id: Option<String>,
    pub grade_code: Option<String>,
    pub grade_name: Option<String>,
    pub base_hourly_rate_vnd: Option<i64>,
    pub updated_at: Option<String>,
}

/// Assign one active salary grade to a teacher/TA,
/// replacing any previous assignment.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssignSalaryGradeRequest {
    pub salary_grade_id: String,
}

/// Staff/sessions a generation left out, with the reason,
/// so the reviewer sees exactly who is not on the run.
#[derive(Serialize, Deserialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SkippedStaff {
    pub staff_user_id: String,
    pub staff_name: String,
    /// `missing_salary_grade` or `incomplete_check_out`.
    pub reason: String,
    pub session_count: i64,
}

/// One monthly payroll run of the center. Totals are
/// integer VND summed over the payslip lines.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PayrollRun {
    pub id: String,
    pub period_year: i64,
    pub period_month: i64,
    /// `draft`, `approved` or `paid`.
    pub status: String,
    pub generated_by_id: String,
    pub generated_by_name: String,
    pub generated_at: String,
    pub approved_by_id: Option<String>,
    pub approved_by_name: Option<String>,
    pub approved_at: Option<String>,
    pub paid_by_id: Option<String>,
    pub paid_by_name: Option<String>,
    pub paid_at: Option<String>,
    pub teacher_count: i64,
    pub session_count: i64,
    pub total_base_vnd: i64,
    pub total_kpi_bonus_vnd: i64,
    pub total_late_penalty_vnd: i64,
    pub total_allowance_vnd: i64,
    pub total_net_vnd: i64,
    pub skipped_staff: Vec<SkippedStaff>,
    pub created_at: String,
    pub updated_at: String,
}

/// One paid session on a payslip: the traceability record
/// back to the attendance row that earned the amount.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PayrollSessionLine {
    pub id: String,
    pub teacher_attendance_id: String,
    pub session_id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    /// `teacher` or `assistant`.
    pub staff_role: String,
    /// True when an approved substitute request put this
    /// staff member on the session.
    pub is_substitute: bool,
    pub session_starts_at: String,
    pub session_ends_at: String,
    pub check_in_at: String,
    pub check_out_at: String,
    pub actual_minutes: i64,
    pub is_overtime: bool,
    pub late_minutes: i64,
    pub amount_vnd: i64,
    pub late_penalty_vnd: i64,
}

/// One staff member's payslip line on a run, with the
/// grade terms snapshotted at generation time. The net
/// amount is base plus KPI bonus minus late penalty plus
/// allowance.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PayrollLine {
    pub id: String,
    pub run_id: String,
    pub period_year: i64,
    pub period_month: i64,
    /// Run status: `draft`, `approved` or `paid`.
    pub run_status: String,
    pub staff_user_id: String,
    pub staff_name: String,
    pub salary_grade_id: Option<String>,
    pub grade_code: String,
    pub grade_name: String,
    pub base_hourly_rate_vnd: i64,
    pub overtime_multiplier_bp: i64,
    pub kpi_bonus_rate_bp: i64,
    pub late_penalty_per_minute_vnd: i64,
    pub session_count: i64,
    pub total_minutes: i64,
    pub overtime_minutes: i64,
    pub late_minutes: i64,
    /// Average session feedback in hundredths of a star
    /// (450 = 4.50); null when nobody rated the month.
    pub feedback_average_x100: Option<i64>,
    pub feedback_count: i64,
    pub base_amount_vnd: i64,
    pub kpi_bonus_vnd: i64,
    pub late_penalty_vnd: i64,
    pub allowance_vnd: i64,
    pub allowance_note: Option<String>,
    pub net_amount_vnd: i64,
    /// Paid sessions behind the amounts; filled on the
    /// run detail and the printable payslip, empty on
    /// list reads.
    pub sessions: Vec<PayrollSessionLine>,
}

/// A payroll run with its payslip lines. Managers see
/// every line; a teacher/TA sees only their own line and
/// only once the run is approved or paid.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PayrollRunDetail {
    pub run: PayrollRun,
    pub lines: Vec<PayrollLine>,
}

/// Generate the payroll run for one month from the
/// timesheet. One live run per center and month.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GeneratePayrollRequest {
    pub period_year: i64,
    pub period_month: i64,
}

/// Set the manual allowance on one draft payslip line.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdjustAllowanceRequest {
    pub allowance_vnd: i64,
    pub allowance_note: Option<String>,
}

/// The printable payslip: self-contained HTML the browser
/// can print or save as PDF. Binary PDF is FR-PDF-01.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PrintablePayslip {
    pub run_id: String,
    pub period_year: i64,
    pub period_month: i64,
    pub status: String,
    pub staff_user_id: String,
    pub staff_name: String,
    pub net_amount_vnd: i64,
    pub html_content: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListSalaryGradesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub is_active: Option<bool>,
    /// Case-insensitive substring over code and name.
    pub q: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListAssignmentsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Case-insensitive substring over staff name/email.
    pub q: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListPayrollsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `draft`, `approved` or `paid`.
    pub status: Option<String>,
    pub period_year: Option<i64>,
}

// ---------------------------------------------------------------------
// Pure validation and pay calculation
// ---------------------------------------------------------------------

/// Normalized, validated grade terms ready to store.
#[derive(Clone, PartialEq, Eq, Debug)]
struct GradeTerms {
    code: String,
    name: String,
    base_hourly_rate_vnd: i64,
    overtime_multiplier_bp: i64,
    kpi_bonus_rate_bp: i64,
    late_penalty_per_minute_vnd: i64,
    is_active: bool,
}

fn validate_grade(
    body: &SalaryGradeRequest,
    current_code: Option<&str>,
) -> Result<GradeTerms, ApiError> {
    let code = match (&body.code, current_code) {
        (Some(raw), Some(current)) => {
            let normalized = normalize_code(raw).ok_or_else(|| {
                ApiError::validation("code must be 3-50 letters, digits, '-' or '_'.")
            })?;
            if normalized != current {
                return Err(ApiError::validation("code cannot change after creation."));
            }
            current.to_string()
        }
        (Some(raw), None) => normalize_code(raw).ok_or_else(|| {
            ApiError::validation("code must be 3-50 letters, digits, '-' or '_'.")
        })?,
        (None, Some(current)) => current.to_string(),
        (None, None) => return Err(ApiError::validation("code is required.")),
    };
    let name = body.name.trim();
    if !(2..=MAX_NAME_CHARS).contains(&name.chars().count()) {
        return Err(ApiError::validation("name must be 2-160 characters."));
    }
    if !(1..=MAX_HOURLY_RATE_VND).contains(&body.base_hourly_rate_vnd) {
        return Err(ApiError::validation(
            "baseHourlyRateVnd must be a positive integer VND amount.",
        ));
    }
    let overtime_multiplier_bp = body.overtime_multiplier_bp.unwrap_or(10_000);
    if !(10_000..=30_000).contains(&overtime_multiplier_bp) {
        return Err(ApiError::validation(
            "overtimeMultiplierBp must be between 10000 and 30000.",
        ));
    }
    let kpi_bonus_rate_bp = body.kpi_bonus_rate_bp.unwrap_or(0);
    if !(0..=10_000).contains(&kpi_bonus_rate_bp) {
        return Err(ApiError::validation(
            "kpiBonusRateBp must be between 0 and 10000.",
        ));
    }
    let late_penalty_per_minute_vnd = body.late_penalty_per_minute_vnd.unwrap_or(0);
    if !(0..=MAX_LATE_PENALTY_PER_MINUTE_VND).contains(&late_penalty_per_minute_vnd) {
        return Err(ApiError::validation(
            "latePenaltyPerMinuteVnd must be a non-negative integer VND amount.",
        ));
    }
    Ok(GradeTerms {
        code,
        name: name.to_string(),
        base_hourly_rate_vnd: body.base_hourly_rate_vnd,
        overtime_multiplier_bp,
        kpi_bonus_rate_bp,
        late_penalty_per_minute_vnd,
        is_active: body.is_active.unwrap_or(true),
    })
}

/// Whether a session is overtime: it starts on a Saturday
/// or Sunday (ISO weekday 6/7) or at/after the evening
/// cutoff, in local time. Assumption, see module docs.
fn is_overtime_session(iso_weekday: i64, local_start_hour: i64) -> bool {
    iso_weekday >= 6 || local_start_hour >= OVERTIME_START_HOUR
}

/// Pay for one session: paid minutes at the hourly rate,
/// uplifted by the overtime multiplier on overtime
/// sessions, floored to whole đồng. Integer math only.
fn session_amount_vnd(
    actual_minutes: i64,
    base_hourly_rate_vnd: i64,
    effective_multiplier_bp: i64,
) -> i64 {
    let multiplier_bp = effective_multiplier_bp;
    let amount = i128::from(actual_minutes.max(0))
        * i128::from(base_hourly_rate_vnd.max(0))
        * i128::from(multiplier_bp)
        / (60 * 10_000);
    i64::try_from(amount).unwrap_or(i64::MAX)
}

/// Late deduction for one session, capped at the session
/// amount so teaching pay never goes negative.
fn late_penalty_vnd(late_minutes: i64, per_minute_vnd: i64, session_amount_vnd: i64) -> i64 {
    let penalty = i128::from(late_minutes.max(0)) * i128::from(per_minute_vnd.max(0));
    let capped = penalty.min(i128::from(session_amount_vnd.max(0)));
    i64::try_from(capped).unwrap_or(i64::MAX)
}

/// KPI bonus: the grade's rate share of the base amount
/// when the month's average feedback reaches 4.5 stars
/// (FR-PAYROLL-02), floored to whole đồng.
fn kpi_bonus_vnd(
    base_amount_vnd: i64,
    kpi_bonus_rate_bp: i64,
    feedback_average_x100: Option<i64>,
) -> i64 {
    match feedback_average_x100 {
        Some(average) if average >= KPI_MIN_AVERAGE_X100 => {
            let bonus =
                i128::from(base_amount_vnd.max(0)) * i128::from(kpi_bonus_rate_bp.max(0)) / 10_000;
            i64::try_from(bonus).unwrap_or(i64::MAX)
        }
        _ => 0,
    }
}

/// Average feedback in hundredths of a star, rounded to
/// the nearest hundredth; `None` when nobody rated.
fn feedback_average_x100(rating_sum: i64, rating_count: i64) -> Option<i64> {
    if rating_count <= 0 {
        return None;
    }
    Some((rating_sum * 100 + rating_count / 2) / rating_count)
}

fn can_approve(status: &str) -> bool {
    status == "draft"
}

fn can_pay(status: &str) -> bool {
    status == "approved"
}

fn can_adjust_or_delete(status: &str) -> bool {
    status == "draft"
}

/// Whether a teacher/TA may see a run at all: only once
/// it is published by approval (RBAC matrix 3.7).
fn published_for_staff(status: &str) -> bool {
    status == "approved" || status == "paid"
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Integer VND with dot thousands separators, for the
/// printable payslip only.
fn format_vnd(amount: i64) -> String {
    let digits = amount.unsigned_abs().to_string();
    let mut grouped = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push('.');
        }
        grouped.push(ch);
    }
    if amount < 0 {
        format!("-{grouped}")
    } else {
        grouped
    }
}

// ---------------------------------------------------------------------
// Errors, authorization and row loading
// ---------------------------------------------------------------------

fn grade_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SALARY_GRADE_NOT_FOUND",
        "Salary grade was not found.",
    )
}

fn payroll_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "PAYROLL_NOT_FOUND",
        "Payroll run was not found.",
    )
}

fn user_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "USER_NOT_FOUND", "User not found.")
}

fn invalid_transition(message: &'static str) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "INVALID_STATE_TRANSITION",
        message,
    )
}

/// Requires the given permission, a center scope and one
/// of the matrix roles; returns caller, center id, roles.
async fn require_payroll(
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

fn is_manager(roles: &[String]) -> bool {
    has_role(roles, &MANAGER_ROLES)
}

const GRADE_COLUMNS: &str = "g.id::text AS id, g.code, g.name, \
     g.base_hourly_rate_vnd, g.overtime_multiplier_bp, \
     g.kpi_bonus_rate_bp, g.late_penalty_per_minute_vnd, \
     g.is_active, \
     (SELECT count(*) FROM teacher_salary_grades a \
        WHERE a.salary_grade_id = g.id AND a.deleted_at IS NULL) \
        AS assigned_staff_count, \
     g.created_at::text AS created_at, \
     g.updated_at::text AS updated_at";

fn grade_from_row(row: &sqlx::postgres::PgRow) -> Result<SalaryGrade, ApiError> {
    Ok(SalaryGrade {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        name: row.try_get("name")?,
        base_hourly_rate_vnd: row.try_get("base_hourly_rate_vnd")?,
        overtime_multiplier_bp: row.try_get("overtime_multiplier_bp")?,
        kpi_bonus_rate_bp: row.try_get("kpi_bonus_rate_bp")?,
        late_penalty_per_minute_vnd: row.try_get("late_penalty_per_minute_vnd")?,
        is_active: row.try_get("is_active")?,
        assigned_staff_count: row.try_get("assigned_staff_count")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_grade(
    state: &AppState,
    center_id: &str,
    grade_id: &str,
) -> Result<SalaryGrade, ApiError> {
    if uuid::Uuid::parse_str(grade_id).is_err() {
        return Err(grade_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {GRADE_COLUMNS} FROM salary_grades g \
         WHERE g.id = $1::uuid AND g.center_id = $2::uuid \
           AND g.deleted_at IS NULL"
    )))
    .bind(grade_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => grade_from_row(&row),
        None => Err(grade_not_found()),
    }
}

const RUN_COLUMNS: &str = "r.id::text AS id, r.period_year, \
     r.period_month, r.status, \
     r.generated_by::text AS generated_by_id, \
     gu.full_name AS generated_by_name, \
     r.generated_at::text AS generated_at, \
     r.approved_by::text AS approved_by_id, \
     au.full_name AS approved_by_name, \
     r.approved_at::text AS approved_at, \
     r.paid_by::text AS paid_by_id, \
     pu.full_name AS paid_by_name, \
     r.paid_at::text AS paid_at, \
     r.teacher_count, r.session_count, r.total_base_vnd, \
     r.total_kpi_bonus_vnd, r.total_late_penalty_vnd, \
     r.total_allowance_vnd, r.total_net_vnd, \
     r.skipped_staff::text AS skipped_staff, \
     r.created_at::text AS created_at, \
     r.updated_at::text AS updated_at";

const RUN_FROM: &str = "FROM payroll_runs r \
     JOIN users gu ON gu.id = r.generated_by \
     LEFT JOIN users au ON au.id = r.approved_by \
     LEFT JOIN users pu ON pu.id = r.paid_by";

fn run_from_row(row: &sqlx::postgres::PgRow) -> Result<PayrollRun, ApiError> {
    let skipped: String = row.try_get("skipped_staff")?;
    let skipped_staff: Vec<SkippedStaff> = serde_json::from_str(&skipped).unwrap_or_default();
    Ok(PayrollRun {
        id: row.try_get("id")?,
        period_year: row.try_get::<i32, _>("period_year")?.into(),
        period_month: row.try_get::<i32, _>("period_month")?.into(),
        status: row.try_get("status")?,
        generated_by_id: row.try_get("generated_by_id")?,
        generated_by_name: row.try_get("generated_by_name")?,
        generated_at: row.try_get("generated_at")?,
        approved_by_id: row.try_get("approved_by_id")?,
        approved_by_name: row.try_get("approved_by_name")?,
        approved_at: row.try_get("approved_at")?,
        paid_by_id: row.try_get("paid_by_id")?,
        paid_by_name: row.try_get("paid_by_name")?,
        paid_at: row.try_get("paid_at")?,
        teacher_count: row.try_get::<i32, _>("teacher_count")?.into(),
        session_count: row.try_get::<i32, _>("session_count")?.into(),
        total_base_vnd: row.try_get("total_base_vnd")?,
        total_kpi_bonus_vnd: row.try_get("total_kpi_bonus_vnd")?,
        total_late_penalty_vnd: row.try_get("total_late_penalty_vnd")?,
        total_allowance_vnd: row.try_get("total_allowance_vnd")?,
        total_net_vnd: row.try_get("total_net_vnd")?,
        skipped_staff,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_run(state: &AppState, center_id: &str, run_id: &str) -> Result<PayrollRun, ApiError> {
    if uuid::Uuid::parse_str(run_id).is_err() {
        return Err(payroll_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} {RUN_FROM} \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL"
    )))
    .bind(run_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => run_from_row(&row),
        None => Err(payroll_not_found()),
    }
}

const LINE_COLUMNS: &str = "l.id::text AS id, \
     l.run_id::text AS run_id, r.period_year, r.period_month, \
     r.status AS run_status, \
     l.staff_user_id::text AS staff_user_id, l.staff_name, \
     l.salary_grade_id::text AS salary_grade_id, \
     l.grade_code, l.grade_name, l.base_hourly_rate_vnd, \
     l.overtime_multiplier_bp, l.kpi_bonus_rate_bp, \
     l.late_penalty_per_minute_vnd, l.session_count, \
     l.total_minutes, l.overtime_minutes, l.late_minutes, \
     l.feedback_average_x100, l.feedback_count, \
     l.base_amount_vnd, l.kpi_bonus_vnd, \
     l.late_penalty_vnd, l.allowance_vnd, l.allowance_note, \
     l.net_amount_vnd";

fn line_from_row(row: &sqlx::postgres::PgRow) -> Result<PayrollLine, ApiError> {
    Ok(PayrollLine {
        id: row.try_get("id")?,
        run_id: row.try_get("run_id")?,
        period_year: row.try_get::<i32, _>("period_year")?.into(),
        period_month: row.try_get::<i32, _>("period_month")?.into(),
        run_status: row.try_get("run_status")?,
        staff_user_id: row.try_get("staff_user_id")?,
        staff_name: row.try_get("staff_name")?,
        salary_grade_id: row.try_get("salary_grade_id")?,
        grade_code: row.try_get("grade_code")?,
        grade_name: row.try_get("grade_name")?,
        base_hourly_rate_vnd: row.try_get("base_hourly_rate_vnd")?,
        overtime_multiplier_bp: row.try_get::<i32, _>("overtime_multiplier_bp")?.into(),
        kpi_bonus_rate_bp: row.try_get::<i32, _>("kpi_bonus_rate_bp")?.into(),
        late_penalty_per_minute_vnd: row.try_get("late_penalty_per_minute_vnd")?,
        session_count: row.try_get::<i32, _>("session_count")?.into(),
        total_minutes: row.try_get::<i32, _>("total_minutes")?.into(),
        overtime_minutes: row.try_get::<i32, _>("overtime_minutes")?.into(),
        late_minutes: row.try_get::<i32, _>("late_minutes")?.into(),
        feedback_average_x100: row
            .try_get::<Option<i32>, _>("feedback_average_x100")?
            .map(i64::from),
        feedback_count: row.try_get::<i32, _>("feedback_count")?.into(),
        base_amount_vnd: row.try_get("base_amount_vnd")?,
        kpi_bonus_vnd: row.try_get("kpi_bonus_vnd")?,
        late_penalty_vnd: row.try_get("late_penalty_vnd")?,
        allowance_vnd: row.try_get("allowance_vnd")?,
        allowance_note: row.try_get("allowance_note")?,
        net_amount_vnd: row.try_get("net_amount_vnd")?,
        sessions: Vec::new(),
    })
}

/// Loads the lines of one run (all of them for a manager,
/// only the caller's own for a teacher/TA) with their
/// session lines attached, staff name order.
async fn load_run_lines(
    state: &AppState,
    center_id: &str,
    run_id: &str,
    only_staff_user_id: Option<&str>,
) -> Result<Vec<PayrollLine>, ApiError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {LINE_COLUMNS} FROM payroll_lines l \
         JOIN payroll_runs r ON r.id = l.run_id \
         WHERE l.run_id = $1::uuid AND l.center_id = $2::uuid \
           AND l.deleted_at IS NULL \
           AND ($3::uuid IS NULL OR l.staff_user_id = $3::uuid) \
         ORDER BY l.staff_name, l.id"
    )))
    .bind(run_id)
    .bind(center_id)
    .bind(only_staff_user_id)
    .fetch_all(&state.pool)
    .await?;
    let mut lines = Vec::with_capacity(rows.len());
    for row in &rows {
        lines.push(line_from_row(row)?);
    }
    if lines.is_empty() {
        return Ok(lines);
    }
    let session_rows = sqlx::query(
        "SELECT sl.id::text AS id, sl.line_id::text AS line_id, \
                sl.teacher_attendance_id::text AS teacher_attendance_id, \
                sl.session_id::text AS session_id, \
                sl.class_id::text AS class_id, sl.class_code, \
                sl.class_name, sl.staff_role, sl.is_substitute, \
                sl.session_starts_at::text AS session_starts_at, \
                sl.session_ends_at::text AS session_ends_at, \
                sl.check_in_at::text AS check_in_at, \
                sl.check_out_at::text AS check_out_at, \
                sl.actual_minutes, sl.is_overtime, sl.late_minutes, \
                sl.amount_vnd, sl.late_penalty_vnd \
         FROM payroll_session_lines sl \
         JOIN payroll_lines l ON l.id = sl.line_id \
         WHERE sl.run_id = $1::uuid AND sl.center_id = $2::uuid \
           AND sl.deleted_at IS NULL \
           AND ($3::uuid IS NULL OR l.staff_user_id = $3::uuid) \
         ORDER BY sl.session_starts_at, sl.id",
    )
    .bind(run_id)
    .bind(center_id)
    .bind(only_staff_user_id)
    .fetch_all(&state.pool)
    .await?;
    let mut by_line: BTreeMap<String, Vec<PayrollSessionLine>> = BTreeMap::new();
    for row in &session_rows {
        let line_id: String = row.try_get("line_id")?;
        by_line
            .entry(line_id)
            .or_default()
            .push(PayrollSessionLine {
                id: row.try_get("id")?,
                teacher_attendance_id: row.try_get("teacher_attendance_id")?,
                session_id: row.try_get("session_id")?,
                class_id: row.try_get("class_id")?,
                class_code: row.try_get("class_code")?,
                class_name: row.try_get("class_name")?,
                staff_role: row.try_get("staff_role")?,
                is_substitute: row.try_get("is_substitute")?,
                session_starts_at: row.try_get("session_starts_at")?,
                session_ends_at: row.try_get("session_ends_at")?,
                check_in_at: row.try_get("check_in_at")?,
                check_out_at: row.try_get("check_out_at")?,
                actual_minutes: row.try_get::<i32, _>("actual_minutes")?.into(),
                is_overtime: row.try_get("is_overtime")?,
                late_minutes: row.try_get::<i32, _>("late_minutes")?.into(),
                amount_vnd: row.try_get("amount_vnd")?,
                late_penalty_vnd: row.try_get("late_penalty_vnd")?,
            });
    }
    for line in &mut lines {
        if let Some(sessions) = by_line.remove(&line.id) {
            line.sessions = sessions;
        }
    }
    Ok(lines)
}

// ---------------------------------------------------------------------
// Endpoints: salary grades
// ---------------------------------------------------------------------

/// `GET /api/v1/salary-grades` — grade list in scope.
#[utoipa::path(
    get,
    path = "/api/v1/salary-grades",
    tag = "payroll",
    description = "List salary grades of the caller's center, newest first, paginated page/perPage (default 20, max 100), filtered by isActive and free-text q over code and name. SUPER_ADMIN/ACADEMIC_MANAGER see every grade; TEACHER/TA see only the grade assigned to themself (RBAC matrix 3.7). Money is integer VND, multiplier/KPI terms are basis points. Requires permission salary-grades:read.",
    params(ListSalaryGradesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of salary grades", body = Envelope<Vec<SalaryGrade>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_salary_grades(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListSalaryGradesQuery>,
) -> Result<Json<Envelope<Vec<SalaryGrade>>>, ApiError> {
    let (caller, center_id, roles) =
        require_payroll(&state, &headers, "salary-grades:read", &READ_ROLES).await?;
    let own_only = if is_manager(&roles) {
        None
    } else {
        Some(caller.user_id().to_string())
    };
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "g.center_id = $1::uuid AND g.deleted_at IS NULL \
         AND ($2::boolean IS NULL OR g.is_active = $2) \
         AND ($3::text IS NULL \
              OR g.code ILIKE '%' || $3 || '%' \
              OR g.name ILIKE '%' || $3 || '%') \
         AND ($4::uuid IS NULL OR EXISTS ( \
              SELECT 1 FROM teacher_salary_grades a \
              WHERE a.salary_grade_id = g.id \
                AND a.staff_user_id = $4::uuid \
                AND a.deleted_at IS NULL))";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM salary_grades g WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(query.is_active)
    .bind(search.as_deref())
    .bind(own_only.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {GRADE_COLUMNS} FROM salary_grades g \
         WHERE {scope} \
         ORDER BY g.created_at DESC, g.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(query.is_active)
    .bind(search.as_deref())
    .bind(own_only.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut grades = Vec::with_capacity(rows.len());
    for row in &rows {
        grades.push(grade_from_row(row)?);
    }
    Ok(Envelope::paged(grades, page_meta(page, per_page, total)))
}

/// `POST /api/v1/salary-grades` — create one grade.
#[utoipa::path(
    post,
    path = "/api/v1/salary-grades",
    tag = "payroll",
    description = "Create a salary grade for the caller's center: code (3-50 characters, normalized to upper-case, unique among live grades of the center, a duplicate answers 409 SALARY_GRADE_CODE_ALREADY_EXISTS), name, baseHourlyRateVnd (integer VND per teaching hour), overtimeMultiplierBp (10000-30000, default 10000), kpiBonusRateBp (0-10000, default 0), latePenaltyPerMinuteVnd (default 0) and the isActive switch. Requires permission salary-grades:create (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = SalaryGradeRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created salary grade", body = Envelope<SalaryGrade>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_salary_grade(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SalaryGradeRequest>,
) -> Result<(StatusCode, Json<Envelope<SalaryGrade>>), ApiError> {
    let (caller, center_id, _roles) =
        require_payroll(&state, &headers, "salary-grades:create", &MANAGER_ROLES).await?;
    let terms = validate_grade(&body, None)?;
    let mut tx = state.pool.begin().await?;
    let inserted = sqlx::query_scalar(
        "INSERT INTO salary_grades \
             (center_id, code, name, base_hourly_rate_vnd, \
              overtime_multiplier_bp, kpi_bonus_rate_bp, \
              late_penalty_per_minute_vnd, is_active, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, \
                 $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&terms.code)
    .bind(&terms.name)
    .bind(terms.base_hourly_rate_vnd)
    .bind(i32::try_from(terms.overtime_multiplier_bp).unwrap_or(10_000))
    .bind(i32::try_from(terms.kpi_bonus_rate_bp).unwrap_or(0))
    .bind(terms.late_penalty_per_minute_vnd)
    .bind(terms.is_active)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await;
    let grade_id: String = match inserted {
        Ok(id) => id,
        Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "SALARY_GRADE_CODE_ALREADY_EXISTS",
                "A live salary grade with this code already exists in the center.",
            ));
        }
        Err(error) => return Err(error.into()),
    };
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "salary_grade.created",
        "salary_grade",
        &grade_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_grade(&state, &center_id, &grade_id).await?),
    ))
}

/// `PUT /api/v1/salary-grades/{id}` — full update.
#[utoipa::path(
    put,
    path = "/api/v1/salary-grades/{id}",
    tag = "payroll",
    description = "Fully update a salary grade, including the isActive switch (deactivating excludes its teachers from the next generated run, reported in skippedStaff). The code cannot change. Editing a grade never rewrites generated payroll runs: their lines snapshot the terms. A grade outside the center answers SALARY_GRADE_NOT_FOUND. Requires permission salary-grades:update (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Salary grade id (UUID)")),
    request_body = SalaryGradeRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated salary grade", body = Envelope<SalaryGrade>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_salary_grade(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(grade_id): Path<String>,
    Json(body): Json<SalaryGradeRequest>,
) -> Result<Json<Envelope<SalaryGrade>>, ApiError> {
    let (caller, center_id, _roles) =
        require_payroll(&state, &headers, "salary-grades:update", &MANAGER_ROLES).await?;
    let current = load_grade(&state, &center_id, &grade_id).await?;
    let terms = validate_grade(&body, Some(&current.code))?;
    let mut tx = state.pool.begin().await?;
    let updated = sqlx::query(
        "UPDATE salary_grades \
         SET name = $3, base_hourly_rate_vnd = $4, \
             overtime_multiplier_bp = $5, kpi_bonus_rate_bp = $6, \
             late_penalty_per_minute_vnd = $7, is_active = $8, \
             updated_at = now(), updated_by = $9::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&grade_id)
    .bind(&center_id)
    .bind(&terms.name)
    .bind(terms.base_hourly_rate_vnd)
    .bind(i32::try_from(terms.overtime_multiplier_bp).unwrap_or(10_000))
    .bind(i32::try_from(terms.kpi_bonus_rate_bp).unwrap_or(0))
    .bind(terms.late_penalty_per_minute_vnd)
    .bind(terms.is_active)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(grade_not_found());
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "salary_grade.updated",
        "salary_grade",
        &grade_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_grade(&state, &center_id, &grade_id).await?,
    ))
}

/// `DELETE /api/v1/salary-grades/{id}` — soft delete.
#[utoipa::path(
    delete,
    path = "/api/v1/salary-grades/{id}",
    tag = "payroll",
    description = "Soft-delete a salary grade: its code can be created again and generated payroll lines keep their snapshotted terms. A grade still assigned to teachers answers 409 SALARY_GRADE_IN_USE; reassign those teachers first. Requires permission salary-grades:delete (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Salary grade id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Deleted salary grade", body = Envelope<SalaryGrade>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_salary_grade(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(grade_id): Path<String>,
) -> Result<Json<Envelope<SalaryGrade>>, ApiError> {
    let (caller, center_id, _roles) =
        require_payroll(&state, &headers, "salary-grades:delete", &MANAGER_ROLES).await?;
    let current = load_grade(&state, &center_id, &grade_id).await?;
    if current.assigned_staff_count > 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "SALARY_GRADE_IN_USE",
            "Salary grade is still assigned to teachers; reassign them first.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    let deleted = sqlx::query(
        "UPDATE salary_grades \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
           AND NOT EXISTS (SELECT 1 FROM teacher_salary_grades a \
                 WHERE a.salary_grade_id = salary_grades.id \
                   AND a.deleted_at IS NULL)",
    )
    .bind(&grade_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if deleted.rows_affected() == 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "SALARY_GRADE_IN_USE",
            "Salary grade is still assigned to teachers; reassign them first.",
        ));
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "salary_grade.deleted",
        "salary_grade",
        &grade_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(current))
}

const ASSIGNMENT_COLUMNS: &str = "u.id::text AS staff_user_id, \
     u.full_name AS staff_name, \
     COALESCE((SELECT array_agg(r.code ORDER BY r.code) \
        FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
        WHERE ur.user_id = u.id \
          AND r.code IN ('TEACHER', 'TA')), ARRAY[]::text[]) \
        AS staff_roles, \
     a.salary_grade_id::text AS salary_grade_id, \
     g.code AS grade_code, g.name AS grade_name, \
     g.base_hourly_rate_vnd, \
     a.updated_at::text AS updated_at";

const ASSIGNMENT_FROM: &str = "FROM users u \
     LEFT JOIN teacher_salary_grades a \
       ON a.staff_user_id = u.id AND a.center_id = u.center_id \
      AND a.deleted_at IS NULL \
     LEFT JOIN salary_grades g \
       ON g.id = a.salary_grade_id AND g.deleted_at IS NULL";

fn assignment_from_row(row: &sqlx::postgres::PgRow) -> Result<SalaryGradeAssignment, ApiError> {
    Ok(SalaryGradeAssignment {
        staff_user_id: row.try_get("staff_user_id")?,
        staff_name: row.try_get("staff_name")?,
        staff_roles: row.try_get("staff_roles")?,
        salary_grade_id: row.try_get("salary_grade_id")?,
        grade_code: row.try_get("grade_code")?,
        grade_name: row.try_get("grade_name")?,
        base_hourly_rate_vnd: row.try_get("base_hourly_rate_vnd")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// `GET /api/v1/salary-grades/assignments` — who has
/// which grade (managers: every teacher/TA of the center,
/// including unassigned; teacher/TA: only themself).
#[utoipa::path(
    get,
    path = "/api/v1/salary-grades/assignments",
    tag = "payroll",
    description = "List teachers/TAs of the center with their assigned salary grade (grade fields null while unassigned), name order, paginated page/perPage (default 20, max 100), filtered by free-text q over staff name and email. SUPER_ADMIN/ACADEMIC_MANAGER see everyone; TEACHER/TA see only themself. Requires permission salary-grades:read.",
    params(ListAssignmentsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of grade assignments", body = Envelope<Vec<SalaryGradeAssignment>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_salary_grade_assignments(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListAssignmentsQuery>,
) -> Result<Json<Envelope<Vec<SalaryGradeAssignment>>>, ApiError> {
    let (caller, center_id, roles) =
        require_payroll(&state, &headers, "salary-grades:read", &READ_ROLES).await?;
    let own_only = if is_manager(&roles) {
        None
    } else {
        Some(caller.user_id().to_string())
    };
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "u.center_id = $1::uuid AND u.status = 'active' \
         AND EXISTS (SELECT 1 FROM user_roles ur \
              JOIN roles r ON r.id = ur.role_id \
              WHERE ur.user_id = u.id \
                AND r.code IN ('TEACHER', 'TA')) \
         AND ($2::text IS NULL \
              OR u.full_name ILIKE '%' || $2 || '%' \
              OR u.email ILIKE '%' || $2 || '%') \
         AND ($3::uuid IS NULL OR u.id = $3::uuid)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) {ASSIGNMENT_FROM} WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(own_only.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ASSIGNMENT_COLUMNS} {ASSIGNMENT_FROM} \
         WHERE {scope} \
         ORDER BY u.full_name, u.id \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(own_only.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut assignments = Vec::with_capacity(rows.len());
    for row in &rows {
        assignments.push(assignment_from_row(row)?);
    }
    Ok(Envelope::paged(
        assignments,
        page_meta(page, per_page, total),
    ))
}

/// `PUT /api/v1/salary-grades/assignments/{staffUserId}` —
/// assign (or reassign) one teacher/TA's grade.
#[utoipa::path(
    put,
    path = "/api/v1/salary-grades/assignments/{staffUserId}",
    tag = "payroll",
    description = "Assign an active salary grade to one active TEACHER/TA of the center, replacing any previous assignment; the next generated run uses the new grade, generated runs keep their snapshot. A staff member outside the center or without a TEACHER/TA role answers USER_NOT_FOUND, an unknown or inactive grade SALARY_GRADE_NOT_FOUND. Requires permission salary-grades:update (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("staffUserId" = String, Path, description = "Teacher/TA user id (UUID)")),
    request_body = AssignSalaryGradeRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated grade assignment", body = Envelope<SalaryGradeAssignment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn assign_salary_grade(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(staff_user_id): Path<String>,
    Json(body): Json<AssignSalaryGradeRequest>,
) -> Result<Json<Envelope<SalaryGradeAssignment>>, ApiError> {
    let (caller, center_id, _roles) =
        require_payroll(&state, &headers, "salary-grades:update", &MANAGER_ROLES).await?;
    if uuid::Uuid::parse_str(&staff_user_id).is_err() {
        return Err(user_not_found());
    }
    let staff_known: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users u \
           WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
             AND u.status = 'active' \
             AND EXISTS (SELECT 1 FROM user_roles ur \
                  JOIN roles r ON r.id = ur.role_id \
                  WHERE ur.user_id = u.id \
                    AND r.code IN ('TEACHER', 'TA')))",
    )
    .bind(&staff_user_id)
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    if !staff_known {
        return Err(user_not_found());
    }
    let grade = load_grade(&state, &center_id, &body.salary_grade_id).await?;
    if !grade.is_active {
        return Err(grade_not_found());
    }
    let mut tx = state.pool.begin().await?;
    // One live assignment per staff member: update it in
    // place when present, insert otherwise. The partial
    // unique index backstops a concurrent first assign.
    let updated = sqlx::query(
        "UPDATE teacher_salary_grades \
         SET salary_grade_id = $3::uuid, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE center_id = $1::uuid \
           AND staff_user_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .bind(&staff_user_id)
    .bind(&grade.id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        sqlx::query(
            "INSERT INTO teacher_salary_grades \
                 (center_id, staff_user_id, salary_grade_id, \
                  created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, \
                     $4::uuid, $4::uuid)",
        )
        .bind(&center_id)
        .bind(&staff_user_id)
        .bind(&grade.id)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "salary_grade.assigned",
        "user",
        &staff_user_id,
    )
    .await?;
    tx.commit().await?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ASSIGNMENT_COLUMNS} {ASSIGNMENT_FROM} \
         WHERE u.id = $1::uuid AND u.center_id = $2::uuid"
    )))
    .bind(&staff_user_id)
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    Ok(Envelope::ok(assignment_from_row(&row)?))
}

// ---------------------------------------------------------------------
// Endpoints: payroll runs
// ---------------------------------------------------------------------

/// One timesheet row of the generation month with the
/// staff member's current grade terms, if any.
struct AttendanceRow {
    attendance_id: String,
    staff_user_id: String,
    staff_name: String,
    staff_role: String,
    session_id: String,
    class_id: String,
    class_code: String,
    class_name: String,
    is_substitute: bool,
    session_starts_at: String,
    session_ends_at: String,
    check_in_at: String,
    check_out_at: Option<String>,
    late_minutes: i64,
    actual_minutes: Option<i64>,
    iso_weekday: i64,
    local_start_hour: i64,
    grade_id: Option<String>,
    grade_code: Option<String>,
    grade_name: Option<String>,
    base_hourly_rate_vnd: Option<i64>,
    overtime_multiplier_bp: Option<i64>,
    kpi_bonus_rate_bp: Option<i64>,
    late_penalty_per_minute_vnd: Option<i64>,
}

/// A computed payslip line ready to insert, with its
/// session lines.
struct ComputedLine {
    staff_user_id: String,
    staff_name: String,
    grade_id: String,
    grade_code: String,
    grade_name: String,
    base_hourly_rate_vnd: i64,
    overtime_multiplier_bp: i64,
    kpi_bonus_rate_bp: i64,
    late_penalty_per_minute_vnd: i64,
    total_minutes: i64,
    overtime_minutes: i64,
    late_minutes: i64,
    feedback_average_x100: Option<i64>,
    feedback_count: i64,
    base_amount_vnd: i64,
    kpi_bonus_vnd: i64,
    late_penalty_vnd: i64,
    sessions: Vec<ComputedSession>,
}

struct ComputedSession {
    attendance_id: String,
    session_id: String,
    class_id: String,
    class_code: String,
    class_name: String,
    staff_role: String,
    is_substitute: bool,
    session_starts_at: String,
    session_ends_at: String,
    check_in_at: String,
    check_out_at: String,
    actual_minutes: i64,
    is_overtime: bool,
    late_minutes: i64,
    amount_vnd: i64,
    late_penalty_vnd: i64,
}

/// Pure generation core: groups the month's timesheet
/// rows per staff member, computes every amount and
/// reports who was left out and why. Kept separate from
/// SQL so the money rules are unit-tested directly.
fn compute_payroll(
    rows: Vec<AttendanceRow>,
    feedback: &BTreeMap<String, (i64, i64)>,
) -> (Vec<ComputedLine>, Vec<SkippedStaff>) {
    let mut by_staff: BTreeMap<String, Vec<AttendanceRow>> = BTreeMap::new();
    for row in rows {
        by_staff
            .entry(row.staff_user_id.clone())
            .or_default()
            .push(row);
    }
    let mut lines = Vec::new();
    let mut skipped = Vec::new();
    for (staff_user_id, staff_rows) in by_staff {
        let staff_name = staff_rows
            .first()
            .map_or_else(String::new, |row| row.staff_name.clone());
        // Grade terms come from the assignment join; every
        // row of one staff member carries the same grade.
        let grade = staff_rows.iter().find_map(|row| {
            match (
                &row.grade_id,
                &row.grade_code,
                &row.grade_name,
                row.base_hourly_rate_vnd,
                row.overtime_multiplier_bp,
                row.kpi_bonus_rate_bp,
                row.late_penalty_per_minute_vnd,
            ) {
                (
                    Some(id),
                    Some(code),
                    Some(name),
                    Some(rate),
                    Some(multiplier),
                    Some(kpi_rate),
                    Some(late_per_minute),
                ) => Some((
                    id.clone(),
                    code.clone(),
                    name.clone(),
                    rate,
                    multiplier,
                    kpi_rate,
                    late_per_minute,
                )),
                _ => None,
            }
        });
        let Some((
            grade_id,
            grade_code,
            grade_name,
            base_hourly_rate_vnd,
            overtime_multiplier_bp,
            kpi_bonus_rate_bp,
            late_penalty_per_minute_vnd,
        )) = grade
        else {
            skipped.push(SkippedStaff {
                staff_user_id,
                staff_name,
                reason: "missing_salary_grade".to_string(),
                session_count: i64::try_from(staff_rows.len()).unwrap_or(i64::MAX),
            });
            continue;
        };
        let mut sessions = Vec::new();
        let mut incomplete = 0_i64;
        for row in staff_rows {
            let (Some(actual_minutes), Some(check_out_at)) =
                (row.actual_minutes, row.check_out_at.clone())
            else {
                incomplete += 1;
                continue;
            };
            let overtime = is_overtime_session(row.iso_weekday, row.local_start_hour);
            let amount = session_amount_vnd(
                actual_minutes,
                base_hourly_rate_vnd,
                if overtime {
                    overtime_multiplier_bp
                } else {
                    10_000
                },
            );
            let penalty = late_penalty_vnd(row.late_minutes, late_penalty_per_minute_vnd, amount);
            sessions.push(ComputedSession {
                attendance_id: row.attendance_id,
                session_id: row.session_id,
                class_id: row.class_id,
                class_code: row.class_code,
                class_name: row.class_name,
                staff_role: row.staff_role,
                is_substitute: row.is_substitute,
                session_starts_at: row.session_starts_at,
                session_ends_at: row.session_ends_at,
                check_in_at: row.check_in_at,
                check_out_at,
                actual_minutes,
                is_overtime: overtime,
                late_minutes: row.late_minutes,
                amount_vnd: amount,
                late_penalty_vnd: penalty,
            });
        }
        if incomplete > 0 {
            skipped.push(SkippedStaff {
                staff_user_id: staff_user_id.clone(),
                staff_name: staff_name.clone(),
                reason: "incomplete_check_out".to_string(),
                session_count: incomplete,
            });
        }
        if sessions.is_empty() {
            continue;
        }
        let base_amount_vnd: i64 = sessions.iter().map(|s| s.amount_vnd).sum();
        let late_penalty_total: i64 = sessions.iter().map(|s| s.late_penalty_vnd).sum();
        let (rating_sum, rating_count) = feedback.get(&staff_user_id).copied().unwrap_or((0, 0));
        let average = feedback_average_x100(rating_sum, rating_count);
        lines.push(ComputedLine {
            staff_user_id,
            staff_name,
            grade_id,
            grade_code,
            grade_name,
            base_hourly_rate_vnd,
            overtime_multiplier_bp,
            kpi_bonus_rate_bp,
            late_penalty_per_minute_vnd,
            total_minutes: sessions.iter().map(|s| s.actual_minutes).sum(),
            overtime_minutes: sessions
                .iter()
                .filter(|s| s.is_overtime)
                .map(|s| s.actual_minutes)
                .sum(),
            late_minutes: sessions.iter().map(|s| s.late_minutes).sum(),
            feedback_average_x100: average,
            feedback_count: rating_count,
            base_amount_vnd,
            kpi_bonus_vnd: kpi_bonus_vnd(base_amount_vnd, kpi_bonus_rate_bp, average),
            late_penalty_vnd: late_penalty_total,
            sessions,
        });
    }
    lines.sort_by(|a, b| a.staff_name.cmp(&b.staff_name));
    skipped.sort_by(|a, b| {
        a.staff_name
            .cmp(&b.staff_name)
            .then_with(|| a.reason.cmp(&b.reason))
    });
    (lines, skipped)
}

/// `POST /api/v1/payrolls/generate` — generate the
/// monthly draft run from the timesheet.
#[utoipa::path(
    post,
    path = "/api/v1/payrolls/generate",
    tag = "payroll",
    description = "Generate the draft payroll run for one month (periodYear/periodMonth, Asia/Ho_Chi_Minh; a future month is refused) from the teacher_attendance timesheet: every checked-out session starting in the month, substitute sessions included, is paid at the staff member's assigned grade (evening/weekend sessions at the overtime multiplier), minus the per-minute late penalty capped at the session amount, plus the KPI bonus when the month's average session feedback reaches 4.5 stars. Each payslip line snapshots the grade terms and each session line points back at its attendance row. Staff without an active grade and sessions without check-out are left out and reported in skippedStaff. One live run per center and month; generating again answers 409 PAYROLL_ALREADY_GENERATED (delete the draft first to regenerate). Requires permission payrolls:generate (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = GeneratePayrollRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Generated draft payroll run with lines", body = Envelope<PayrollRunDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn generate_payroll(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<GeneratePayrollRequest>,
) -> Result<(StatusCode, Json<Envelope<PayrollRunDetail>>), ApiError> {
    let (caller, center_id, _roles) =
        require_payroll(&state, &headers, "payrolls:generate", &MANAGER_ROLES).await?;
    if !(2000..=2100).contains(&body.period_year) || !(1..=12).contains(&body.period_month) {
        return Err(ApiError::validation(
            "periodYear/periodMonth must name a real month.",
        ));
    }
    let is_future: bool = sqlx::query_scalar(
        "SELECT make_date($1::int, $2::int, 1) \
              > date_trunc('month', now() AT TIME ZONE $3)::date",
    )
    .bind(i32::try_from(body.period_year).unwrap_or(0))
    .bind(i32::try_from(body.period_month).unwrap_or(0))
    .bind(PAYROLL_TIMEZONE)
    .fetch_one(&state.pool)
    .await?;
    if is_future {
        return Err(ApiError::validation(
            "periodYear/periodMonth cannot be a future month.",
        ));
    }
    let existing: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM payroll_runs \
           WHERE center_id = $1::uuid AND period_year = $2 \
             AND period_month = $3 AND deleted_at IS NULL)",
    )
    .bind(&center_id)
    .bind(i32::try_from(body.period_year).unwrap_or(0))
    .bind(i32::try_from(body.period_month).unwrap_or(0))
    .fetch_one(&state.pool)
    .await?;
    if existing {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "PAYROLL_ALREADY_GENERATED",
            "A payroll run already exists for this month; delete the draft to regenerate.",
        ));
    }
    // The month's timesheet with each staff member's
    // current active grade. Local month bounds come from
    // the session start in the payroll timezone.
    let rows = sqlx::query(
        "SELECT ta.id::text AS attendance_id, \
                ta.staff_user_id::text AS staff_user_id, \
                u.full_name AS staff_name, ta.staff_role, \
                ta.session_id::text AS session_id, \
                ta.class_id::text AS class_id, \
                c.code AS class_code, c.name AS class_name, \
                EXISTS (SELECT 1 FROM substitute_requests sr \
                  WHERE sr.session_id = ta.session_id \
                    AND sr.center_id = ta.center_id \
                    AND sr.status = 'approved' \
                    AND sr.substitute_teacher_id = ta.staff_user_id \
                    AND sr.deleted_at IS NULL) AS is_substitute, \
                s.starts_at::text AS session_starts_at, \
                s.ends_at::text AS session_ends_at, \
                ta.check_in_at::text AS check_in_at, \
                ta.check_out_at::text AS check_out_at, \
                ta.late_minutes, ta.actual_duration_minutes, \
                extract(isodow FROM s.starts_at AT TIME ZONE $4)::int \
                    AS iso_weekday, \
                extract(hour FROM s.starts_at AT TIME ZONE $4)::int \
                    AS local_start_hour, \
                g.id::text AS grade_id, g.code AS grade_code, \
                g.name AS grade_name, g.base_hourly_rate_vnd, \
                g.overtime_multiplier_bp, g.kpi_bonus_rate_bp, \
                g.late_penalty_per_minute_vnd \
         FROM teacher_attendance ta \
         JOIN class_sessions s ON s.id = ta.session_id \
         JOIN classes c ON c.id = ta.class_id \
         JOIN users u ON u.id = ta.staff_user_id \
         LEFT JOIN teacher_salary_grades a \
           ON a.staff_user_id = ta.staff_user_id \
          AND a.center_id = ta.center_id AND a.deleted_at IS NULL \
         LEFT JOIN salary_grades g \
           ON g.id = a.salary_grade_id AND g.deleted_at IS NULL \
          AND g.is_active \
         WHERE ta.center_id = $1::uuid AND ta.deleted_at IS NULL \
           AND s.deleted_at IS NULL AND s.status <> 'cancelled' \
           AND (s.starts_at AT TIME ZONE $4) \
               >= make_timestamp($2::int, $3::int, 1, 0, 0, 0) \
           AND (s.starts_at AT TIME ZONE $4) \
               < make_timestamp($2::int, $3::int, 1, 0, 0, 0) \
                 + interval '1 month' \
         ORDER BY u.full_name, s.starts_at, ta.id",
    )
    .bind(&center_id)
    .bind(i32::try_from(body.period_year).unwrap_or(0))
    .bind(i32::try_from(body.period_month).unwrap_or(0))
    .bind(PAYROLL_TIMEZONE)
    .fetch_all(&state.pool)
    .await?;
    let mut attendance_rows = Vec::with_capacity(rows.len());
    for row in &rows {
        attendance_rows.push(AttendanceRow {
            attendance_id: row.try_get("attendance_id")?,
            staff_user_id: row.try_get("staff_user_id")?,
            staff_name: row.try_get("staff_name")?,
            staff_role: row.try_get("staff_role")?,
            session_id: row.try_get("session_id")?,
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            is_substitute: row.try_get("is_substitute")?,
            session_starts_at: row.try_get("session_starts_at")?,
            session_ends_at: row.try_get("session_ends_at")?,
            check_in_at: row.try_get("check_in_at")?,
            check_out_at: row.try_get("check_out_at")?,
            late_minutes: row.try_get::<i32, _>("late_minutes")?.into(),
            actual_minutes: row
                .try_get::<Option<i32>, _>("actual_duration_minutes")?
                .map(i64::from),
            iso_weekday: row.try_get::<i32, _>("iso_weekday")?.into(),
            local_start_hour: row.try_get::<i32, _>("local_start_hour")?.into(),
            grade_id: row.try_get("grade_id")?,
            grade_code: row.try_get("grade_code")?,
            grade_name: row.try_get("grade_name")?,
            base_hourly_rate_vnd: row.try_get("base_hourly_rate_vnd")?,
            overtime_multiplier_bp: row
                .try_get::<Option<i32>, _>("overtime_multiplier_bp")?
                .map(i64::from),
            kpi_bonus_rate_bp: row
                .try_get::<Option<i32>, _>("kpi_bonus_rate_bp")?
                .map(i64::from),
            late_penalty_per_minute_vnd: row.try_get("late_penalty_per_minute_vnd")?,
        });
    }
    // Month feedback per staff member, over sessions they
    // taught (teacher role, checked out) in the period.
    let feedback_rows = sqlx::query(
        "SELECT ta.staff_user_id::text AS staff_user_id, \
                COALESCE(sum(f.rating), 0)::bigint AS rating_sum, \
                count(*)::bigint AS rating_count \
         FROM session_feedback f \
         JOIN teacher_attendance ta \
           ON ta.session_id = f.session_id \
          AND ta.center_id = f.center_id \
          AND ta.staff_role = 'teacher' \
          AND ta.deleted_at IS NULL \
          AND ta.actual_duration_minutes IS NOT NULL \
         JOIN class_sessions s ON s.id = f.session_id \
         WHERE f.center_id = $1::uuid AND f.deleted_at IS NULL \
           AND s.deleted_at IS NULL AND s.status <> 'cancelled' \
           AND (s.starts_at AT TIME ZONE $4) \
               >= make_timestamp($2::int, $3::int, 1, 0, 0, 0) \
           AND (s.starts_at AT TIME ZONE $4) \
               < make_timestamp($2::int, $3::int, 1, 0, 0, 0) \
                 + interval '1 month' \
         GROUP BY ta.staff_user_id",
    )
    .bind(&center_id)
    .bind(i32::try_from(body.period_year).unwrap_or(0))
    .bind(i32::try_from(body.period_month).unwrap_or(0))
    .bind(PAYROLL_TIMEZONE)
    .fetch_all(&state.pool)
    .await?;
    let mut feedback: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for row in &feedback_rows {
        feedback.insert(
            row.try_get("staff_user_id")?,
            (row.try_get("rating_sum")?, row.try_get("rating_count")?),
        );
    }
    let (lines, skipped) = compute_payroll(attendance_rows, &feedback);
    let teacher_count = i64::try_from(lines.len()).unwrap_or(i64::MAX);
    let session_count: i64 = lines
        .iter()
        .map(|line| i64::try_from(line.sessions.len()).unwrap_or(0))
        .sum();
    let total_base: i64 = lines.iter().map(|line| line.base_amount_vnd).sum();
    let total_kpi: i64 = lines.iter().map(|line| line.kpi_bonus_vnd).sum();
    let total_penalty: i64 = lines.iter().map(|line| line.late_penalty_vnd).sum();
    let total_net = total_base + total_kpi - total_penalty;
    let skipped_json = serde_json::to_string(&skipped).unwrap_or_else(|_| "[]".to_string());

    let mut tx = state.pool.begin().await?;
    let inserted = sqlx::query_scalar(
        "INSERT INTO payroll_runs \
             (center_id, period_year, period_month, status, \
              generated_by, teacher_count, session_count, \
              total_base_vnd, total_kpi_bonus_vnd, \
              total_late_penalty_vnd, total_allowance_vnd, \
              total_net_vnd, skipped_staff, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, 'draft', $4::uuid, $5, $6, \
                 $7, $8, $9, 0, $10, $11::jsonb, $4::uuid, $4::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(i32::try_from(body.period_year).unwrap_or(0))
    .bind(i32::try_from(body.period_month).unwrap_or(0))
    .bind(caller.user_id())
    .bind(i32::try_from(teacher_count).unwrap_or(i32::MAX))
    .bind(i32::try_from(session_count).unwrap_or(i32::MAX))
    .bind(total_base)
    .bind(total_kpi)
    .bind(total_penalty)
    .bind(total_net)
    .bind(skipped_json)
    .fetch_one(&mut *tx)
    .await;
    let run_id: String = match inserted {
        Ok(id) => id,
        Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "PAYROLL_ALREADY_GENERATED",
                "A payroll run already exists for this month; delete the draft to regenerate.",
            ));
        }
        Err(error) => return Err(error.into()),
    };
    for line in &lines {
        let line_id: String = sqlx::query_scalar(
            "INSERT INTO payroll_lines \
                 (center_id, run_id, staff_user_id, staff_name, \
                  salary_grade_id, grade_code, grade_name, \
                  base_hourly_rate_vnd, overtime_multiplier_bp, \
                  kpi_bonus_rate_bp, late_penalty_per_minute_vnd, \
                  session_count, total_minutes, overtime_minutes, \
                  late_minutes, feedback_average_x100, \
                  feedback_count, base_amount_vnd, kpi_bonus_vnd, \
                  late_penalty_vnd, allowance_vnd, net_amount_vnd, \
                  created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid, \
                     $6, $7, $8, $9, $10, $11, $12, $13, $14, \
                     $15, $16, $17, $18, $19, $20, 0, $21, \
                     $22::uuid, $22::uuid) \
             RETURNING id::text",
        )
        .bind(&center_id)
        .bind(&run_id)
        .bind(&line.staff_user_id)
        .bind(&line.staff_name)
        .bind(&line.grade_id)
        .bind(&line.grade_code)
        .bind(&line.grade_name)
        .bind(line.base_hourly_rate_vnd)
        .bind(i32::try_from(line.overtime_multiplier_bp).unwrap_or(10_000))
        .bind(i32::try_from(line.kpi_bonus_rate_bp).unwrap_or(0))
        .bind(line.late_penalty_per_minute_vnd)
        .bind(i32::try_from(line.sessions.len()).unwrap_or(i32::MAX))
        .bind(i32::try_from(line.total_minutes).unwrap_or(i32::MAX))
        .bind(i32::try_from(line.overtime_minutes).unwrap_or(i32::MAX))
        .bind(i32::try_from(line.late_minutes).unwrap_or(i32::MAX))
        .bind(
            line.feedback_average_x100
                .map(|value| i32::try_from(value).unwrap_or(0)),
        )
        .bind(i32::try_from(line.feedback_count).unwrap_or(i32::MAX))
        .bind(line.base_amount_vnd)
        .bind(line.kpi_bonus_vnd)
        .bind(line.late_penalty_vnd)
        .bind(line.base_amount_vnd + line.kpi_bonus_vnd - line.late_penalty_vnd)
        .bind(caller.user_id())
        .fetch_one(&mut *tx)
        .await?;
        for session in &line.sessions {
            sqlx::query(
                "INSERT INTO payroll_session_lines \
                     (center_id, run_id, line_id, \
                      teacher_attendance_id, session_id, class_id, \
                      class_code, class_name, staff_role, \
                      is_substitute, session_starts_at, \
                      session_ends_at, check_in_at, check_out_at, \
                      actual_minutes, is_overtime, late_minutes, \
                      amount_vnd, late_penalty_vnd, \
                      created_by, updated_by) \
                 VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, \
                         $5::uuid, $6::uuid, $7, $8, $9, $10, \
                         $11::timestamptz, $12::timestamptz, \
                         $13::timestamptz, $14::timestamptz, \
                         $15, $16, $17, $18, $19, \
                         $20::uuid, $20::uuid)",
            )
            .bind(&center_id)
            .bind(&run_id)
            .bind(&line_id)
            .bind(&session.attendance_id)
            .bind(&session.session_id)
            .bind(&session.class_id)
            .bind(&session.class_code)
            .bind(&session.class_name)
            .bind(&session.staff_role)
            .bind(session.is_substitute)
            .bind(&session.session_starts_at)
            .bind(&session.session_ends_at)
            .bind(&session.check_in_at)
            .bind(&session.check_out_at)
            .bind(i32::try_from(session.actual_minutes).unwrap_or(i32::MAX))
            .bind(session.is_overtime)
            .bind(i32::try_from(session.late_minutes).unwrap_or(i32::MAX))
            .bind(session.amount_vnd)
            .bind(session.late_penalty_vnd)
            .bind(caller.user_id())
            .execute(&mut *tx)
            .await?;
        }
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "payroll.generated",
        "payroll_run",
        &run_id,
    )
    .await?;
    tx.commit().await?;
    let run = load_run(&state, &center_id, &run_id).await?;
    let detail_lines = load_run_lines(&state, &center_id, &run_id, None).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(PayrollRunDetail {
            run,
            lines: detail_lines,
        }),
    ))
}

/// `GET /api/v1/payrolls` — run list (managers only;
/// teachers use `my-payslips`).
#[utoipa::path(
    get,
    path = "/api/v1/payrolls",
    tag = "payroll",
    description = "List payroll runs of the caller's center, newest period first, paginated page/perPage (default 20, max 100), filtered by status (draft/approved/paid) and periodYear. Managers only: a teacher/TA reads their own published payslips through GET /api/v1/payrolls/my-payslips, never the whole run. Requires permission payrolls:read.",
    params(ListPayrollsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of payroll runs", body = Envelope<Vec<PayrollRun>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_payrolls(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPayrollsQuery>,
) -> Result<Json<Envelope<Vec<PayrollRun>>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_payroll(&state, &headers, "payrolls:read", &MANAGER_ROLES).await?;
    if let Some(status) = query.status.as_deref() {
        if !PAYROLL_STATUSES.contains(&status) {
            return Err(ApiError::validation(
                "status must be draft, approved or paid.",
            ));
        }
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "r.center_id = $1::uuid AND r.deleted_at IS NULL \
         AND ($2::text IS NULL OR r.status = $2) \
         AND ($3::int IS NULL OR r.period_year = $3)";
    let period_year = query
        .period_year
        .map(|year| i32::try_from(year).unwrap_or(0));
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM payroll_runs r WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(period_year)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} {RUN_FROM} \
         WHERE {scope} \
         ORDER BY r.period_year DESC, r.period_month DESC, r.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(period_year)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut runs = Vec::with_capacity(rows.len());
    for row in &rows {
        runs.push(run_from_row(row)?);
    }
    Ok(Envelope::paged(runs, page_meta(page, per_page, total)))
}

/// `GET /api/v1/payrolls/my-payslips` — the caller's own
/// published payslips.
#[utoipa::path(
    get,
    path = "/api/v1/payrolls/my-payslips",
    tag = "payroll",
    description = "The caller's own payslip lines from approved or paid runs of their center, newest period first, paginated page/perPage (default 20, max 100). Draft runs are never published to teachers/TAs (RBAC matrix 3.7), and nobody sees another person's payslip here. Session detail comes from the run detail or the printable payslip. Requires permission payrolls:read.",
    params(ListPayrollsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of own payslip lines", body = Envelope<Vec<PayrollLine>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_my_payslips(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPayrollsQuery>,
) -> Result<Json<Envelope<Vec<PayrollLine>>>, ApiError> {
    let (caller, center_id, _roles) =
        require_payroll(&state, &headers, "payrolls:read", &READ_ROLES).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let period_year = query
        .period_year
        .map(|year| i32::try_from(year).unwrap_or(0));
    let scope = "l.center_id = $1::uuid AND l.deleted_at IS NULL \
         AND l.staff_user_id = $2::uuid \
         AND r.deleted_at IS NULL \
         AND r.status IN ('approved', 'paid') \
         AND ($3::int IS NULL OR r.period_year = $3)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM payroll_lines l \
         JOIN payroll_runs r ON r.id = l.run_id WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(period_year)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {LINE_COLUMNS} FROM payroll_lines l \
         JOIN payroll_runs r ON r.id = l.run_id \
         WHERE {scope} \
         ORDER BY r.period_year DESC, r.period_month DESC, l.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(period_year)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut lines = Vec::with_capacity(rows.len());
    for row in &rows {
        lines.push(line_from_row(row)?);
    }
    Ok(Envelope::paged(lines, page_meta(page, per_page, total)))
}

/// `GET /api/v1/payrolls/{id}` — run detail in scope.
#[utoipa::path(
    get,
    path = "/api/v1/payrolls/{id}",
    tag = "payroll",
    description = "One payroll run with its payslip lines and per-session traceability. SUPER_ADMIN/ACADEMIC_MANAGER see every line; TEACHER/TA see only their own line and only once the run is approved or paid. A run outside the caller's scope (other center, draft for a teacher, no own line) answers PAYROLL_NOT_FOUND. Requires permission payrolls:read.",
    params(("id" = String, Path, description = "Payroll run id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Payroll run detail", body = Envelope<PayrollRunDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_payroll(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
) -> Result<Json<Envelope<PayrollRunDetail>>, ApiError> {
    let (caller, center_id, roles) =
        require_payroll(&state, &headers, "payrolls:read", &READ_ROLES).await?;
    let run = load_run(&state, &center_id, &run_id).await?;
    if is_manager(&roles) {
        let lines = load_run_lines(&state, &center_id, &run_id, None).await?;
        return Ok(Envelope::ok(PayrollRunDetail { run, lines }));
    }
    if !published_for_staff(&run.status) {
        return Err(payroll_not_found());
    }
    let lines = load_run_lines(&state, &center_id, &run_id, Some(caller.user_id())).await?;
    if lines.is_empty() {
        return Err(payroll_not_found());
    }
    // Totals of the whole run are manager data; a teacher
    // sees their own line, not the center payroll total.
    let mut run = run;
    run.teacher_count = 1;
    run.session_count = lines.iter().map(|line| line.session_count).sum();
    run.total_base_vnd = lines.iter().map(|line| line.base_amount_vnd).sum();
    run.total_kpi_bonus_vnd = lines.iter().map(|line| line.kpi_bonus_vnd).sum();
    run.total_late_penalty_vnd = lines.iter().map(|line| line.late_penalty_vnd).sum();
    run.total_allowance_vnd = lines.iter().map(|line| line.allowance_vnd).sum();
    run.total_net_vnd = lines.iter().map(|line| line.net_amount_vnd).sum();
    run.skipped_staff = Vec::new();
    Ok(Envelope::ok(PayrollRunDetail { run, lines }))
}

/// Locks one live run of the center inside a transaction
/// and returns the status and generator id. State transitions
/// check the locked row so two managers cannot approve
/// or pay the same run twice.
async fn lock_run(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    run_id: &str,
) -> Result<(String, String), ApiError> {
    if uuid::Uuid::parse_str(run_id).is_err() {
        return Err(payroll_not_found());
    }
    let row = sqlx::query(
        "SELECT status, generated_by::text AS generated_by \
         FROM payroll_runs \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(run_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok((row.try_get("status")?, row.try_get("generated_by")?)),
        None => Err(payroll_not_found()),
    }
}

fn self_approval() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PAYROLL_SELF_APPROVAL",
        "The person who generated a payroll run cannot approve or pay it.",
    )
}

/// `PUT /api/v1/payrolls/{id}/lines/{lineId}/allowance` —
/// set the manual allowance on a draft line.
#[utoipa::path(
    put,
    path = "/api/v1/payrolls/{id}/lines/{lineId}/allowance",
    tag = "payroll",
    description = "Set the manual allowance (integer VND, with an optional note) on one payslip line while the run is still a draft; the line net and the run totals are recomputed in the same transaction. An approved or paid run is immutable and answers 422 INVALID_STATE_TRANSITION. Requires permission payrolls:generate (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Payroll run id (UUID)"), ("lineId" = String, Path, description = "Payslip line id (UUID)")),
    request_body = AdjustAllowanceRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated payroll run detail", body = Envelope<PayrollRunDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn adjust_payroll_allowance(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((run_id, line_id)): Path<(String, String)>,
    Json(body): Json<AdjustAllowanceRequest>,
) -> Result<Json<Envelope<PayrollRunDetail>>, ApiError> {
    let (caller, center_id, _roles) =
        require_payroll(&state, &headers, "payrolls:generate", &MANAGER_ROLES).await?;
    if !(0..=MAX_ALLOWANCE_VND).contains(&body.allowance_vnd) {
        return Err(ApiError::validation(
            "allowanceVnd must be a non-negative integer VND amount.",
        ));
    }
    let note = body
        .allowance_note
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if note
        .as_deref()
        .is_some_and(|value| value.chars().count() > MAX_NOTE_CHARS)
    {
        return Err(ApiError::validation(
            "allowanceNote must be at most 500 characters.",
        ));
    }
    if uuid::Uuid::parse_str(&line_id).is_err() {
        return Err(payroll_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let (status, _generated_by) = lock_run(&mut tx, &center_id, &run_id).await?;
    if !can_adjust_or_delete(&status) {
        return Err(invalid_transition(
            "Only a draft payroll run can be adjusted.",
        ));
    }
    let updated = sqlx::query(
        "UPDATE payroll_lines \
         SET allowance_vnd = $4, allowance_note = $5, \
             net_amount_vnd = base_amount_vnd + kpi_bonus_vnd \
                 - late_penalty_vnd + $4, \
             updated_at = now(), updated_by = $6::uuid \
         WHERE id = $1::uuid AND run_id = $2::uuid \
           AND center_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(&line_id)
    .bind(&run_id)
    .bind(&center_id)
    .bind(body.allowance_vnd)
    .bind(note.as_deref())
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(payroll_not_found());
    }
    sqlx::query(
        "UPDATE payroll_runs r \
         SET total_allowance_vnd = totals.allowance, \
             total_net_vnd = totals.net, \
             updated_at = now(), updated_by = $3::uuid \
         FROM (SELECT COALESCE(sum(allowance_vnd), 0) AS allowance, \
                      COALESCE(sum(net_amount_vnd), 0) AS net \
               FROM payroll_lines \
               WHERE run_id = $1::uuid AND deleted_at IS NULL) totals \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid",
    )
    .bind(&run_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "payroll.allowance_adjusted",
        "payroll_line",
        &line_id,
    )
    .await?;
    tx.commit().await?;
    let run = load_run(&state, &center_id, &run_id).await?;
    let lines = load_run_lines(&state, &center_id, &run_id, None).await?;
    Ok(Envelope::ok(PayrollRunDetail { run, lines }))
}

/// Shared approve/pay transition: locks the run, checks
/// the state machine and the four-eyes rule, then stamps
/// who did it. `action` is `approve` or `pay`.
async fn transition_run(
    state: &AppState,
    headers: &HeaderMap,
    run_id: &str,
    action: &str,
) -> Result<PayrollRun, ApiError> {
    let permission = if action == "approve" {
        "payrolls:approve"
    } else {
        "payrolls:pay"
    };
    let (caller, center_id, _roles) =
        require_payroll(state, headers, permission, &MANAGER_ROLES).await?;
    let mut tx = state.pool.begin().await?;
    let (status, generated_by) = lock_run(&mut tx, &center_id, run_id).await?;
    let allowed = if action == "approve" {
        can_approve(&status)
    } else {
        can_pay(&status)
    };
    if !allowed {
        return Err(invalid_transition(if action == "approve" {
            "Only a draft payroll run can be approved."
        } else {
            "Only an approved payroll run can be marked paid."
        }));
    }
    if generated_by == caller.user_id() {
        return Err(self_approval());
    }
    let update_sql = if action == "approve" {
        "UPDATE payroll_runs \
         SET status = 'approved', approved_by = $3::uuid, \
             approved_at = now(), updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'draft' AND deleted_at IS NULL"
    } else {
        "UPDATE payroll_runs \
         SET status = 'paid', paid_by = $3::uuid, \
             paid_at = now(), updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'approved' AND deleted_at IS NULL"
    };
    let updated = sqlx::query(update_sql)
        .bind(run_id)
        .bind(&center_id)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
    if updated.rows_affected() == 0 {
        return Err(invalid_transition(
            "Payroll run changed state concurrently; reload and retry.",
        ));
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        if action == "approve" {
            "payroll.approved"
        } else {
            "payroll.paid"
        },
        "payroll_run",
        run_id,
    )
    .await?;
    tx.commit().await?;
    load_run(state, &center_id, run_id).await
}

/// `POST /api/v1/payrolls/{id}/approve` — approve a draft.
#[utoipa::path(
    post,
    path = "/api/v1/payrolls/{id}/approve",
    tag = "payroll",
    description = "Approve a draft payroll run (draft -> approved): the run becomes immutable and payslips become visible to each teacher/TA. Four-eyes: the person who generated the run cannot approve it (403 PAYROLL_SELF_APPROVAL, RBAC matrix 3.7). Approving a non-draft answers 422 INVALID_STATE_TRANSITION. Requires permission payrolls:approve (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Payroll run id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Approved payroll run", body = Envelope<PayrollRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn approve_payroll(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
) -> Result<Json<Envelope<PayrollRun>>, ApiError> {
    Ok(Envelope::ok(
        transition_run(&state, &headers, &run_id, "approve").await?,
    ))
}

/// `POST /api/v1/payrolls/{id}/pay` — mark approved paid.
#[utoipa::path(
    post,
    path = "/api/v1/payrolls/{id}/pay",
    tag = "payroll",
    description = "Mark an approved payroll run as paid (approved -> paid), recording who paid and when; the run stays immutable. Four-eyes: the person who generated the run cannot pay it (403 PAYROLL_SELF_APPROVAL). Paying a draft or an already paid run answers 422 INVALID_STATE_TRANSITION. This records the payment decision only; no bank transfer is executed. Requires permission payrolls:pay (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Payroll run id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Paid payroll run", body = Envelope<PayrollRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn pay_payroll(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
) -> Result<Json<Envelope<PayrollRun>>, ApiError> {
    Ok(Envelope::ok(
        transition_run(&state, &headers, &run_id, "pay").await?,
    ))
}

/// `DELETE /api/v1/payrolls/{id}` — soft-delete a draft.
#[utoipa::path(
    delete,
    path = "/api/v1/payrolls/{id}",
    tag = "payroll",
    description = "Soft-delete a draft payroll run with its lines and session lines, freeing the month so it can be generated again (for example after assigning a missing salary grade). An approved or paid run cannot be deleted (422 INVALID_STATE_TRANSITION). Requires permission payrolls:generate (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Payroll run id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Deleted draft payroll run", body = Envelope<PayrollRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_payroll(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
) -> Result<Json<Envelope<PayrollRun>>, ApiError> {
    let (caller, center_id, _roles) =
        require_payroll(&state, &headers, "payrolls:generate", &MANAGER_ROLES).await?;
    let current = load_run(&state, &center_id, &run_id).await?;
    let mut tx = state.pool.begin().await?;
    let (status, _generated_by) = lock_run(&mut tx, &center_id, &run_id).await?;
    if !can_adjust_or_delete(&status) {
        return Err(invalid_transition(
            "Only a draft payroll run can be deleted.",
        ));
    }
    for table in ["payroll_session_lines", "payroll_lines"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} \
             SET deleted_at = now(), deleted_by = $3::uuid, \
                 updated_at = now(), updated_by = $3::uuid \
             WHERE run_id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL"
        )))
        .bind(&run_id)
        .bind(&center_id)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE payroll_runs \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'draft' AND deleted_at IS NULL",
    )
    .bind(&run_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "payroll.deleted",
        "payroll_run",
        &run_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(current))
}

/// Renders the printable payslip HTML for one line.
fn render_payslip_html(center_name: &str, run: &PayrollRun, line: &PayrollLine) -> String {
    let mut session_rows = String::new();
    for session in &line.sessions {
        use std::fmt::Write as _;
        let _ = write!(
            session_rows,
            "<tr><td>{}</td><td>{} — {}</td><td>{}</td><td>{}</td>\
             <td class=\"num\">{}</td><td class=\"num\">{}</td>\
             <td class=\"num\">{} đ</td><td class=\"num\">{} đ</td></tr>",
            escape_html(&session.session_starts_at),
            escape_html(&session.class_code),
            escape_html(&session.class_name),
            if session.is_substitute {
                "Dạy thay"
            } else if session.staff_role == "assistant" {
                "Trợ giảng"
            } else {
                "Giảng dạy"
            },
            if session.is_overtime {
                "Ca tối/cuối tuần"
            } else {
                "Ca thường"
            },
            session.actual_minutes,
            session.late_minutes,
            format_vnd(session.amount_vnd),
            format_vnd(session.late_penalty_vnd),
        );
    }
    let feedback = match line.feedback_average_x100 {
        Some(average) => format!(
            "{}.{:02} sao ({} lượt đánh giá)",
            average / 100,
            average % 100,
            line.feedback_count
        ),
        None => "Chưa có đánh giá".to_string(),
    };
    format!(
        "<!DOCTYPE html><html lang=\"vi\"><head><meta charset=\"utf-8\">\
         <title>Phiếu lương {month}/{year} — {staff}</title>\
         <style>body{{font-family:Arial,sans-serif;color:#111;margin:32px}}\
         h1{{font-size:20px}}table{{border-collapse:collapse;width:100%}}\
         th,td{{border:1px solid #ccc;padding:6px 8px;font-size:13px;text-align:left}}\
         .num{{text-align:right}}.total{{font-weight:bold;font-size:16px}}</style></head>\
         <body><p>{center}</p><h1>Phiếu lương tháng {month}/{year}</h1>\
         <p>Giáo viên: <strong>{staff}</strong> · Bậc lương: {grade_code} — {grade_name} \
         ({rate} đ/giờ) · Trạng thái: {status}</p>\
         <p>Tổng phút dạy: {total_minutes} (ca tối/cuối tuần: {overtime_minutes}) · \
         Đi muộn: {late_minutes} phút · Đánh giá học viên: {feedback}</p>\
         <table><thead><tr><th>Bắt đầu buổi</th><th>Lớp</th><th>Vai trò</th><th>Ca</th>\
         <th class=\"num\">Phút dạy</th><th class=\"num\">Phút muộn</th>\
         <th class=\"num\">Tiền buổi</th><th class=\"num\">Phạt muộn</th></tr></thead>\
         <tbody>{session_rows}</tbody></table>\
         <p>Lương buổi dạy: {base} đ<br>Thưởng KPI: {kpi} đ<br>\
         Phạt đi muộn: -{penalty} đ<br>Phụ cấp: {allowance} đ{allowance_note}</p>\
         <p class=\"total\">Thực lĩnh: {net} đ</p></body></html>",
        center = escape_html(center_name),
        month = run.period_month,
        year = run.period_year,
        staff = escape_html(&line.staff_name),
        grade_code = escape_html(&line.grade_code),
        grade_name = escape_html(&line.grade_name),
        rate = format_vnd(line.base_hourly_rate_vnd),
        status = escape_html(&run.status),
        total_minutes = line.total_minutes,
        overtime_minutes = line.overtime_minutes,
        late_minutes = line.late_minutes,
        feedback = feedback,
        session_rows = session_rows,
        base = format_vnd(line.base_amount_vnd),
        kpi = format_vnd(line.kpi_bonus_vnd),
        penalty = format_vnd(line.late_penalty_vnd),
        allowance = format_vnd(line.allowance_vnd),
        allowance_note = line
            .allowance_note
            .as_deref()
            .map_or_else(String::new, |note| format!(" ({})", escape_html(note)),),
        net = format_vnd(line.net_amount_vnd),
    )
}

/// `GET /api/v1/payrolls/{id}/payslip/{staffUserId}/print`
/// — printable payslip HTML in scope.
#[utoipa::path(
    get,
    path = "/api/v1/payrolls/{id}/payslip/{staffUserId}/print",
    tag = "payroll",
    description = "Printable payslip for one staff member on one run: self-contained HTML to print or save as PDF, with every paid session and the base/KPI/late-penalty/allowance/net breakdown. Managers may print any line; a teacher/TA only their own payslip and only once the run is approved or paid. Outside scope answers PAYROLL_NOT_FOUND. Binary PDF is the later FR-PDF-01 engine. Requires permission payrolls:read.",
    params(("id" = String, Path, description = "Payroll run id (UUID)"), ("staffUserId" = String, Path, description = "Teacher/TA user id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Printable payslip", body = Envelope<PrintablePayslip>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn print_payslip(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((run_id, staff_user_id)): Path<(String, String)>,
) -> Result<Json<Envelope<PrintablePayslip>>, ApiError> {
    let (caller, center_id, roles) =
        require_payroll(&state, &headers, "payrolls:read", &READ_ROLES).await?;
    if !is_manager(&roles) && staff_user_id != caller.user_id() {
        return Err(payroll_not_found());
    }
    let run = load_run(&state, &center_id, &run_id).await?;
    if !is_manager(&roles) && !published_for_staff(&run.status) {
        return Err(payroll_not_found());
    }
    let lines = load_run_lines(&state, &center_id, &run_id, Some(&staff_user_id)).await?;
    let Some(line) = lines.into_iter().next() else {
        return Err(payroll_not_found());
    };
    let center_name: String = sqlx::query_scalar("SELECT name FROM centers WHERE id = $1::uuid")
        .bind(&center_id)
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(PrintablePayslip {
        run_id: run.id.clone(),
        period_year: run.period_year,
        period_month: run.period_month,
        status: run.status.clone(),
        staff_user_id: line.staff_user_id.clone(),
        staff_name: line.staff_name.clone(),
        net_amount_vnd: line.net_amount_vnd,
        html_content: render_payslip_html(&center_name, &run, &line),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grade_request() -> SalaryGradeRequest {
        SalaryGradeRequest {
            code: Some("grade-standard".to_string()),
            name: "Giảng viên chuẩn".to_string(),
            base_hourly_rate_vnd: 300_000,
            overtime_multiplier_bp: Some(15_000),
            kpi_bonus_rate_bp: Some(500),
            late_penalty_per_minute_vnd: Some(2_000),
            is_active: None,
        }
    }

    #[test]
    fn grade_validation_normalizes_code_and_defaults_active() {
        let terms = validate_grade(&grade_request(), None).expect("valid grade");
        assert_eq!(terms.code, "GRADE-STANDARD");
        assert!(terms.is_active);
        let mut minimal = grade_request();
        minimal.overtime_multiplier_bp = None;
        minimal.kpi_bonus_rate_bp = None;
        minimal.late_penalty_per_minute_vnd = None;
        let terms = validate_grade(&minimal, None).expect("defaults apply");
        assert_eq!(terms.overtime_multiplier_bp, 10_000);
        assert_eq!(terms.kpi_bonus_rate_bp, 0);
        assert_eq!(terms.late_penalty_per_minute_vnd, 0);
    }

    #[test]
    fn grade_validation_refuses_bad_money_and_terms() {
        let mut request = grade_request();
        request.base_hourly_rate_vnd = 0;
        assert!(validate_grade(&request, None).is_err());
        let mut request = grade_request();
        request.overtime_multiplier_bp = Some(9_999);
        assert!(validate_grade(&request, None).is_err());
        let mut request = grade_request();
        request.kpi_bonus_rate_bp = Some(10_001);
        assert!(validate_grade(&request, None).is_err());
        let mut request = grade_request();
        request.late_penalty_per_minute_vnd = Some(-1);
        assert!(validate_grade(&request, None).is_err());
        let mut request = grade_request();
        request.code = None;
        assert!(validate_grade(&request, None).is_err());
    }

    #[test]
    fn grade_code_cannot_change_on_update() {
        let mut request = grade_request();
        request.code = Some("GRADE-SENIOR".to_string());
        assert!(validate_grade(&request, Some("GRADE-STANDARD")).is_err());
        request.code = None;
        let terms = validate_grade(&request, Some("GRADE-STANDARD"))
            .expect("omitted code keeps the current one");
        assert_eq!(terms.code, "GRADE-STANDARD");
    }

    #[test]
    fn overtime_is_evening_or_weekend_start() {
        assert!(!is_overtime_session(1, 9));
        assert!(!is_overtime_session(5, 17));
        assert!(is_overtime_session(5, 18));
        assert!(is_overtime_session(6, 9));
        assert!(is_overtime_session(7, 9));
    }

    #[test]
    fn session_amount_is_integer_vnd_and_floors() {
        // 120 minutes at 300k/hour = 600k.
        assert_eq!(session_amount_vnd(120, 300_000, 10_000), 600_000);
        // Evening uplift 1.5x.
        assert_eq!(session_amount_vnd(120, 300_000, 15_000), 900_000);
        // 7 minutes at 100k/hour floors to whole đồng.
        assert_eq!(session_amount_vnd(7, 100_000, 10_000), 11_666);
        assert_eq!(session_amount_vnd(0, 300_000, 15_000), 0);
    }

    #[test]
    fn late_penalty_is_per_minute_and_capped_at_session_amount() {
        assert_eq!(late_penalty_vnd(10, 2_000, 600_000), 20_000);
        assert_eq!(late_penalty_vnd(10, 2_000, 15_000), 15_000);
        assert_eq!(late_penalty_vnd(0, 2_000, 600_000), 0);
    }

    #[test]
    fn kpi_bonus_needs_4_5_star_average() {
        assert_eq!(kpi_bonus_vnd(1_000_000, 500, Some(450)), 50_000);
        assert_eq!(kpi_bonus_vnd(1_000_000, 500, Some(449)), 0);
        assert_eq!(kpi_bonus_vnd(1_000_000, 500, None), 0);
        assert_eq!(feedback_average_x100(9, 2), Some(450));
        assert_eq!(feedback_average_x100(13, 3), Some(433));
        assert_eq!(feedback_average_x100(0, 0), None);
    }

    #[test]
    fn status_transitions_are_one_way() {
        assert!(can_approve("draft"));
        assert!(!can_approve("approved"));
        assert!(can_pay("approved"));
        assert!(!can_pay("draft"));
        assert!(!can_pay("paid"));
        assert!(can_adjust_or_delete("draft"));
        assert!(!can_adjust_or_delete("approved"));
        assert!(!published_for_staff("draft"));
        assert!(published_for_staff("approved"));
        assert!(published_for_staff("paid"));
    }

    #[expect(clippy::fn_params_excessive_bools, reason = "test fixture builder")]
    fn attendance_row(
        staff: &str,
        name: &str,
        with_grade: bool,
        actual_minutes: Option<i64>,
        iso_weekday: i64,
        hour: i64,
        late_minutes: i64,
    ) -> AttendanceRow {
        AttendanceRow {
            attendance_id: format!("att-{staff}-{hour}-{iso_weekday}"),
            staff_user_id: staff.to_string(),
            staff_name: name.to_string(),
            staff_role: "teacher".to_string(),
            session_id: "session-1".to_string(),
            class_id: "class-1".to_string(),
            class_code: "REACT-01".to_string(),
            class_name: "React cơ bản".to_string(),
            is_substitute: false,
            session_starts_at: "2026-12-01T12:00:00Z".to_string(),
            session_ends_at: "2026-12-01T14:00:00Z".to_string(),
            check_in_at: "2026-12-01T12:00:00Z".to_string(),
            check_out_at: actual_minutes.map(|_| "2026-12-01T14:00:00Z".to_string()),
            late_minutes,
            actual_minutes,
            iso_weekday,
            local_start_hour: hour,
            grade_id: with_grade.then(|| "grade-1".to_string()),
            grade_code: with_grade.then(|| "GRADE_STANDARD".to_string()),
            grade_name: with_grade.then(|| "Giảng viên chuẩn".to_string()),
            base_hourly_rate_vnd: with_grade.then_some(300_000),
            overtime_multiplier_bp: with_grade.then_some(15_000),
            kpi_bonus_rate_bp: with_grade.then_some(500),
            late_penalty_per_minute_vnd: with_grade.then_some(2_000),
        }
    }

    #[test]
    fn compute_payroll_sums_sessions_kpi_and_late_penalty() {
        let rows = vec![
            // Weekday daytime, on time: 600k.
            attendance_row("teacher-1", "Nguyễn Văn A", true, Some(120), 2, 9, 0),
            // Evening, 10 minutes late: 900k - 20k.
            attendance_row("teacher-1", "Nguyễn Văn A", true, Some(120), 2, 19, 10),
        ];
        let mut feedback = BTreeMap::new();
        feedback.insert("teacher-1".to_string(), (9, 2));
        let (lines, skipped) = compute_payroll(rows, &feedback);
        assert_eq!(skipped.len(), 0);
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert_eq!(line.sessions.len(), 2);
        assert_eq!(line.total_minutes, 240);
        assert_eq!(line.overtime_minutes, 120);
        assert_eq!(line.base_amount_vnd, 1_500_000);
        assert_eq!(line.kpi_bonus_vnd, 75_000);
        assert_eq!(line.late_penalty_vnd, 20_000);
        assert_eq!(line.feedback_average_x100, Some(450));
    }

    #[test]
    fn compute_payroll_reports_missing_grade_and_incomplete_checkout() {
        let rows = vec![
            attendance_row("teacher-1", "Nguyễn Văn A", false, Some(120), 2, 9, 0),
            attendance_row("teacher-2", "Trần Thị B", true, None, 2, 9, 0),
            attendance_row("teacher-2", "Trần Thị B", true, Some(60), 3, 9, 0),
        ];
        let (lines, skipped) = compute_payroll(rows, &BTreeMap::new());
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].staff_user_id, "teacher-2");
        assert_eq!(lines[0].base_amount_vnd, 300_000);
        assert_eq!(skipped.len(), 2);
        assert!(skipped.iter().any(|entry| {
            entry.staff_user_id == "teacher-1"
                && entry.reason == "missing_salary_grade"
                && entry.session_count == 1
        }));
        assert!(skipped.iter().any(|entry| {
            entry.staff_user_id == "teacher-2"
                && entry.reason == "incomplete_check_out"
                && entry.session_count == 1
        }));
    }

    #[test]
    fn printable_payslip_escapes_names_and_formats_vnd() {
        assert_eq!(format_vnd(1_500_000), "1.500.000");
        assert_eq!(format_vnd(0), "0");
        assert_eq!(format_vnd(-20_000), "-20.000");
        let run = PayrollRun {
            id: "run-1".to_string(),
            period_year: 2026,
            period_month: 12,
            status: "approved".to_string(),
            generated_by_id: "manager-1".to_string(),
            generated_by_name: "Quản lý".to_string(),
            generated_at: "2026-12-31T10:00:00Z".to_string(),
            approved_by_id: Some("manager-2".to_string()),
            approved_by_name: Some("Giám đốc".to_string()),
            approved_at: Some("2026-12-31T11:00:00Z".to_string()),
            paid_by_id: None,
            paid_by_name: None,
            paid_at: None,
            teacher_count: 1,
            session_count: 1,
            total_base_vnd: 600_000,
            total_kpi_bonus_vnd: 0,
            total_late_penalty_vnd: 0,
            total_allowance_vnd: 0,
            total_net_vnd: 600_000,
            skipped_staff: Vec::new(),
            created_at: "2026-12-31T10:00:00Z".to_string(),
            updated_at: "2026-12-31T11:00:00Z".to_string(),
        };
        let line = PayrollLine {
            id: "line-1".to_string(),
            run_id: "run-1".to_string(),
            period_year: 2026,
            period_month: 12,
            run_status: "approved".to_string(),
            staff_user_id: "teacher-1".to_string(),
            staff_name: "Nguyễn <Văn> A".to_string(),
            salary_grade_id: Some("grade-1".to_string()),
            grade_code: "GRADE_STANDARD".to_string(),
            grade_name: "Giảng viên chuẩn".to_string(),
            base_hourly_rate_vnd: 300_000,
            overtime_multiplier_bp: 15_000,
            kpi_bonus_rate_bp: 500,
            late_penalty_per_minute_vnd: 2_000,
            session_count: 1,
            total_minutes: 120,
            overtime_minutes: 0,
            late_minutes: 0,
            feedback_average_x100: None,
            feedback_count: 0,
            base_amount_vnd: 600_000,
            kpi_bonus_vnd: 0,
            late_penalty_vnd: 0,
            allowance_vnd: 0,
            allowance_note: None,
            net_amount_vnd: 600_000,
            sessions: vec![PayrollSessionLine {
                id: "session-line-1".to_string(),
                teacher_attendance_id: "att-1".to_string(),
                session_id: "session-1".to_string(),
                class_id: "class-1".to_string(),
                class_code: "REACT-01".to_string(),
                class_name: "React <script>alert(1)</script>".to_string(),
                staff_role: "teacher".to_string(),
                is_substitute: true,
                session_starts_at: "2026-12-01T12:00:00Z".to_string(),
                session_ends_at: "2026-12-01T14:00:00Z".to_string(),
                check_in_at: "2026-12-01T12:00:00Z".to_string(),
                check_out_at: "2026-12-01T14:00:00Z".to_string(),
                actual_minutes: 120,
                is_overtime: false,
                late_minutes: 0,
                amount_vnd: 600_000,
                late_penalty_vnd: 0,
            }],
        };
        let html = render_payslip_html("Trung tâm Bá Nin", &run, &line);
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<script>alert"));
        assert!(html.contains("Dạy thay"));
        assert!(html.contains("Thực lĩnh: 600.000 đ"));
    }
}
