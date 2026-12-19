//! Per-class management profit report (phase 9, feature 48,
//! issue #61): a computed read model over the caller's
//! center for one calendar month, in the same spirit as the
//! KPI summary, churn radar and teacher matrix of
//! [`super::handler`]. Nothing is stored and no aggregate
//! table exists; migration 0081 only seeds the
//! `class-profit:read` permission.
//!
//! Revenue attribution (documented assumptions pending the
//! owner's word, because no money row carries a `class_id`):
//! a tuition invoice receipt or a paid course order names a
//! student and a course, so it is attributed to the live
//! classes of that course the student is enrolled in
//! (active/deferred/completed), split equally when there are
//! several so class rows always sum back to the center
//! total (the integer remainder goes to the first class by
//! code). A paid order with a live non-void invoice is not
//! counted again: its collections arrive as invoice
//! receipts. A paid course refund subtracts in the month it
//! was paid out, attributed the same way. Money that matches
//! no class (invoice without a course, student not enrolled
//! in any class of the course) stays visible as
//! unattributed center revenue instead of being forced onto
//! a class, and paid practice-pack orders are center revenue
//! only, never class revenue.
//!
//! Direct cost is the teaching cost payroll already traced
//! to a class: `payroll_session_lines` of approved/paid runs
//! whose session starts in the month, net of the late
//! penalty, split teacher/assistant. Draft runs are not a
//! cost yet. KPI bonus and manual allowance live on the
//! payslip, not on a session, so they are reported as an
//! unallocated center adjustment rather than invented per
//! class; operating costs (feature 89) likewise stay a
//! center line. Gross profit per class is attributed net
//! revenue minus direct teaching cost; center net profit
//! additionally subtracts operating costs and the
//! unallocated payroll adjustment.
//!
//! Month boundaries use `Asia/Ho_Chi_Minh`, the product's
//! timezone; `periodMonth` defaults to the current month.
//!
//! RBAC: profit mixes revenue with payroll cost, so
//! `class-profit:read` goes to `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER` only, the same finance gate as
//! operating costs (feature 89). `CLASS_COORDINATOR` reads
//! the KPI summary under `analytics:read` but is not
//! granted payroll or operating-cost figures, so it is not
//! granted this report either; `TEACHER`/TA/STUDENT/PARENT
//! and `PLATFORM_ADMIN` receive nothing. Handlers also
//! require one of those matrix roles plus a center scope,
//! so a custom role holding the permission alone reaches
//! nothing, and every query is scoped to the caller's
//! `center_id`.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac;

/// Roles that read the per-class profit report. Finance
/// gate like operating costs: `CLASS_COORDINATOR` and `TEACHER`
/// are deliberately absent while the report carries payroll
/// cost per class.
const CLASS_PROFIT_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ClassProfitQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Reporting month `YYYY-MM`; defaults to the current
    /// month in `Asia/Ho_Chi_Minh`.
    pub period_month: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ClassProfitDetailQuery {
    /// Reporting month `YYYY-MM`; defaults to the current
    /// month in `Asia/Ho_Chi_Minh`.
    pub period_month: Option<String>,
}

/// One class row of the profit report. Amounts are integer
/// VND; rates are basis points (10000 = 100%) and null when
/// their denominator is empty or non-positive.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ClassProfitRow {
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    /// planned / ongoing / completed / cancelled (current).
    pub class_status: String,
    pub course_id: String,
    pub course_code: String,
    pub course_name: String,
    /// Current class teacher display name, when assigned.
    pub teacher_name: Option<String>,
    pub capacity: i64,
    /// Current enrollment state, like the KPI summary.
    pub active_enrollment_count: i64,
    pub deferred_enrollment_count: i64,
    /// Active enrollments / capacity, basis points.
    pub fill_rate_basis_points: Option<i64>,
    /// Non-cancelled sessions starting in the month.
    pub session_count: i64,
    pub completed_session_count: i64,
    /// Payroll session lines traced to this class in the
    /// month (approved/paid runs only).
    pub paid_session_count: i64,
    /// Actual taught minutes on those payroll lines.
    pub teaching_minutes: i64,
    /// Attributed collections before refunds.
    pub gross_revenue_vnd: i64,
    /// Attributed paid refunds, positive magnitude.
    pub refund_vnd: i64,
    /// Gross revenue minus refunds.
    pub revenue_vnd: i64,
    pub teacher_cost_vnd: i64,
    pub assistant_cost_vnd: i64,
    /// Teacher + assistant cost traced to the class.
    pub direct_cost_vnd: i64,
    /// Revenue minus direct cost.
    pub gross_profit_vnd: i64,
    /// Gross profit / revenue, basis points; null when
    /// revenue is not positive.
    pub gross_margin_basis_points: Option<i64>,
    /// Revenue / active enrollments; null when none.
    pub revenue_per_active_student_vnd: Option<i64>,
}

