//! HTTP handler for the operations analytics KPI summary
//! (phase 9, issue #13, FR-ANALYTICS-01).
//!
//! The summary is computed on read from the source tables of
//! the caller's center only: active/deferred enrollments of
//! planned/ongoing classes, class counts and seat capacity,
//! sessions and marked student attendance inside a bounded
//! recent window, paid course/practice-pack orders settled in
//! the same window (integer VND, the billing convention), the
//! churn intervention queue size (the exact care-queue read
//! model, so the number always matches
//! `GET /api/v1/coordinator/care-queue`), and a teacher load
//! summary over the window's sessions. No aggregate state is
//! stored, so every figure reconciles with its source rows.
//!
//! RBAC matrix section 3.2 names `analytics:read` for
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER` (whole center),
//! `CLASS_COORDINATOR` (campus/class scope; campus assignment
//! does not exist yet, so whole center like the other
//! coordinator reads) and TEACHER (own classes, no center-wide
//! finance). This slice carries paid revenue, so TEACHER is
//! not granted yet; a scoped non-finance teacher view waits
//! for its own slice. The permission alone is not enough: a
//! custom role granted `analytics:read` without one of the
//! matrix roles still reaches nothing, the same precedence as
//! the coordinator board. Platform-level accounts are refused:
//! analytics are tenant data.

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::coordinator::handler::{
    CARE_QUEUE_CTE, CHURN_CONSECUTIVE_ABSENCE_THRESHOLD, CHURN_MISSING_ASSIGNMENT_THRESHOLD,
};

/// Roles that read the KPI summary for the whole center (RBAC
/// matrix section 3.2). TEACHER is deliberately absent while
/// the summary carries center-wide revenue.
const ANALYTICS_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Default reporting window when `windowDays` is omitted: the
/// last 30 days, the monthly operations cadence.
const DEFAULT_WINDOW_DAYS: i64 = 30;
/// Window bounds: at least one day, at most one leap year, so
/// a summary never scans unbounded history.
const MIN_WINDOW_DAYS: i64 = 1;
const MAX_WINDOW_DAYS: i64 = 366;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsKpisQuery {
    /// Reporting window in days ending now, 1..=366; defaults
    /// to 30. Sessions, attendance and paid orders are counted
    /// inside the window; enrollment/class/churn figures are
    /// current state.
    pub window_days: Option<i64>,
}

/// Enrollment state of planned/ongoing classes right now.
#[derive(Serialize, ToSchema, Clone, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsEnrollmentKpis {
    /// Distinct students with at least one active enrollment.
    pub active_student_count: i64,
    pub active_enrollment_count: i64,
    pub deferred_enrollment_count: i64,
}

/// Class state right now; occupancy compares active
/// enrollments of planned/ongoing classes with their seats.
#[derive(Serialize, ToSchema, Clone, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsClassKpis {
    pub planned_class_count: i64,
    pub ongoing_class_count: i64,
    /// Planned + ongoing.
    pub open_class_count: i64,
    /// Sum of seat capacity over planned/ongoing classes.
    pub total_capacity: i64,
    /// Active enrollments / total capacity in basis points
    /// (10000 = 100%); null when there is no capacity. May
    /// exceed 10000 if capacity shrank below enrollment.
    pub seat_occupancy_basis_points: Option<i64>,
}

/// Sessions starting inside the window.
#[derive(Serialize, ToSchema, Clone, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsSessionKpis {
    pub session_count: i64,
    pub completed_session_count: i64,
    pub cancelled_session_count: i64,
}

/// Marked student attendance on non-cancelled sessions
/// starting inside the window. The rate counts present + late
/// over every marked row; excused rows stay in the
/// denominator, so the four status counts always reconcile
/// with `marked_count`.
#[derive(Serialize, ToSchema, Clone, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsAttendanceKpis {
    pub marked_count: i64,
    pub present_count: i64,
    pub late_count: i64,
    pub absent_count: i64,
    pub excused_count: i64,
    /// (present + late) / marked in basis points; null when
    /// nothing was marked in the window.
    pub attendance_rate_basis_points: Option<i64>,
}

/// Orders settled inside the window, integer VND like every
/// billing amount. A zero-price order settled at checkout
/// counts at its creation time when it has no `paid_at`.
#[derive(Serialize, ToSchema, Clone, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsRevenueKpis {
    pub paid_order_count: i64,
    pub course_revenue_vnd: i64,
    pub practice_pack_revenue_vnd: i64,
    /// Course + practice-pack revenue.
    pub paid_revenue_vnd: i64,
}

/// Teacher load over the window's non-cancelled sessions,
/// using the effective teacher (session assignment, else
/// class assignment).
#[derive(Serialize, ToSchema, Clone, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsTeacherKpis {
    /// Active accounts holding the TEACHER role.
    pub active_teacher_count: i64,
    /// Distinct effective teachers of window sessions.
    pub teachers_with_sessions_count: i64,
    /// Window sessions with an effective teacher.
    pub teacher_session_count: i64,
    /// Most window sessions carried by one teacher.
    pub max_teacher_session_count: i64,
    /// Teacher sessions / teachers with sessions, times 100
    /// (250 = 2.5 sessions each); null when nobody taught.
    pub average_teacher_sessions_x100: Option<i64>,
}

/// The operations KPI summary of one center.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsKpis {
    pub window_days: i64,
    /// Window start (inclusive), server timestamp text.
    pub window_start_at: String,
    /// When the summary was computed, server timestamp text.
    pub generated_at: String,
    pub enrollments: AnalyticsEnrollmentKpis,
    pub classes: AnalyticsClassKpis,
    pub sessions: AnalyticsSessionKpis,
    pub attendance: AnalyticsAttendanceKpis,
    /// Students currently in the churn intervention queue;
    /// identical to the care-queue total.
    pub churn_risk_count: i64,
    pub revenue: AnalyticsRevenueKpis,
    pub teachers: AnalyticsTeacherKpis,
}

// ---------------------------------------------------------------------
// Pure aggregation and validation
// ---------------------------------------------------------------------

/// Raw counts read from the source tables; [`summarize`]
/// derives every total and rate from them so the arithmetic
/// is unit-testable without a database.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
struct KpiCounts {
    active_student_count: i64,
    active_enrollment_count: i64,
    deferred_enrollment_count: i64,
    planned_class_count: i64,
    ongoing_class_count: i64,
    total_capacity: i64,
    session_count: i64,
    completed_session_count: i64,
    cancelled_session_count: i64,
    present_count: i64,
    late_count: i64,
    absent_count: i64,
    excused_count: i64,
    churn_risk_count: i64,
    paid_course_order_count: i64,
    course_revenue_vnd: i64,
    paid_practice_pack_order_count: i64,
    practice_pack_revenue_vnd: i64,
    active_teacher_count: i64,
    teachers_with_sessions_count: i64,
    teacher_session_count: i64,
    max_teacher_session_count: i64,
}

/// `numerator / denominator` in basis points, rounded to the
/// nearest point; null when the denominator is not positive.
/// Uses i128 internally so large counts cannot overflow.
fn rate_basis_points(numerator: i64, denominator: i64) -> Option<i64> {
    if denominator <= 0 {
        return None;
    }
    let scaled = i128::from(numerator) * 10_000;
    let denominator = i128::from(denominator);
    let rounded = (scaled + denominator / 2) / denominator;
    i64::try_from(rounded).ok()
}

/// `numerator / denominator` times 100, rounded; null when
/// the denominator is not positive.
fn average_x100(numerator: i64, denominator: i64) -> Option<i64> {
    if denominator <= 0 {
        return None;
    }
    let scaled = i128::from(numerator) * 100;
    let denominator = i128::from(denominator);
    let rounded = (scaled + denominator / 2) / denominator;
    i64::try_from(rounded).ok()
}

/// Validates the optional window; omitted means the default
/// monthly window.
fn validate_window_days(raw: Option<i64>) -> Result<i64, ApiError> {
    match raw {
        None => Ok(DEFAULT_WINDOW_DAYS),
        Some(days) if (MIN_WINDOW_DAYS..=MAX_WINDOW_DAYS).contains(&days) => Ok(days),
        Some(_) => Err(ApiError::validation(
            "windowDays must be between 1 and 366.",
        )),
    }
}

/// Whether the caller holds an analytics matrix role at all.
fn can_read_analytics(roles: &[String]) -> bool {
    roles
        .iter()
        .any(|role| ANALYTICS_ROLES.contains(&role.as_str()))
}

/// Derives the summary DTO from raw source counts.
fn summarize(
    window_days: i64,
    window_start_at: String,
    generated_at: String,
    counts: KpiCounts,
) -> AnalyticsKpis {
    let marked_count =
        counts.present_count + counts.late_count + counts.absent_count + counts.excused_count;
    AnalyticsKpis {
        window_days,
        window_start_at,
        generated_at,
        enrollments: AnalyticsEnrollmentKpis {
            active_student_count: counts.active_student_count,
            active_enrollment_count: counts.active_enrollment_count,
            deferred_enrollment_count: counts.deferred_enrollment_count,
        },
        classes: AnalyticsClassKpis {
            planned_class_count: counts.planned_class_count,
            ongoing_class_count: counts.ongoing_class_count,
            open_class_count: counts.planned_class_count + counts.ongoing_class_count,
            total_capacity: counts.total_capacity,
            seat_occupancy_basis_points: rate_basis_points(
                counts.active_enrollment_count,
                counts.total_capacity,
            ),
        },
        sessions: AnalyticsSessionKpis {
            session_count: counts.session_count,
            completed_session_count: counts.completed_session_count,
            cancelled_session_count: counts.cancelled_session_count,
        },
        attendance: AnalyticsAttendanceKpis {
            marked_count,
            present_count: counts.present_count,
            late_count: counts.late_count,
            absent_count: counts.absent_count,
            excused_count: counts.excused_count,
            attendance_rate_basis_points: rate_basis_points(
                counts.present_count + counts.late_count,
                marked_count,
            ),
        },
        churn_risk_count: counts.churn_risk_count,
        revenue: AnalyticsRevenueKpis {
            paid_order_count: counts.paid_course_order_count
                + counts.paid_practice_pack_order_count,
            course_revenue_vnd: counts.course_revenue_vnd,
            practice_pack_revenue_vnd: counts.practice_pack_revenue_vnd,
            paid_revenue_vnd: counts.course_revenue_vnd + counts.practice_pack_revenue_vnd,
        },
        teachers: AnalyticsTeacherKpis {
            active_teacher_count: counts.active_teacher_count,
            teachers_with_sessions_count: counts.teachers_with_sessions_count,
            teacher_session_count: counts.teacher_session_count,
            max_teacher_session_count: counts.max_teacher_session_count,
            average_teacher_sessions_x100: average_x100(
                counts.teacher_session_count,
                counts.teachers_with_sessions_count,
            ),
        },
    }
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

fn require_center(caller: &Authorized) -> Result<String, ApiError> {
    caller
        .center_id()
        .map(str::to_string)
        .ok_or_else(permission_denied)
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

// ---------------------------------------------------------------------
// Endpoint
// ---------------------------------------------------------------------

/// `GET /api/v1/admin/analytics/kpis` — the operations KPI
/// summary of the caller's center, computed on read.
#[utoipa::path(
    get,
    path = "/api/v1/admin/analytics/kpis",
    tag = "analytics",
    description = "Operations analytics KPI summary computed on read (FR-ANALYTICS-01) over the caller's center only: distinct active students and active/deferred enrollments of planned/ongoing classes, planned/ongoing/open class counts with total seat capacity and seat occupancy in basis points, sessions starting in the window (windowDays 1..=366, default 30; total/completed/cancelled), marked student attendance on non-cancelled window sessions by status with the (present+late)/marked rate in basis points (null when nothing was marked), the current churn intervention queue size identical to GET /api/v1/coordinator/care-queue, paid course and practice-pack orders settled in the window with revenue in integer VND (a zero-price order settled at checkout counts at creation when it has no paid timestamp), and teacher load over non-cancelled window sessions by effective teacher (session assignment, else class assignment). Enrollment, class and churn figures are current state; session, attendance, revenue and teacher figures cover the window. No aggregate state is stored. Requires permission analytics:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center; TEACHER is not granted while the summary carries center-wide revenue).",
    params(AnalyticsKpisQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Operations KPI summary", body = Envelope<AnalyticsKpis>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn analytics_kpis(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AnalyticsKpisQuery>,
) -> Result<Json<Envelope<AnalyticsKpis>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "analytics:read").await?;
    let center_id = require_center(&caller)?;
    if !can_read_analytics(&caller_roles(&state, &caller).await?) {
        return Err(permission_denied());
    }
    let window_days = validate_window_days(query.window_days)?;

    // One aggregate row; every subquery is scoped to the
    // caller's center and live (not soft-deleted) rows, so no
    // figure can leak another center's data. $1 center id,
    // $2 window days.
    let row = sqlx::query(
        "WITH window_bounds AS ( \
             SELECT now() AS generated_at, \
                 now() - make_interval(days => $2::int) AS window_start_at \
         ), open_classes AS ( \
             SELECT id, capacity FROM classes \
             WHERE center_id = $1::uuid AND deleted_at IS NULL \
               AND status IN ('planned', 'ongoing') \
         ), window_sessions AS ( \
             SELECT s.id, s.status, \
                 COALESCE(s.teacher_id, c.teacher_id) AS teacher_id \
             FROM class_sessions s \
             JOIN classes c ON c.id = s.class_id \
                 AND c.center_id = $1::uuid AND c.deleted_at IS NULL \
             CROSS JOIN window_bounds w \
             WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
               AND s.starts_at >= w.window_start_at \
               AND s.starts_at <= w.generated_at \
         ), teacher_load AS ( \
             SELECT teacher_id, count(*) AS session_count \
             FROM window_sessions \
             WHERE status <> 'cancelled' AND teacher_id IS NOT NULL \
             GROUP BY teacher_id \
         ) \
         SELECT \
             (SELECT w.window_start_at::text FROM window_bounds w) \
                 AS window_start_at, \
             (SELECT w.generated_at::text FROM window_bounds w) \
                 AS generated_at, \
             (SELECT count(DISTINCT e.student_id) FROM enrollments e \
              JOIN open_classes oc ON oc.id = e.class_id \
              WHERE e.center_id = $1::uuid AND e.deleted_at IS NULL \
                AND e.status = 'active') AS active_student_count, \
             (SELECT count(*) FROM enrollments e \
              JOIN open_classes oc ON oc.id = e.class_id \
              WHERE e.center_id = $1::uuid AND e.deleted_at IS NULL \
                AND e.status = 'active') AS active_enrollment_count, \
             (SELECT count(*) FROM enrollments e \
              JOIN open_classes oc ON oc.id = e.class_id \
              WHERE e.center_id = $1::uuid AND e.deleted_at IS NULL \
                AND e.status = 'deferred') AS deferred_enrollment_count, \
             (SELECT count(*) FROM classes \
              WHERE center_id = $1::uuid AND deleted_at IS NULL \
                AND status = 'planned') AS planned_class_count, \
             (SELECT count(*) FROM classes \
              WHERE center_id = $1::uuid AND deleted_at IS NULL \
                AND status = 'ongoing') AS ongoing_class_count, \
             (SELECT COALESCE(sum(capacity), 0)::bigint FROM open_classes) \
                 AS total_capacity, \
             (SELECT count(*) FROM window_sessions) AS session_count, \
             (SELECT count(*) FROM window_sessions \
              WHERE status = 'completed') AS completed_session_count, \
             (SELECT count(*) FROM window_sessions \
              WHERE status = 'cancelled') AS cancelled_session_count, \
             (SELECT count(*) FROM student_attendance sa \
              JOIN window_sessions ws ON ws.id = sa.session_id \
                  AND ws.status <> 'cancelled' \
              WHERE sa.center_id = $1::uuid AND sa.deleted_at IS NULL \
                AND sa.status = 'present') AS present_count, \
             (SELECT count(*) FROM student_attendance sa \
              JOIN window_sessions ws ON ws.id = sa.session_id \
                  AND ws.status <> 'cancelled' \
              WHERE sa.center_id = $1::uuid AND sa.deleted_at IS NULL \
                AND sa.status = 'late') AS late_count, \
             (SELECT count(*) FROM student_attendance sa \
              JOIN window_sessions ws ON ws.id = sa.session_id \
                  AND ws.status <> 'cancelled' \
              WHERE sa.center_id = $1::uuid AND sa.deleted_at IS NULL \
                AND sa.status = 'absent') AS absent_count, \
             (SELECT count(*) FROM student_attendance sa \
              JOIN window_sessions ws ON ws.id = sa.session_id \
                  AND ws.status <> 'cancelled' \
              WHERE sa.center_id = $1::uuid AND sa.deleted_at IS NULL \
                AND sa.status = 'excused') AS excused_count, \
             (SELECT count(*) FROM course_orders o \
              CROSS JOIN window_bounds w \
              WHERE o.center_id = $1::uuid AND o.deleted_at IS NULL \
                AND o.status = 'paid' \
                AND COALESCE(o.paid_at, o.created_at) >= w.window_start_at \
                AND COALESCE(o.paid_at, o.created_at) <= w.generated_at) \
                 AS paid_course_order_count, \
             (SELECT COALESCE(sum(o.final_amount_vnd), 0)::bigint \
              FROM course_orders o CROSS JOIN window_bounds w \
              WHERE o.center_id = $1::uuid AND o.deleted_at IS NULL \
                AND o.status = 'paid' \
                AND COALESCE(o.paid_at, o.created_at) >= w.window_start_at \
                AND COALESCE(o.paid_at, o.created_at) <= w.generated_at) \
                 AS course_revenue_vnd, \
             (SELECT count(*) FROM practice_pack_orders o \
              CROSS JOIN window_bounds w \
              WHERE o.center_id = $1::uuid AND o.deleted_at IS NULL \
                AND o.status = 'paid' \
                AND COALESCE(o.paid_at, o.created_at) >= w.window_start_at \
                AND COALESCE(o.paid_at, o.created_at) <= w.generated_at) \
                 AS paid_practice_pack_order_count, \
             (SELECT COALESCE(sum(o.amount_vnd), 0)::bigint \
              FROM practice_pack_orders o CROSS JOIN window_bounds w \
              WHERE o.center_id = $1::uuid AND o.deleted_at IS NULL \
                AND o.status = 'paid' \
                AND COALESCE(o.paid_at, o.created_at) >= w.window_start_at \
                AND COALESCE(o.paid_at, o.created_at) <= w.generated_at) \
                 AS practice_pack_revenue_vnd, \
             (SELECT count(DISTINCT u.id) FROM users u \
              JOIN user_roles ur ON ur.user_id = u.id \
              JOIN roles r ON r.id = ur.role_id AND r.code = 'TEACHER' \
              WHERE u.center_id = $1::uuid AND u.status = 'active') \
                 AS active_teacher_count, \
             (SELECT count(*) FROM teacher_load) \
                 AS teachers_with_sessions_count, \
             (SELECT COALESCE(sum(session_count), 0)::bigint \
              FROM teacher_load) AS teacher_session_count, \
             (SELECT COALESCE(max(session_count), 0)::bigint \
              FROM teacher_load) AS max_teacher_session_count",
    )
    .bind(&center_id)
    .bind(window_days)
    .fetch_one(&state.pool)
    .await?;

    // The churn figure reuses the care-queue read model
    // verbatim, so it always equals that queue's total.
    let churn_risk_count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "{CARE_QUEUE_CTE}SELECT count(*) FROM queue"
    )))
    .bind(&center_id)
    .bind(CHURN_CONSECUTIVE_ABSENCE_THRESHOLD)
    .bind(CHURN_MISSING_ASSIGNMENT_THRESHOLD)
    .fetch_one(&state.pool)
    .await?;

    let counts = KpiCounts {
        active_student_count: row.try_get("active_student_count")?,
        active_enrollment_count: row.try_get("active_enrollment_count")?,
        deferred_enrollment_count: row.try_get("deferred_enrollment_count")?,
        planned_class_count: row.try_get("planned_class_count")?,
        ongoing_class_count: row.try_get("ongoing_class_count")?,
        total_capacity: row.try_get("total_capacity")?,
        session_count: row.try_get("session_count")?,
        completed_session_count: row.try_get("completed_session_count")?,
        cancelled_session_count: row.try_get("cancelled_session_count")?,
        present_count: row.try_get("present_count")?,
        late_count: row.try_get("late_count")?,
        absent_count: row.try_get("absent_count")?,
        excused_count: row.try_get("excused_count")?,
        churn_risk_count,
        paid_course_order_count: row.try_get("paid_course_order_count")?,
        course_revenue_vnd: row.try_get("course_revenue_vnd")?,
        paid_practice_pack_order_count: row.try_get("paid_practice_pack_order_count")?,
        practice_pack_revenue_vnd: row.try_get("practice_pack_revenue_vnd")?,
        active_teacher_count: row.try_get("active_teacher_count")?,
        teachers_with_sessions_count: row.try_get("teachers_with_sessions_count")?,
        teacher_session_count: row.try_get("teacher_session_count")?,
        max_teacher_session_count: row.try_get("max_teacher_session_count")?,
    };
    Ok(Envelope::ok(summarize(
        window_days,
        row.try_get("window_start_at")?,
        row.try_get("generated_at")?,
        counts,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn window_defaults_to_thirty_days_and_is_bounded() {
        assert_eq!(validate_window_days(None).unwrap(), 30);
        assert_eq!(validate_window_days(Some(1)).unwrap(), 1);
        assert_eq!(validate_window_days(Some(366)).unwrap(), 366);
        assert!(validate_window_days(Some(0)).is_err());
        assert!(validate_window_days(Some(-7)).is_err());
        assert!(validate_window_days(Some(367)).is_err());
    }

    #[test]
    fn only_matrix_roles_read_analytics() {
        assert!(can_read_analytics(&roles(&["SUPER_ADMIN"])));
        assert!(can_read_analytics(&roles(&["ACADEMIC_MANAGER"])));
        assert!(can_read_analytics(&roles(&["CLASS_COORDINATOR"])));
        assert!(can_read_analytics(&roles(&["TEACHER", "ACADEMIC_MANAGER"])));
        // Teacher alone stays out while revenue is included.
        assert!(!can_read_analytics(&roles(&["TEACHER"])));
        assert!(!can_read_analytics(&roles(&["STUDENT", "PARENT"])));
        assert!(!can_read_analytics(&roles(&["PLATFORM_ADMIN"])));
        assert!(!can_read_analytics(&[]));
    }

    #[test]
    fn rates_are_basis_points_with_null_on_empty_denominator() {
        assert_eq!(rate_basis_points(0, 0), None);
        assert_eq!(rate_basis_points(5, 0), None);
        assert_eq!(rate_basis_points(0, 10), Some(0));
        assert_eq!(rate_basis_points(10, 10), Some(10_000));
        assert_eq!(rate_basis_points(1, 3), Some(3_333));
        assert_eq!(rate_basis_points(2, 3), Some(6_667));
        // Over-capacity stays visible instead of clamping.
        assert_eq!(rate_basis_points(12, 10), Some(12_000));
        assert_eq!(average_x100(5, 2), Some(250));
        assert_eq!(average_x100(1, 3), Some(33));
        assert_eq!(average_x100(5, 0), None);
    }

    #[test]
    fn summarize_derives_totals_that_reconcile_with_sources() {
        let summary = summarize(
            30,
            "2026-11-18T00:00:00+07".to_string(),
            "2026-12-18T00:00:00+07".to_string(),
            KpiCounts {
                active_student_count: 40,
                active_enrollment_count: 55,
                deferred_enrollment_count: 3,
                planned_class_count: 2,
                ongoing_class_count: 6,
                total_capacity: 100,
                session_count: 90,
                completed_session_count: 80,
                cancelled_session_count: 4,
                present_count: 700,
                late_count: 50,
                absent_count: 40,
                excused_count: 10,
                churn_risk_count: 7,
                paid_course_order_count: 12,
                course_revenue_vnd: 24_000_000,
                paid_practice_pack_order_count: 3,
                practice_pack_revenue_vnd: 1_500_000,
                active_teacher_count: 9,
                teachers_with_sessions_count: 6,
                teacher_session_count: 84,
                max_teacher_session_count: 20,
            },
        );
        assert_eq!(summary.classes.open_class_count, 8);
        assert_eq!(summary.classes.seat_occupancy_basis_points, Some(5_500));
        assert_eq!(summary.attendance.marked_count, 800);
        // (700 + 50) / 800 = 93.75%.
        assert_eq!(summary.attendance.attendance_rate_basis_points, Some(9_375));
        assert_eq!(summary.churn_risk_count, 7);
        assert_eq!(summary.revenue.paid_order_count, 15);
        assert_eq!(summary.revenue.paid_revenue_vnd, 25_500_000);
        assert_eq!(summary.teachers.average_teacher_sessions_x100, Some(1_400));
    }

    #[test]
    fn summarize_empty_center_is_zeroes_and_null_rates() {
        let summary = summarize(
            7,
            "start".to_string(),
            "now".to_string(),
            KpiCounts::default(),
        );
        assert_eq!(summary.window_days, 7);
        assert_eq!(summary.classes.open_class_count, 0);
        assert_eq!(summary.classes.seat_occupancy_basis_points, None);
        assert_eq!(summary.attendance.marked_count, 0);
        assert_eq!(summary.attendance.attendance_rate_basis_points, None);
        assert_eq!(summary.revenue.paid_revenue_vnd, 0);
        assert_eq!(summary.teachers.average_teacher_sessions_x100, None);
    }
}