/// Center totals of the report month. Class rows sum to the
/// attributed figures; unattributed and practice-pack money
/// plus operating costs and the unallocated payroll
/// adjustment only exist at this level.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ClassProfitTotals {
    pub class_count: i64,
    pub capacity: i64,
    pub active_enrollment_count: i64,
    pub attributed_revenue_vnd: i64,
    /// Collections/refunds matching no class (net).
    pub unattributed_revenue_vnd: i64,
    /// Paid practice-pack orders of the month.
    pub practice_pack_revenue_vnd: i64,
    /// Attributed + unattributed + practice-pack.
    pub total_revenue_vnd: i64,
    pub refund_vnd: i64,
    pub teacher_cost_vnd: i64,
    pub assistant_cost_vnd: i64,
    pub direct_cost_vnd: i64,
    /// Attributed revenue minus direct cost.
    pub gross_profit_vnd: i64,
    /// Operating cost ledger total of the month.
    pub operating_cost_vnd: i64,
    /// KPI bonus + allowance of approved/paid payroll runs
    /// of the month; not attributable to a class.
    pub unallocated_payroll_adjustment_vnd: i64,
    /// Total revenue - direct cost - operating cost -
    /// unallocated payroll adjustment.
    pub net_profit_vnd: i64,
    /// Net profit / total revenue, basis points; null when
    /// total revenue is not positive.
    pub net_margin_basis_points: Option<i64>,
}

/// The per-class profit report of one center and month.
/// `items` is the requested page (default 20); `totals`
/// always cover every class of the center.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ClassProfitReport {
    /// Reporting month, `YYYY-MM`.
    pub period_month: String,
    pub generated_at: String,
    pub totals: ClassProfitTotals,
    pub items: Vec<ClassProfitRow>,
}

/// One class in detail: its report row plus the event
/// counts behind the money figures.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ClassProfitDetail {
    /// Reporting month, `YYYY-MM`.
    pub period_month: String,
    pub generated_at: String,
    pub class_profit: ClassProfitRow,
    /// Attributed collection events (receipts + paid
    /// orders without a live invoice).
    pub revenue_event_count: i64,
    /// Attributed paid refund events.
    pub refund_event_count: i64,
}

// ---------------------------------------------------------------------
// Pure aggregation
// ---------------------------------------------------------------------

/// Class facts loaded from the database before money is
/// attributed.
#[derive(Clone, Debug)]
struct ClassBase {
    class_id: String,
    class_code: String,
    class_name: String,
    class_status: String,
    course_id: String,
    course_code: String,
    course_name: String,
    teacher_name: Option<String>,
    capacity: i64,
    active_enrollment_count: i64,
    deferred_enrollment_count: i64,
    session_count: i64,
    completed_session_count: i64,
}

/// One signed money event of the month. Collections are
/// positive, paid refunds negative; `course_id` is absent
/// for invoices issued without a course.
#[derive(Clone, Debug)]
struct MoneyEvent {
    student_id: String,
    course_id: Option<String>,
    amount_vnd: i64,
    is_refund: bool,
}

/// Teaching cost traced to one class by payroll.
#[derive(Clone, Debug)]
struct PayrollCost {
    class_id: String,
    staff_role: String,
    amount_vnd: i64,
    minutes: i64,
}

/// Center-level figures that are not attributed to classes.
#[derive(Clone, Copy, Debug, Default)]
struct CenterFigures {
    practice_pack_revenue: i64,
    operating_cost: i64,
    unallocated_payroll_adjustment: i64,
}

#[derive(Default)]
struct ClassAccumulator {
    gross_revenue_vnd: i64,
    refund_vnd: i64,
    revenue_event_count: i64,
    refund_event_count: i64,
    teacher_cost_vnd: i64,
    assistant_cost_vnd: i64,
    paid_session_count: i64,
    teaching_minutes: i64,
}

/// Basis points of `numerator / denominator`, rounded half
/// away from zero like the analytics rates; null when the
/// denominator is not positive.
fn margin_basis_points(numerator: i64, denominator: i64) -> Option<i64> {
    if denominator <= 0 {
        return None;
    }
    let scaled = numerator.saturating_mul(10_000);
    let half = denominator / 2;
    let adjusted = if scaled >= 0 {
        scaled.saturating_add(half)
    } else {
        scaled.saturating_sub(half)
    };
    Some(adjusted / denominator)
}

/// Splits one event across its classes equally; the integer
/// remainder goes to the first class so the shares always
/// sum back to the event amount, for refunds too.
fn split_amount(amount_vnd: i64, shares: usize) -> Vec<i64> {
    if shares == 0 {
        return Vec::new();
    }
    let count = i64::try_from(shares).unwrap_or(i64::MAX);
    let base = amount_vnd / count;
    let remainder = amount_vnd - base * count;
    let mut parts = vec![base; shares];
    parts[0] += remainder;
    parts
}

/// Builds every class row plus the center totals from the
/// loaded facts. `enrollment_links` maps
/// `(student_id, course_id)` to the class ids the student
/// is enrolled in for that course, sorted by class code.
fn build_report(
    classes: &[ClassBase],
    events: &[MoneyEvent],
    enrollment_links: &HashMap<(String, String), Vec<String>>,
    payroll_costs: &[PayrollCost],
    center: CenterFigures,
) -> (
    Vec<ClassProfitRow>,
    ClassProfitTotals,
    HashMap<String, (i64, i64)>,
) {
    let mut accumulators: HashMap<&str, ClassAccumulator> = classes
        .iter()
        .map(|class| (class.class_id.as_str(), ClassAccumulator::default()))
        .collect();
    let mut unattributed_revenue_vnd: i64 = 0;
    let mut total_refund_vnd: i64 = 0;

    for event in events {
        if event.is_refund {
            total_refund_vnd += -event.amount_vnd;
        }
        let targets: &[String] = match &event.course_id {
            Some(course_id) => enrollment_links
                .get(&(event.student_id.clone(), course_id.clone()))
                .map_or(&[], Vec::as_slice),
            None => &[],
        };
        // A link to a class outside the loaded set (soft
        // deleted since) cannot receive money.
        let targets: Vec<&String> = targets
            .iter()
            .filter(|class_id| accumulators.contains_key(class_id.as_str()))
            .collect();
        if targets.is_empty() {
            unattributed_revenue_vnd += event.amount_vnd;
            continue;
        }
        for (class_id, share) in targets
            .iter()
            .zip(split_amount(event.amount_vnd, targets.len()))
        {
            let acc = accumulators
                .get_mut(class_id.as_str())
                .expect("target filtered to loaded classes");
            if event.is_refund {
                acc.refund_vnd += -share;
                acc.refund_event_count += 1;
            } else {
                acc.gross_revenue_vnd += share;
                acc.revenue_event_count += 1;
            }
        }
    }

    for cost in payroll_costs {
        if let Some(acc) = accumulators.get_mut(cost.class_id.as_str()) {
            if cost.staff_role == "assistant" {
                acc.assistant_cost_vnd += cost.amount_vnd;
            } else {
                acc.teacher_cost_vnd += cost.amount_vnd;
            }
            acc.paid_session_count += 1;
            acc.teaching_minutes += cost.minutes;
        }
    }

    let mut rows: Vec<ClassProfitRow> = classes
        .iter()
        .map(|class| {
            let acc = accumulators
                .get(class.class_id.as_str())
                .expect("one accumulator per class");
            let revenue_vnd = acc.gross_revenue_vnd - acc.refund_vnd;
            let direct_cost_vnd = acc.teacher_cost_vnd + acc.assistant_cost_vnd;
            let gross_profit_vnd = revenue_vnd - direct_cost_vnd;
            ClassProfitRow {
                class_id: class.class_id.clone(),
                class_code: class.class_code.clone(),
                class_name: class.class_name.clone(),
                class_status: class.class_status.clone(),
                course_id: class.course_id.clone(),
                course_code: class.course_code.clone(),
                course_name: class.course_name.clone(),
                teacher_name: class.teacher_name.clone(),
                capacity: class.capacity,
                active_enrollment_count: class.active_enrollment_count,
                deferred_enrollment_count: class.deferred_enrollment_count,
                fill_rate_basis_points: margin_basis_points(
                    class.active_enrollment_count,
                    class.capacity,
                ),
                session_count: class.session_count,
                completed_session_count: class.completed_session_count,
                paid_session_count: acc.paid_session_count,
                teaching_minutes: acc.teaching_minutes,
                gross_revenue_vnd: acc.gross_revenue_vnd,
                refund_vnd: acc.refund_vnd,
                revenue_vnd,
                teacher_cost_vnd: acc.teacher_cost_vnd,
                assistant_cost_vnd: acc.assistant_cost_vnd,
                direct_cost_vnd,
                gross_profit_vnd,
                gross_margin_basis_points: margin_basis_points(gross_profit_vnd, revenue_vnd),
                revenue_per_active_student_vnd: (class.active_enrollment_count > 0)
                    .then(|| revenue_vnd / class.active_enrollment_count),
            }
        })
        .collect();
    // Most profitable first; ties by revenue, then code, so
    // pagination is stable.
    rows.sort_by(|a, b| {
        b.gross_profit_vnd
            .cmp(&a.gross_profit_vnd)
            .then_with(|| b.revenue_vnd.cmp(&a.revenue_vnd))
            .then_with(|| a.class_code.cmp(&b.class_code))
    });

    let attributed_revenue_vnd: i64 = rows.iter().map(|row| row.revenue_vnd).sum();
    let teacher_cost_vnd: i64 = rows.iter().map(|row| row.teacher_cost_vnd).sum();
    let assistant_cost_vnd: i64 = rows.iter().map(|row| row.assistant_cost_vnd).sum();
    let direct_cost_vnd = teacher_cost_vnd + assistant_cost_vnd;
    let total_revenue_vnd =
        attributed_revenue_vnd + unattributed_revenue_vnd + center.practice_pack_revenue;
    let net_profit_vnd = total_revenue_vnd
        - direct_cost_vnd
        - center.operating_cost
        - center.unallocated_payroll_adjustment;
    let totals = ClassProfitTotals {
        class_count: i64::try_from(rows.len()).unwrap_or(i64::MAX),
        capacity: rows.iter().map(|row| row.capacity).sum(),
        active_enrollment_count: rows.iter().map(|row| row.active_enrollment_count).sum(),
        attributed_revenue_vnd,
        unattributed_revenue_vnd,
        practice_pack_revenue_vnd: center.practice_pack_revenue,
        total_revenue_vnd,
        refund_vnd: total_refund_vnd,
        teacher_cost_vnd,
        assistant_cost_vnd,
        direct_cost_vnd,
        gross_profit_vnd: attributed_revenue_vnd - direct_cost_vnd,
        operating_cost_vnd: center.operating_cost,
        unallocated_payroll_adjustment_vnd: center.unallocated_payroll_adjustment,
        net_profit_vnd,
        net_margin_basis_points: margin_basis_points(net_profit_vnd, total_revenue_vnd),
    };
    let event_counts = accumulators
        .into_iter()
        .map(|(class_id, acc)| {
            (
                class_id.to_string(),
                (acc.revenue_event_count, acc.refund_event_count),
            )
        })
        .collect();
    (rows, totals, event_counts)
}

// ---------------------------------------------------------------------
// Validation and authorization
// ---------------------------------------------------------------------

/// Strict `YYYY-MM` with a real month and a plausible year,
/// the same rule as the operating-cost ledger.
fn validate_period_month(raw: &str) -> Result<(String, i64, i64), ApiError> {
    let value = raw.trim();
    let bytes = value.as_bytes();
    let shape_ok = bytes.len() == 7
        && bytes[4] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..].iter().all(u8::is_ascii_digit);
    if !shape_ok {
        return Err(ApiError::validation(
            "periodMonth must be a reporting month in YYYY-MM format.",
        ));
    }
    let year: i64 = value[..4].parse().unwrap_or(0);
    let month: i64 = value[5..].parse().unwrap_or(0);
    if !(2000..=2100).contains(&year) || !(1..=12).contains(&month) {
        return Err(ApiError::validation(
            "periodMonth must be a reporting month in YYYY-MM format.",
        ));
    }
    Ok((value.to_string(), year, month))
}

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn class_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "CLASS_NOT_FOUND", "Class not found.")
}

fn can_read_class_profit(roles: &[String]) -> bool {
    roles
        .iter()
        .any(|role| CLASS_PROFIT_ROLES.contains(&role.as_str()))
}

/// Permission plus matrix role plus center scope, the same
/// precedence as the operating-cost ledger.
async fn authorize(state: &AppState, headers: &HeaderMap) -> Result<String, ApiError> {
    let caller = rbac::require_permission(state, headers, "class-profit:read").await?;
    let center_id = caller
        .center_id()
        .map(str::to_string)
        .ok_or_else(permission_denied)?;
    let roles = sqlx::query_scalar::<_, String>(
        "SELECT r.code FROM user_roles ur \
         JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1::uuid",
    )
    .bind(caller.user_id())
    .fetch_all(&state.pool)
    .await?;
    if !can_read_class_profit(&roles) {
        return Err(permission_denied());
    }
    Ok(center_id)
}

// ---------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------

/// Resolves the reporting month (default: current month in
/// `Asia/Ho_Chi_Minh`) and the generation timestamp.
async fn resolve_period(
    state: &AppState,
    raw: Option<&str>,
) -> Result<(String, i64, i64, String), ApiError> {
    if let Some(raw) = raw {
        let (period_month, year, month) = validate_period_month(raw)?;
        let generated_at: String = sqlx::query_scalar("SELECT now()::text")
            .fetch_one(&state.pool)
            .await?;
        return Ok((period_month, year, month, generated_at));
    }
    let row = sqlx::query(
        "SELECT to_char(now() AT TIME ZONE 'Asia/Ho_Chi_Minh', 'YYYY-MM') \
             AS period_month, now()::text AS generated_at",
    )
    .fetch_one(&state.pool)
    .await?;
    let period_month: String = row.try_get("period_month")?;
    let (_, year, month) = validate_period_month(&period_month)?;
    Ok((period_month, year, month, row.try_get("generated_at")?))
}

/// Month bounds as SQL expressions over `$2` year / `$3`
/// month, in the product timezone.
const MONTH_START: &str =
    "(make_date($2::int, $3::int, 1)::timestamp AT TIME ZONE 'Asia/Ho_Chi_Minh')";
const MONTH_END: &str = "((make_date($2::int, $3::int, 1) + interval '1 month')::timestamp \
     AT TIME ZONE 'Asia/Ho_Chi_Minh')";

struct LoadedReport {
    rows: Vec<ClassProfitRow>,
    totals: ClassProfitTotals,
    event_counts: HashMap<String, (i64, i64)>,
}

/// Loads the month facts of one center and aggregates them.
/// Every query is scoped to `center_id`, so no figure can
/// leak another center's classes or money.
async fn load_report(
    state: &AppState,
    center_id: &str,
    period_month: &str,
    year: i64,
    month: i64,
) -> Result<LoadedReport, ApiError> {
    let class_rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT c.id::text AS class_id, c.code AS class_code, \
             c.name AS class_name, c.status AS class_status, \
             c.course_id::text AS course_id, co.code AS course_code, \
             co.name AS course_name, u.full_name AS teacher_name, \
             c.capacity::bigint AS capacity, \
             (SELECT count(*) FROM enrollments e \
              WHERE e.class_id = c.id AND e.center_id = $1::uuid \
                AND e.deleted_at IS NULL AND e.status = 'active') \
                 AS active_enrollment_count, \
             (SELECT count(*) FROM enrollments e \
              WHERE e.class_id = c.id AND e.center_id = $1::uuid \
                AND e.deleted_at IS NULL AND e.status = 'deferred') \
                 AS deferred_enrollment_count, \
             (SELECT count(*) FROM class_sessions s \
              WHERE s.class_id = c.id AND s.center_id = $1::uuid \
                AND s.deleted_at IS NULL AND s.status <> 'cancelled' \
                AND s.starts_at >= {MONTH_START} \
                AND s.starts_at < {MONTH_END}) AS session_count, \
             (SELECT count(*) FROM class_sessions s \
              WHERE s.class_id = c.id AND s.center_id = $1::uuid \
                AND s.deleted_at IS NULL AND s.status = 'completed' \
                AND s.starts_at >= {MONTH_START} \
                AND s.starts_at < {MONTH_END}) \
                 AS completed_session_count \
         FROM classes c \
         JOIN courses co ON co.id = c.course_id \
             AND co.center_id = $1::uuid \
         LEFT JOIN users u ON u.id = c.teacher_id \
         WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
         ORDER BY c.code"
    )))
    .bind(center_id)
    .bind(year)
    .bind(month)
    .fetch_all(&state.pool)
    .await?;
    let mut classes = Vec::with_capacity(class_rows.len());
    for row in &class_rows {
        classes.push(ClassBase {
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            class_status: row.try_get("class_status")?,
            course_id: row.try_get("course_id")?,
            course_code: row.try_get("course_code")?,
            course_name: row.try_get("course_name")?,
            teacher_name: row.try_get("teacher_name")?,
            capacity: row.try_get("capacity")?,
            active_enrollment_count: row.try_get("active_enrollment_count")?,
            deferred_enrollment_count: row.try_get("deferred_enrollment_count")?,
            session_count: row.try_get("session_count")?,
            completed_session_count: row.try_get("completed_session_count")?,
        });
    }

    // Collections: invoice receipts of the month, plus paid
    // course orders with no live non-void invoice (their
    // money is not collected again through receipts).
    // Refunds: paid out in the month, negative.
    let event_rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT r.student_id::text AS student_id, \
             i.course_id::text AS course_id, r.amount_vnd, \
             false AS is_refund \
         FROM invoice_receipts r \
         JOIN tuition_invoices i ON i.id = r.invoice_id \
             AND i.center_id = $1::uuid AND i.deleted_at IS NULL \
             AND i.status <> 'void' \
         WHERE r.center_id = $1::uuid AND r.deleted_at IS NULL \
           AND r.created_at >= {MONTH_START} \
           AND r.created_at < {MONTH_END} \
         UNION ALL \
         SELECT o.student_id::text, o.course_id::text, \
             o.final_amount_vnd, false \
         FROM course_orders o \
         WHERE o.center_id = $1::uuid AND o.deleted_at IS NULL \
           AND o.status = 'paid' \
           AND COALESCE(o.paid_at, o.created_at) >= {MONTH_START} \
           AND COALESCE(o.paid_at, o.created_at) < {MONTH_END} \
           AND NOT EXISTS (SELECT 1 FROM tuition_invoices i \
               WHERE i.order_id = o.id AND i.center_id = $1::uuid \
                 AND i.deleted_at IS NULL AND i.status <> 'void') \
         UNION ALL \
         SELECT o.student_id::text, o.course_id::text, \
             -f.refund_amount_vnd, true \
         FROM course_refunds f \
         JOIN course_orders o ON o.id = f.order_id \
             AND o.center_id = $1::uuid \
         WHERE f.center_id = $1::uuid AND f.deleted_at IS NULL \
           AND f.status = 'paid' \
           AND f.paid_at >= {MONTH_START} \
           AND f.paid_at < {MONTH_END}"
    )))
    .bind(center_id)
    .bind(year)
    .bind(month)
    .fetch_all(&state.pool)
    .await?;
    let mut events = Vec::with_capacity(event_rows.len());
    for row in &event_rows {
        events.push(MoneyEvent {
            student_id: row.try_get("student_id")?,
            course_id: row.try_get("course_id")?,
            amount_vnd: row.try_get("amount_vnd")?,
            is_refund: row.try_get("is_refund")?,
        });
    }

    // Enrollment links for attribution: live classes of the
    // course the student is enrolled in (withdrawn rows are
    // soft-deleted and stay out).
    let link_rows = sqlx::query(
        "SELECT e.student_id::text AS student_id, \
             c.course_id::text AS course_id, c.id::text AS class_id \
         FROM enrollments e \
         JOIN classes c ON c.id = e.class_id \
             AND c.center_id = $1::uuid AND c.deleted_at IS NULL \
         WHERE e.center_id = $1::uuid AND e.deleted_at IS NULL \
           AND e.status IN ('active', 'deferred', 'completed') \
         ORDER BY c.code",
    )
    .bind(center_id)
    .fetch_all(&state.pool)
    .await?;
    let mut enrollment_links: HashMap<(String, String), Vec<String>> = HashMap::new();
    for row in &link_rows {
        let student_id: String = row.try_get("student_id")?;
        let course_id: String = row.try_get("course_id")?;
        let class_id: String = row.try_get("class_id")?;
        let entry = enrollment_links.entry((student_id, course_id)).or_default();
        if !entry.contains(&class_id) {
            entry.push(class_id);
        }
    }

    let cost_rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT p.class_id::text AS class_id, p.staff_role, \
             (p.amount_vnd - p.late_penalty_vnd) AS amount_vnd, \
             p.actual_minutes::bigint AS minutes \
         FROM payroll_session_lines p \
         JOIN payroll_runs run ON run.id = p.run_id \
             AND run.center_id = $1::uuid AND run.deleted_at IS NULL \
             AND run.status IN ('approved', 'paid') \
         WHERE p.center_id = $1::uuid AND p.deleted_at IS NULL \
           AND p.session_starts_at >= {MONTH_START} \
           AND p.session_starts_at < {MONTH_END}"
    )))
    .bind(center_id)
    .bind(year)
    .bind(month)
    .fetch_all(&state.pool)
    .await?;
    let mut payroll_costs = Vec::with_capacity(cost_rows.len());
    for row in &cost_rows {
        payroll_costs.push(PayrollCost {
            class_id: row.try_get("class_id")?,
            staff_role: row.try_get("staff_role")?,
            amount_vnd: row.try_get("amount_vnd")?,
            minutes: row.try_get("minutes")?,
        });
    }

    let center_row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT \
             (SELECT COALESCE(sum(o.amount_vnd), 0)::bigint \
              FROM practice_pack_orders o \
              WHERE o.center_id = $1::uuid AND o.deleted_at IS NULL \
                AND o.status = 'paid' \
                AND COALESCE(o.paid_at, o.created_at) >= {MONTH_START} \
                AND COALESCE(o.paid_at, o.created_at) < {MONTH_END}) \
                 AS practice_pack_revenue_vnd, \
             (SELECT COALESCE(sum(e.amount_vnd), 0)::bigint \
              FROM operating_cost_entries e \
              WHERE e.center_id = $1::uuid AND e.deleted_at IS NULL \
                AND e.period_month = $4) AS operating_cost_vnd, \
             (SELECT COALESCE(sum(l.kpi_bonus_vnd + l.allowance_vnd), 0)::bigint \
              FROM payroll_lines l \
              JOIN payroll_runs run ON run.id = l.run_id \
                  AND run.center_id = $1::uuid \
                  AND run.deleted_at IS NULL \
                  AND run.status IN ('approved', 'paid') \
                  AND run.period_year = $2::int \
                  AND run.period_month = $3::int \
              WHERE l.center_id = $1::uuid AND l.deleted_at IS NULL) \
                 AS unallocated_payroll_adjustment_vnd"
    )))
    .bind(center_id)
    .bind(year)
    .bind(month)
    .bind(period_month)
    .fetch_one(&state.pool)
    .await?;
    let center = CenterFigures {
        practice_pack_revenue: center_row.try_get("practice_pack_revenue_vnd")?,
        operating_cost: center_row.try_get("operating_cost_vnd")?,
        unallocated_payroll_adjustment: center_row.try_get("unallocated_payroll_adjustment_vnd")?,
    };

    let (rows, totals, event_counts) =
        build_report(&classes, &events, &enrollment_links, &payroll_costs, center);
    Ok(LoadedReport {
        rows,
        totals,
        event_counts,
    })
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/admin/analytics/class-profits` — the
/// per-class profit report of the caller's center.
#[utoipa::path(
    get,
    path = "/api/v1/admin/analytics/class-profits",
    tag = "analytics",
    description = "Per-class management profit report computed on read (feature 48, issue #61) over the caller's center only for one reporting month periodMonth YYYY-MM (default the current month in Asia/Ho_Chi_Minh; month boundaries in that timezone), paginated page/perPage (default 20, max 100) most profitable first, totals always covering every live class. Revenue is cash collected in the month: tuition invoice receipts plus paid course orders that have no live non-void invoice (so an invoiced order is never counted twice), minus course refunds paid out in the month. No money row carries a class, so a collection or refund is attributed to the live classes of its course the student is enrolled in (active/deferred/completed), split equally with the integer remainder to the first class by code so rows sum back to the center total; money matching no class stays as unattributed center revenue and paid practice-pack orders are center revenue only. Direct cost is teaching cost payroll traced to the class (payroll_session_lines of approved/paid runs, session starting in the month, net of late penalty, split teacher/assistant; draft runs are not a cost yet). Gross profit is attributed net revenue minus direct cost, margin in basis points (null when revenue is not positive); enrollment/fill figures are current state, session counts cover the month. Center net profit additionally subtracts the operating-cost ledger total of the month and the KPI bonus plus allowance of approved/paid payroll runs, which are not attributable to a class. No aggregate state is stored. Requires permission class-profit:read (SUPER_ADMIN/ACADEMIC_MANAGER only, the operating-cost finance gate; CLASS_COORDINATOR/TEACHER are not granted while the report carries payroll cost).",
    params(ClassProfitQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Per-class profit report page with center totals", body = Envelope<ClassProfitReport>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn class_profit_report(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ClassProfitQuery>,
) -> Result<Json<Envelope<ClassProfitReport>>, ApiError> {
    let center_id = authorize(&state, &headers).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (period_month, year, month, generated_at) =
        resolve_period(&state, query.period_month.as_deref()).await?;
    let loaded = load_report(&state, &center_id, &period_month, year, month).await?;
    let total = i64::try_from(loaded.rows.len()).unwrap_or(i64::MAX);
    let start = usize::try_from((page - 1).saturating_mul(per_page)).unwrap_or(usize::MAX);
    let items: Vec<ClassProfitRow> = loaded
        .rows
        .into_iter()
        .skip(start)
        .take(usize::try_from(per_page).unwrap_or(usize::MAX))
        .collect();
    Ok(Envelope::paged(
        ClassProfitReport {
            period_month,
            generated_at,
            totals: loaded.totals,
            items,
        },
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/admin/analytics/class-profits/{classId}` —
/// one class of the report with its event counts.
#[utoipa::path(
    get,
    path = "/api/v1/admin/analytics/class-profits/{classId}",
    tag = "analytics",
    description = "One class of the per-class profit report (feature 48, issue #61) for periodMonth YYYY-MM (default the current month in Asia/Ho_Chi_Minh), computed exactly like the report list so the row always matches it, plus the attributed collection and refund event counts behind the money figures. A class outside the caller's center or soft-deleted answers CLASS_NOT_FOUND. Requires permission class-profit:read (SUPER_ADMIN/ACADEMIC_MANAGER only).",
    params(("classId" = String, Path, description = "Class id"), ClassProfitDetailQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Class profit detail", body = Envelope<ClassProfitDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn class_profit_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Query(query): Query<ClassProfitDetailQuery>,
) -> Result<Json<Envelope<ClassProfitDetail>>, ApiError> {
    let center_id = authorize(&state, &headers).await?;
    let (period_month, year, month, generated_at) =
        resolve_period(&state, query.period_month.as_deref()).await?;
    let loaded = load_report(&state, &center_id, &period_month, year, month).await?;
    let row = loaded
        .rows
        .into_iter()
        .find(|row| row.class_id == class_id)
        .ok_or_else(class_not_found)?;
    let (revenue_event_count, refund_event_count) = loaded
        .event_counts
        .get(&class_id)
        .copied()
        .unwrap_or((0, 0));
    Ok(Envelope::ok(ClassProfitDetail {
        period_month,
        generated_at,
        class_profit: row,
        revenue_event_count,
        refund_event_count,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(ToString::to_string).collect()
    }

    fn class(class_id: &str, code: &str, course_id: &str) -> ClassBase {
        ClassBase {
            class_id: class_id.to_string(),
            class_code: code.to_string(),
            class_name: format!("Class {code}"),
            class_status: "ongoing".to_string(),
            course_id: course_id.to_string(),
            course_code: "CRS".to_string(),
            course_name: "Course".to_string(),
            teacher_name: Some("Teacher".to_string()),
            capacity: 20,
            active_enrollment_count: 10,
            deferred_enrollment_count: 1,
            session_count: 8,
            completed_session_count: 6,
        }
    }

    #[test]
    fn only_finance_roles_read_class_profit() {
        assert!(can_read_class_profit(&roles(&["SUPER_ADMIN"])));
        assert!(can_read_class_profit(&roles(&["ACADEMIC_MANAGER"])));
        // Coordinator reads KPIs but not payroll cost.
        assert!(!can_read_class_profit(&roles(&["CLASS_COORDINATOR"])));
        assert!(!can_read_class_profit(&roles(&["TEACHER"])));
        assert!(!can_read_class_profit(&roles(&["PLATFORM_ADMIN"])));
        assert!(!can_read_class_profit(&[]));
    }

    #[test]
    fn period_month_validation_is_strict() {
        assert_eq!(
            validate_period_month("2026-12").expect("valid"),
            ("2026-12".to_string(), 2026, 12)
        );
        for period in ["2026-13", "2026-00", "2026-1", "26-12", "2026/12", ""] {
            assert!(validate_period_month(period).is_err(), "{period}");
        }
    }

    #[test]
    fn split_amount_reconciles_for_collections_and_refunds() {
        assert_eq!(split_amount(100, 3), vec![34, 33, 33]);
        assert_eq!(split_amount(-100, 3), vec![-34, -33, -33]);
        assert_eq!(split_amount(7, 1), vec![7]);
        assert_eq!(split_amount(7, 0), Vec::<i64>::new());
    }

    #[test]
    fn margin_is_basis_points_with_null_on_non_positive_revenue() {
        assert_eq!(margin_basis_points(50, 200), Some(2_500));
        assert_eq!(margin_basis_points(-50, 200), Some(-2_500));
        assert_eq!(margin_basis_points(1, 3), Some(3_333));
        assert_eq!(margin_basis_points(10, 0), None);
        assert_eq!(margin_basis_points(10, -5), None);
    }

    #[test]
    fn report_attributes_splits_and_reconciles_with_center() {
        let classes = vec![class("c1", "A01", "k1"), class("c2", "A02", "k1")];
        let mut links: HashMap<(String, String), Vec<String>> = HashMap::new();
        // Student s1 sits in both classes of course k1.
        links.insert(
            ("s1".to_string(), "k1".to_string()),
            vec!["c1".to_string(), "c2".to_string()],
        );
        links.insert(("s2".to_string(), "k1".to_string()), vec!["c2".to_string()]);
        let events = vec![
            MoneyEvent {
                student_id: "s1".to_string(),
                course_id: Some("k1".to_string()),
                amount_vnd: 10_000_001,
                is_refund: false,
            },
            MoneyEvent {
                student_id: "s2".to_string(),
                course_id: Some("k1".to_string()),
                amount_vnd: 4_000_000,
                is_refund: false,
            },
            MoneyEvent {
                student_id: "s2".to_string(),
                course_id: Some("k1".to_string()),
                amount_vnd: -1_000_000,
                is_refund: true,
            },
            // No course: unattributed, never forced on a class.
            MoneyEvent {
                student_id: "s9".to_string(),
                course_id: None,
                amount_vnd: 500_000,
                is_refund: false,
            },
            // Course the student is not enrolled in: also
            // unattributed.
            MoneyEvent {
                student_id: "s9".to_string(),
                course_id: Some("k9".to_string()),
                amount_vnd: 700_000,
                is_refund: false,
            },
        ];
        let costs = vec![
            PayrollCost {
                class_id: "c1".to_string(),
                staff_role: "teacher".to_string(),
                amount_vnd: 2_000_000,
                minutes: 480,
            },
            PayrollCost {
                class_id: "c1".to_string(),
                staff_role: "assistant".to_string(),
                amount_vnd: 500_000,
                minutes: 240,
            },
            PayrollCost {
                class_id: "c2".to_string(),
                staff_role: "teacher".to_string(),
                amount_vnd: 3_000_000,
                minutes: 600,
            },
        ];
        let center = CenterFigures {
            practice_pack_revenue: 300_000,
            operating_cost: 1_000_000,
            unallocated_payroll_adjustment: 400_000,
        };
        let (rows, totals, counts) = build_report(&classes, &events, &links, &costs, center);

        // c1: half of 10,000,001 (remainder to first by code)
        // minus 2.5tr direct cost.
        let c1 = rows.iter().find(|row| row.class_id == "c1").expect("c1");
        assert_eq!(c1.gross_revenue_vnd, 5_000_001);
        assert_eq!(c1.revenue_vnd, 5_000_001);
        assert_eq!(c1.direct_cost_vnd, 2_500_000);
        assert_eq!(c1.gross_profit_vnd, 2_500_001);
        assert_eq!(c1.fill_rate_basis_points, Some(5_000));
        assert_eq!(c1.revenue_per_active_student_vnd, Some(500_000));
        // c2: other half + 4tr - 1tr refund - 3tr cost.
        let c2 = rows.iter().find(|row| row.class_id == "c2").expect("c2");
        assert_eq!(c2.gross_revenue_vnd, 9_000_000);
        assert_eq!(c2.refund_vnd, 1_000_000);
        assert_eq!(c2.revenue_vnd, 8_000_000);
        assert_eq!(c2.gross_profit_vnd, 5_000_000);
        assert_eq!(c2.gross_margin_basis_points, Some(6_250));
        // Most profitable first.
        assert_eq!(rows[0].class_id, "c2");
        assert_eq!(counts.get("c2"), Some(&(2, 1)));

        assert_eq!(totals.attributed_revenue_vnd, 13_000_001);
        assert_eq!(totals.unattributed_revenue_vnd, 1_200_000);
        assert_eq!(totals.total_revenue_vnd, 14_500_001);
        assert_eq!(totals.refund_vnd, 1_000_000);
        assert_eq!(totals.direct_cost_vnd, 5_500_000);
        assert_eq!(totals.gross_profit_vnd, 7_500_001);
        assert_eq!(totals.net_profit_vnd, 14_500_001 - 5_500_000 - 1_400_000);
        assert_eq!(totals.class_count, 2);
    }

    #[test]
    fn report_with_no_money_is_zero_filled() {
        let classes = vec![class("c1", "A01", "k1")];
        let (rows, totals, _) = build_report(
            &classes,
            &[],
            &HashMap::new(),
            &[],
            CenterFigures::default(),
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].revenue_vnd, 0);
        assert_eq!(rows[0].gross_margin_basis_points, None);
        assert_eq!(totals.total_revenue_vnd, 0);
        assert_eq!(totals.net_profit_vnd, 0);
        assert_eq!(totals.net_margin_basis_points, None);
    }
}
