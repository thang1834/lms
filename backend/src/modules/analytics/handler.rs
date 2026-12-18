//! HTTP handlers for the operations analytics KPI summary
//! (phase 9, issue #13, FR-ANALYTICS-01), the churn risk
//! radar (FR-ANALYTICS-02) and the teacher performance
//! matrix (FR-ANALYTICS-03).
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
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::coordinator::handler::{
    CareQueueClass, CARE_QUEUE_CTE, CHURN_CONSECUTIVE_ABSENCE_THRESHOLD,
    CHURN_MISSING_ASSIGNMENT_THRESHOLD,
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
/// Churn radar cumulative-attendance threshold
/// (FR-ANALYTICS-02 criterion 2): a student whose cumulative
/// (present + late) / marked rate over actively enrolled
/// planned/ongoing classes falls strictly below 70% is
/// flagged `low_attendance`. The comparison uses the rounded
/// basis-point rate the response reports, so the flag and the
/// displayed percentage never disagree. Named constant, not
/// per-center configuration: no operations settings table
/// exists yet, like the care-queue thresholds.
const CHURN_LOW_ATTENDANCE_RATE_BASIS_POINTS: i64 = 7_000;
/// Minimum marked sessions before the cumulative rate is
/// judged at all: below this many marks a single absence
/// swings the rate past the threshold, so the student is
/// only flagged by the other reasons. Assumption awaiting
/// the project owner's decision.
const CHURN_LOW_ATTENDANCE_MIN_MARKED: i64 = 5;
/// Churn radar average-score threshold (FR-ANALYTICS-02
/// criterion 3): a weighted average graded-assignment score
/// strictly below 50/100 (5000 basis points of the assignment
/// scale, `score / max_score` weighted by `assignments.weight`
/// exactly like the class gradebook) is flagged
/// `low_average_score`. Compared on the rounded basis-point
/// average the response reports.
const CHURN_LOW_AVERAGE_SCORE_BASIS_POINTS: i64 = 5_000;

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

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsTeachersQuery {
    /// Reporting window in days ending now, 1..=366; defaults
    /// to 30. Sessions, feedback, check-ins and student
    /// attendance cover sessions starting in the window;
    /// grading covers submissions graded in the window and
    /// capstone results cover defenses scheduled in the window.
    pub window_days: Option<i64>,
}

/// One teacher row of the performance matrix (FR-ANALYTICS-03).
/// Every rate is null when its denominator is empty, so a
/// teacher with no source rows never reads as 0% or 100%.
/// Session-based figures use the effective teacher (session
/// assignment, else class assignment) of non-cancelled
/// sessions starting in the window, exactly like the KPI
/// summary's teacher load.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsTeacherMatrixRow {
    pub teacher_id: String,
    pub display_name: String,
    /// Non-cancelled window sessions taught as effective
    /// teacher.
    pub session_count: i64,
    /// Student session-feedback ratings (1..=5) on those
    /// sessions.
    pub feedback_count: i64,
    /// Mean feedback rating times 100 (467 = 4.67/5); null
    /// when no feedback was given.
    pub feedback_average_x100: Option<i64>,
    /// Teacher check-ins recorded for window sessions.
    pub check_in_count: i64,
    pub on_time_check_in_count: i64,
    pub late_check_in_count: i64,
    /// On-time / checked-in in basis points; null when the
    /// teacher never checked in. Sessions taught without a
    /// check-in are reported separately instead of silently
    /// counting as on time or late.
    pub punctuality_rate_basis_points: Option<i64>,
    /// Window sessions taught with no teacher check-in row for
    /// this teacher (includes sessions still in progress).
    pub missing_check_in_count: i64,
    /// Submissions this teacher personally graded in the
    /// window (`graded_by`); grading by a TA or manager is
    /// never credited to the class teacher.
    pub graded_submission_count: i64,
    /// Mean submitted-to-graded turnaround in hours times 100
    /// (1234 = 12.34 hours); null when nothing was graded.
    pub average_grading_turnaround_hours_x100: Option<i64>,
    /// Marked student attendance on this teacher's window
    /// sessions.
    pub attendance_marked_count: i64,
    /// (present + late) / marked in basis points, excused in
    /// the denominator like the KPI summary; null when
    /// nothing was marked.
    pub attendance_rate_basis_points: Option<i64>,
    /// Capstone projects of classes currently assigned to this
    /// teacher whose defense was scheduled in the window and
    /// whose current status is finalized (`passed` or
    /// `revision_required`). There is no mentor/responsible-
    /// teacher field or finalized timestamp on a project, so
    /// attribution follows the current class teacher and the
    /// scheduled defense time; a project sent back for
    /// revision and resubmitted no longer counts as finalized.
    pub capstone_finalized_count: i64,
    pub capstone_passed_count: i64,
    /// Passed / finalized in basis points; null when no
    /// capstone defense finalized in the window.
    pub capstone_pass_rate_basis_points: Option<i64>,
}

/// The teacher performance matrix of one center: every active
/// TEACHER account plus anyone with teaching activity in the
/// window (effectively taught or checked in to a session, is
/// the current teacher of a class with a finalized capstone
/// defense, or graded submissions while holding the TEACHER
/// role), sorted by feedback average descending with
/// unrated teachers last, then feedback count, session count
/// and display name.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsTeacherMatrix {
    pub window_days: i64,
    /// Window start (inclusive), server timestamp text.
    pub window_start_at: String,
    /// When the matrix was computed, server timestamp text.
    pub generated_at: String,
    pub teachers: Vec<AnalyticsTeacherMatrixRow>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsChurnRiskQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// One flagged student of the churn risk radar
/// (FR-ANALYTICS-02), computed on read as current state like
/// the care queue: the reasons that flagged them, the
/// underlying metric behind every reason and the latest care
/// log with its follow-up appointment. The first two reasons
/// come from the exact care-queue read model, so their
/// metrics always match `GET /api/v1/coordinator/care-queue`;
/// `low_attendance` and `low_average_score` are the radar's
/// wider net, so the radar total can exceed the KPI summary's
/// churn count (which stays the care-queue total).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsChurnRiskItem {
    pub student_id: String,
    pub student_name: String,
    pub student_email: String,
    /// Planned/ongoing classes the student is actively
    /// enrolled in.
    pub classes: Vec<CareQueueClass>,
    /// `CRITICAL` when the student carries at least two
    /// reasons or either care-queue reason (the red flag of
    /// FR-COORD-CARE-01); `WARNING` when only the radar's
    /// wider reasons apply.
    pub severity: String,
    /// Any of `consecutive_absences`, `missing_assignments`,
    /// `low_attendance`, `low_average_score`, in that order.
    pub reasons: Vec<String>,
    /// Leading run of unexcused absences among the most
    /// recent marked sessions (care-queue metric).
    pub consecutive_absence_count: i64,
    /// Overdue published assignments without a live
    /// submission (care-queue metric).
    pub missing_assignment_count: i64,
    /// Start of the most recent marked session when it was an
    /// unexcused absence; null otherwise.
    pub last_absent_session_at: Option<String>,
    /// Earliest deadline among the missing assignments; null
    /// when none are missing.
    pub oldest_missing_assignment_due_at: Option<String>,
    /// Cumulative marked attendance over actively enrolled
    /// planned/ongoing classes (non-cancelled sessions that
    /// already started).
    pub attendance_marked_count: i64,
    /// Cumulative present + late marks behind the rate.
    pub attendance_attended_count: i64,
    /// Cumulative (present + late) / marked in basis points,
    /// excused in the denominator like the KPI summary; null
    /// when nothing was ever marked. `low_attendance` needs
    /// this strictly below 7000 (70%) over at least 5 marks.
    pub attendance_rate_basis_points: Option<i64>,
    /// Graded submissions of published assignments of actively
    /// enrolled planned/ongoing classes.
    pub graded_assignment_count: i64,
    /// Weighted average graded score in basis points of the
    /// assignment scale (5000 = 50/100): each submission
    /// contributes `score / max_score * weight`, divided by
    /// the summed weights, exactly like the class gradebook;
    /// null when nothing was graded. `low_average_score`
    /// needs this strictly below 5000.
    pub average_score_basis_points: Option<i64>,
    /// Latest care log time; null when outreach was never
    /// recorded.
    pub last_care_log_at: Option<String>,
    /// Who the latest care log contacted; null with no log.
    pub last_contacted_party: Option<String>,
    /// Reason category of the latest care log; null with no
    /// log.
    pub last_reason_category: Option<String>,
    /// Follow-up appointment of the latest care log; null
    /// when none was agreed.
    pub next_follow_up_at: Option<String>,
    /// True when that follow-up appointment is already past.
    pub follow_up_overdue: bool,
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

/// Raw per-teacher counts read from the source tables;
/// [`teacher_matrix_row`] derives every rate from them so the
/// arithmetic is unit-testable without a database.
#[derive(Default, Clone, PartialEq, Eq, Debug)]
struct TeacherCounts {
    teacher_id: String,
    display_name: String,
    session_count: i64,
    feedback_count: i64,
    feedback_rating_sum: i64,
    check_in_count: i64,
    on_time_check_in_count: i64,
    late_check_in_count: i64,
    missing_check_in_count: i64,
    graded_submission_count: i64,
    grading_turnaround_seconds_sum: i64,
    attendance_marked_count: i64,
    attendance_attended_count: i64,
    capstone_finalized_count: i64,
    capstone_passed_count: i64,
}

/// Mean turnaround in hours times 100 from a sum of seconds;
/// null when nothing was graded. Rounded to the nearest
/// hundredth of an hour, i128 internally like the rates.
fn average_turnaround_hours_x100(seconds_sum: i64, graded_count: i64) -> Option<i64> {
    if graded_count <= 0 {
        return None;
    }
    let scaled = i128::from(seconds_sum) * 100;
    let denominator = i128::from(graded_count) * 3_600;
    let rounded = (scaled + denominator / 2) / denominator;
    i64::try_from(rounded).ok()
}

/// Derives one matrix row from raw source counts.
fn teacher_matrix_row(counts: TeacherCounts) -> AnalyticsTeacherMatrixRow {
    AnalyticsTeacherMatrixRow {
        feedback_average_x100: average_x100(counts.feedback_rating_sum, counts.feedback_count),
        punctuality_rate_basis_points: rate_basis_points(
            counts.on_time_check_in_count,
            counts.check_in_count,
        ),
        average_grading_turnaround_hours_x100: average_turnaround_hours_x100(
            counts.grading_turnaround_seconds_sum,
            counts.graded_submission_count,
        ),
        attendance_rate_basis_points: rate_basis_points(
            counts.attendance_attended_count,
            counts.attendance_marked_count,
        ),
        capstone_pass_rate_basis_points: rate_basis_points(
            counts.capstone_passed_count,
            counts.capstone_finalized_count,
        ),
        teacher_id: counts.teacher_id,
        display_name: counts.display_name,
        session_count: counts.session_count,
        feedback_count: counts.feedback_count,
        check_in_count: counts.check_in_count,
        on_time_check_in_count: counts.on_time_check_in_count,
        late_check_in_count: counts.late_check_in_count,
        missing_check_in_count: counts.missing_check_in_count,
        graded_submission_count: counts.graded_submission_count,
        attendance_marked_count: counts.attendance_marked_count,
        capstone_finalized_count: counts.capstone_finalized_count,
        capstone_passed_count: counts.capstone_passed_count,
    }
}

/// Ranking order: feedback average descending, unrated
/// teachers last; ties break on feedback count, then session
/// count, then display name and id so the order is stable.
fn sort_teacher_matrix(rows: &mut [AnalyticsTeacherMatrixRow]) {
    rows.sort_by(|a, b| {
        b.feedback_average_x100
            .cmp(&a.feedback_average_x100)
            .then_with(|| b.feedback_count.cmp(&a.feedback_count))
            .then_with(|| b.session_count.cmp(&a.session_count))
            .then_with(|| a.display_name.cmp(&b.display_name))
            .then_with(|| a.teacher_id.cmp(&b.teacher_id))
    });
}

/// Raw per-student radar metrics read from the source tables;
/// [`churn_risk_item`] derives the reasons, severity and rates
/// from them so the classification is unit-testable without a
/// database. The first fields are the care-queue read model's
/// own metrics, reused verbatim.
#[derive(Default, Clone)]
struct ChurnRiskCounts {
    student_id: String,
    student_name: String,
    student_email: String,
    classes: Vec<CareQueueClass>,
    consecutive_absence_count: i64,
    missing_assignment_count: i64,
    last_absent_session_at: Option<String>,
    oldest_missing_assignment_due_at: Option<String>,
    attendance_marked_count: i64,
    attendance_attended_count: i64,
    graded_assignment_count: i64,
    average_score_basis_points: Option<i64>,
    last_care_log_at: Option<String>,
    last_contacted_party: Option<String>,
    last_reason_category: Option<String>,
    next_follow_up_at: Option<String>,
    follow_up_overdue: bool,
}

/// Why a student is on the churn risk radar
/// (FR-ANALYTICS-02). The first two are the care queue's red
/// flags; the last two widen the net to cumulative attendance
/// and average graded score.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ChurnRiskReason {
    ConsecutiveAbsences,
    MissingAssignments,
    LowAttendance,
    LowAverageScore,
}

impl ChurnRiskReason {
    fn as_str(self) -> &'static str {
        match self {
            ChurnRiskReason::ConsecutiveAbsences => "consecutive_absences",
            ChurnRiskReason::MissingAssignments => "missing_assignments",
            ChurnRiskReason::LowAttendance => "low_attendance",
            ChurnRiskReason::LowAverageScore => "low_average_score",
        }
    }
}

/// Pure radar classification over the four metrics. The
/// care-queue thresholds are the shared constants, so a
/// student flagged there is always flagged here for the same
/// reason; cumulative attendance additionally needs the
/// minimum marked sample, and an empty denominator (no marks,
/// no graded work) never flags.
fn churn_risk_reasons(counts: &ChurnRiskCounts) -> Vec<ChurnRiskReason> {
    let mut reasons = Vec::new();
    if counts.consecutive_absence_count >= CHURN_CONSECUTIVE_ABSENCE_THRESHOLD {
        reasons.push(ChurnRiskReason::ConsecutiveAbsences);
    }
    if counts.missing_assignment_count >= CHURN_MISSING_ASSIGNMENT_THRESHOLD {
        reasons.push(ChurnRiskReason::MissingAssignments);
    }
    if counts.attendance_marked_count >= CHURN_LOW_ATTENDANCE_MIN_MARKED {
        if let Some(rate) = rate_basis_points(
            counts.attendance_attended_count,
            counts.attendance_marked_count,
        ) {
            if rate < CHURN_LOW_ATTENDANCE_RATE_BASIS_POINTS {
                reasons.push(ChurnRiskReason::LowAttendance);
            }
        }
    }
    if counts.graded_assignment_count > 0 {
        if let Some(average) = counts.average_score_basis_points {
            if average < CHURN_LOW_AVERAGE_SCORE_BASIS_POINTS {
                reasons.push(ChurnRiskReason::LowAverageScore);
            }
        }
    }
    reasons
}

/// Severity label of a flagged student: `CRITICAL` with at
/// least two reasons or either care-queue red flag, else
/// `WARNING` (only the radar's wider reasons). Assumption
/// awaiting the project owner's decision.
fn churn_risk_severity(reasons: &[ChurnRiskReason]) -> &'static str {
    let care_queue_flag = reasons.iter().any(|reason| {
        matches!(
            reason,
            ChurnRiskReason::ConsecutiveAbsences | ChurnRiskReason::MissingAssignments
        )
    });
    if reasons.len() >= 2 || care_queue_flag {
        "CRITICAL"
    } else {
        "WARNING"
    }
}

/// Derives one radar item from raw metrics; `None` when no
/// reason flags the student, so unflagged candidates never
/// reach the response.
fn churn_risk_item(counts: ChurnRiskCounts) -> Option<AnalyticsChurnRiskItem> {
    let reasons = churn_risk_reasons(&counts);
    if reasons.is_empty() {
        return None;
    }
    Some(AnalyticsChurnRiskItem {
        severity: churn_risk_severity(&reasons).to_string(),
        reasons: reasons
            .iter()
            .map(|reason| reason.as_str().to_string())
            .collect(),
        attendance_rate_basis_points: rate_basis_points(
            counts.attendance_attended_count,
            counts.attendance_marked_count,
        ),
        student_id: counts.student_id,
        student_name: counts.student_name,
        student_email: counts.student_email,
        classes: counts.classes,
        consecutive_absence_count: counts.consecutive_absence_count,
        missing_assignment_count: counts.missing_assignment_count,
        last_absent_session_at: counts.last_absent_session_at,
        oldest_missing_assignment_due_at: counts.oldest_missing_assignment_due_at,
        attendance_marked_count: counts.attendance_marked_count,
        attendance_attended_count: counts.attendance_attended_count,
        graded_assignment_count: counts.graded_assignment_count,
        average_score_basis_points: counts.average_score_basis_points,
        last_care_log_at: counts.last_care_log_at,
        last_contacted_party: counts.last_contacted_party,
        last_reason_category: counts.last_reason_category,
        next_follow_up_at: counts.next_follow_up_at,
        follow_up_overdue: counts.follow_up_overdue,
    })
}

/// Radar order: most reasons first, then `CRITICAL` before
/// `WARNING`, overdue follow-ups, the largest
/// missing-assignment and absence counts, the lowest
/// cumulative attendance and average score (unmeasured last),
/// then name and id so the order is stable across pages.
fn sort_churn_risk(items: &mut [AnalyticsChurnRiskItem]) {
    items.sort_by(|a, b| {
        b.reasons
            .len()
            .cmp(&a.reasons.len())
            .then_with(|| a.severity.cmp(&b.severity))
            .then_with(|| b.follow_up_overdue.cmp(&a.follow_up_overdue))
            .then_with(|| b.missing_assignment_count.cmp(&a.missing_assignment_count))
            .then_with(|| {
                b.consecutive_absence_count
                    .cmp(&a.consecutive_absence_count)
            })
            .then_with(|| {
                a.attendance_rate_basis_points
                    .unwrap_or(i64::MAX)
                    .cmp(&b.attendance_rate_basis_points.unwrap_or(i64::MAX))
            })
            .then_with(|| {
                a.average_score_basis_points
                    .unwrap_or(i64::MAX)
                    .cmp(&b.average_score_basis_points.unwrap_or(i64::MAX))
            })
            .then_with(|| a.student_name.cmp(&b.student_name))
            .then_with(|| a.student_id.cmp(&b.student_id))
    });
}

/// One page of the sorted radar plus the flagged total, so
/// pagination arithmetic is unit-testable without a database.
/// `page`/`per_page` arrive already normalized (page from 1,
/// perPage default 20, capped at 100).
fn paginate_churn_risk(
    items: Vec<AnalyticsChurnRiskItem>,
    page: i64,
    per_page: i64,
) -> (Vec<AnalyticsChurnRiskItem>, i64) {
    let total = i64::try_from(items.len()).unwrap_or(i64::MAX);
    let start = usize::try_from((page - 1).saturating_mul(per_page)).unwrap_or(usize::MAX);
    let page_items = items
        .into_iter()
        .skip(start)
        .take(usize::try_from(per_page).unwrap_or(0))
        .collect();
    (page_items, total)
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

/// `GET /api/v1/admin/analytics/teachers` — the teacher
/// performance matrix of the caller's center, computed on
/// read (FR-ANALYTICS-03).
#[utoipa::path(
    get,
    path = "/api/v1/admin/analytics/teachers",
    tag = "analytics",
    description = "Teacher performance matrix computed on read (FR-ANALYTICS-03) over the caller's center only, one row per active TEACHER account plus anyone with teaching activity in the window (effectively taught or checked in to a session, current teacher of a class with a finalized capstone defense, or graded submissions while holding the TEACHER role), sorted by feedback average descending with unrated teachers last, then feedback count, session count and display name. Window windowDays 1..=366, default 30. Sessions taught, student session-feedback average (times 100) and count, and student attendance rate ((present+late)/marked, basis points, excused in the denominator) use the effective teacher (session assignment, else class assignment) of non-cancelled sessions starting in the window. Punctuality is on-time / checked-in in basis points from teacher check-in rows for window sessions (null when never checked in), with sessions taught without a check-in counted separately. Grading turnaround is the mean submitted-to-graded time in hours times 100 over submissions the teacher personally graded in the window (graded_by; TA/manager grading is never credited to the class teacher). Capstone pass rate is passed / finalized in basis points for projects of classes currently assigned to the teacher whose defense was scheduled in the window and whose current status is passed or revision_required; projects carry no mentor field or finalized timestamp, so attribution follows the current class teacher and scheduled defense time, and a resubmitted revision project no longer counts as finalized. Every rate is null when its denominator is empty. No aggregate state is stored. Requires permission analytics:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center; TEACHER is not granted yet, the same gate as the KPI summary).",
    params(AnalyticsTeachersQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Teacher performance matrix", body = Envelope<AnalyticsTeacherMatrix>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn analytics_teachers(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AnalyticsTeachersQuery>,
) -> Result<Json<Envelope<AnalyticsTeacherMatrix>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "analytics:read").await?;
    let center_id = require_center(&caller)?;
    if !can_read_analytics(&caller_roles(&state, &caller).await?) {
        return Err(permission_denied());
    }
    let window_days = validate_window_days(query.window_days)?;

    // One row per teacher; every CTE is scoped to the caller's
    // center and live (not soft-deleted) rows, so no figure can
    // leak another center's data. $1 center id, $2 window days.
    let rows = sqlx::query(
        "WITH window_bounds AS ( \
             SELECT now() AS generated_at, \
                 now() - make_interval(days => $2::int) AS window_start_at \
         ), window_sessions AS ( \
             SELECT s.id, \
                 COALESCE(s.teacher_id, c.teacher_id) AS teacher_id \
             FROM class_sessions s \
             JOIN classes c ON c.id = s.class_id \
                 AND c.center_id = $1::uuid AND c.deleted_at IS NULL \
             CROSS JOIN window_bounds w \
             WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
               AND s.status <> 'cancelled' \
               AND s.starts_at >= w.window_start_at \
               AND s.starts_at <= w.generated_at \
               AND COALESCE(s.teacher_id, c.teacher_id) IS NOT NULL \
         ), session_counts AS ( \
             SELECT teacher_id, count(*) AS session_count \
             FROM window_sessions GROUP BY teacher_id \
         ), feedback_counts AS ( \
             SELECT ws.teacher_id, count(*) AS feedback_count, \
                 COALESCE(sum(f.rating), 0)::bigint AS feedback_rating_sum \
             FROM session_feedback f \
             JOIN window_sessions ws ON ws.id = f.session_id \
             WHERE f.center_id = $1::uuid AND f.deleted_at IS NULL \
             GROUP BY ws.teacher_id \
         ), attendance_counts AS ( \
             SELECT ws.teacher_id, count(*) AS marked_count, \
                 count(*) FILTER (WHERE sa.status IN ('present', 'late')) \
                     AS attended_count \
             FROM student_attendance sa \
             JOIN window_sessions ws ON ws.id = sa.session_id \
             WHERE sa.center_id = $1::uuid AND sa.deleted_at IS NULL \
             GROUP BY ws.teacher_id \
         ), checkin_counts AS ( \
             SELECT ta.staff_user_id AS teacher_id, \
                 count(*) AS check_in_count, \
                 count(*) FILTER (WHERE ta.status = 'on_time') \
                     AS on_time_count, \
                 count(*) FILTER (WHERE ta.status = 'late') AS late_count \
             FROM teacher_attendance ta \
             JOIN window_sessions ws ON ws.id = ta.session_id \
             WHERE ta.center_id = $1::uuid AND ta.deleted_at IS NULL \
               AND ta.staff_role = 'teacher' \
             GROUP BY ta.staff_user_id \
         ), missing_counts AS ( \
             SELECT ws.teacher_id, count(*) AS missing_count \
             FROM window_sessions ws \
             WHERE NOT EXISTS ( \
                 SELECT 1 FROM teacher_attendance ta \
                 WHERE ta.session_id = ws.id \
                   AND ta.staff_user_id = ws.teacher_id \
                   AND ta.staff_role = 'teacher' \
                   AND ta.center_id = $1::uuid \
                   AND ta.deleted_at IS NULL \
             ) \
             GROUP BY ws.teacher_id \
         ), grading_counts AS ( \
             SELECT sub.graded_by AS teacher_id, \
                 count(*) AS graded_count, \
                 COALESCE(sum(extract(epoch FROM \
                     (sub.graded_at - sub.submitted_at))), 0)::bigint \
                     AS turnaround_seconds_sum \
             FROM assignment_submissions sub \
             CROSS JOIN window_bounds w \
             WHERE sub.center_id = $1::uuid AND sub.deleted_at IS NULL \
               AND sub.graded_by IS NOT NULL \
               AND sub.graded_at >= w.window_start_at \
               AND sub.graded_at <= w.generated_at \
               AND sub.graded_at >= sub.submitted_at \
             GROUP BY sub.graded_by \
         ), capstone_counts AS ( \
             SELECT c.teacher_id, count(*) AS finalized_count, \
                 count(*) FILTER (WHERE p.status = 'passed') \
                     AS passed_count \
             FROM capstone_projects p \
             JOIN classes c ON c.id = p.class_id \
                 AND c.center_id = $1::uuid AND c.deleted_at IS NULL \
                 AND c.teacher_id IS NOT NULL \
             CROSS JOIN window_bounds w \
             WHERE p.center_id = $1::uuid AND p.deleted_at IS NULL \
               AND p.status IN ('passed', 'revision_required') \
               AND p.defense_at >= w.window_start_at \
               AND p.defense_at <= w.generated_at \
             GROUP BY c.teacher_id \
         ), base_teachers AS ( \
             SELECT u.id AS teacher_id FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id AND r.code = 'TEACHER' \
             WHERE u.center_id = $1::uuid AND u.status = 'active' \
             UNION SELECT teacher_id FROM window_sessions \
             UNION SELECT teacher_id FROM checkin_counts \
             UNION SELECT teacher_id FROM capstone_counts \
             UNION SELECT gc.teacher_id FROM grading_counts gc \
             JOIN user_roles ur ON ur.user_id = gc.teacher_id \
             JOIN roles r ON r.id = ur.role_id AND r.code = 'TEACHER' \
         ) \
         SELECT bt.teacher_id::text AS teacher_id, \
             u.full_name AS display_name, \
             (SELECT w.window_start_at::text FROM window_bounds w) \
                 AS window_start_at, \
             (SELECT w.generated_at::text FROM window_bounds w) \
                 AS generated_at, \
             COALESCE(sc.session_count, 0)::bigint AS session_count, \
             COALESCE(fc.feedback_count, 0)::bigint AS feedback_count, \
             COALESCE(fc.feedback_rating_sum, 0)::bigint \
                 AS feedback_rating_sum, \
             COALESCE(cc.check_in_count, 0)::bigint AS check_in_count, \
             COALESCE(cc.on_time_count, 0)::bigint AS on_time_count, \
             COALESCE(cc.late_count, 0)::bigint AS late_count, \
             COALESCE(mc.missing_count, 0)::bigint AS missing_count, \
             COALESCE(gc.graded_count, 0)::bigint AS graded_count, \
             COALESCE(gc.turnaround_seconds_sum, 0)::bigint \
                 AS turnaround_seconds_sum, \
             COALESCE(ac.marked_count, 0)::bigint AS marked_count, \
             COALESCE(ac.attended_count, 0)::bigint AS attended_count, \
             COALESCE(kc.finalized_count, 0)::bigint AS finalized_count, \
             COALESCE(kc.passed_count, 0)::bigint AS passed_count \
         FROM base_teachers bt \
         JOIN users u ON u.id = bt.teacher_id \
         LEFT JOIN session_counts sc ON sc.teacher_id = bt.teacher_id \
         LEFT JOIN feedback_counts fc ON fc.teacher_id = bt.teacher_id \
         LEFT JOIN attendance_counts ac ON ac.teacher_id = bt.teacher_id \
         LEFT JOIN checkin_counts cc ON cc.teacher_id = bt.teacher_id \
         LEFT JOIN missing_counts mc ON mc.teacher_id = bt.teacher_id \
         LEFT JOIN grading_counts gc ON gc.teacher_id = bt.teacher_id \
         LEFT JOIN capstone_counts kc ON kc.teacher_id = bt.teacher_id \
         ORDER BY u.full_name, bt.teacher_id",
    )
    .bind(&center_id)
    .bind(window_days)
    .fetch_all(&state.pool)
    .await?;

    // An empty center still owes the caller its window bounds.
    let (window_start_at, generated_at) = if let Some(row) = rows.first() {
        (
            row.try_get::<String, _>("window_start_at")?,
            row.try_get::<String, _>("generated_at")?,
        )
    } else {
        let row = sqlx::query(
            "SELECT (now() - make_interval(days => $1::int))::text \
                     AS window_start_at, now()::text AS generated_at",
        )
        .bind(window_days)
        .fetch_one(&state.pool)
        .await?;
        (
            row.try_get("window_start_at")?,
            row.try_get("generated_at")?,
        )
    };

    let mut teachers = Vec::with_capacity(rows.len());
    for row in &rows {
        teachers.push(teacher_matrix_row(TeacherCounts {
            teacher_id: row.try_get("teacher_id")?,
            display_name: row.try_get("display_name")?,
            session_count: row.try_get("session_count")?,
            feedback_count: row.try_get("feedback_count")?,
            feedback_rating_sum: row.try_get("feedback_rating_sum")?,
            check_in_count: row.try_get("check_in_count")?,
            on_time_check_in_count: row.try_get("on_time_count")?,
            late_check_in_count: row.try_get("late_count")?,
            missing_check_in_count: row.try_get("missing_count")?,
            graded_submission_count: row.try_get("graded_count")?,
            grading_turnaround_seconds_sum: row.try_get("turnaround_seconds_sum")?,
            attendance_marked_count: row.try_get("marked_count")?,
            attendance_attended_count: row.try_get("attended_count")?,
            capstone_finalized_count: row.try_get("finalized_count")?,
            capstone_passed_count: row.try_get("passed_count")?,
        }));
    }
    sort_teacher_matrix(&mut teachers);
    Ok(Envelope::ok(AnalyticsTeacherMatrix {
        window_days,
        window_start_at,
        generated_at,
        teachers,
    }))
}

/// `GET /api/v1/admin/analytics/churn-risk` — the churn risk
/// radar of the caller's center, computed on read as current
/// state (FR-ANALYTICS-02), paginated 20 by default.
#[utoipa::path(
    get,
    path = "/api/v1/admin/analytics/churn-risk",
    tag = "analytics",
    description = "Churn risk radar computed on read as current state (FR-ANALYTICS-02) over the caller's center only: active students actively enrolled in planned/ongoing classes flagged with any of consecutive_absences (leading run of at least 2 unexcused absences among the most recent marked sessions), missing_assignments (at least 3 overdue published assignments without a live submission), low_attendance (cumulative (present+late)/marked strictly below 70% over at least 5 marked sessions of non-cancelled sessions that already started, excused in the denominator) or low_average_score (weighted average graded-assignment score strictly below 50/100, each submission contributing score/max_score times assignments.weight over the summed weights exactly like the class gradebook; null average when nothing was graded). The first two reasons and their metrics come from the exact care-queue read model, so they always match GET /api/v1/coordinator/care-queue; the radar total can exceed that queue (and the KPI summary churn count) because of the two wider reasons. Each item carries the reasons, severity (CRITICAL with at least two reasons or either care-queue reason, else WARNING), every underlying metric, the actively enrolled classes and the latest care log with its follow-up appointment and overdue flag. Sorted by reason count descending, then severity, overdue follow-ups, missing count, absence streak, lowest attendance and average score, then name; paginated page/perPage (default 20, max 100). No aggregate state is stored. Requires permission analytics:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, whole center; TEACHER is not granted yet, the same gate as the KPI summary).",
    params(AnalyticsChurnRiskQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Churn risk radar page", body = Envelope<Vec<AnalyticsChurnRiskItem>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn analytics_churn_risk(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AnalyticsChurnRiskQuery>,
) -> Result<Json<Envelope<Vec<AnalyticsChurnRiskItem>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "analytics:read").await?;
    let center_id = require_center(&caller)?;
    if !can_read_analytics(&caller_roles(&state, &caller).await?) {
        return Err(permission_denied());
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    // The care-queue read model verbatim, with its two
    // thresholds bound to zero so `queue` yields every
    // candidate with the care metrics instead of only the
    // CRITICAL subset; the radar classification itself runs
    // in Rust over the shared threshold constants, so the
    // first two reasons can never drift from the care queue.
    // Two laterals add the radar's wider metrics over the
    // same actively enrolled planned/ongoing scope, every
    // subquery scoped to the caller's center and live rows.
    // $1 center id, $2/$3 zeroed care thresholds.
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{CARE_QUEUE_CTE}SELECT queue.student_id::text AS student_id, \
             queue.student_name, queue.student_email, \
             queue.classes::text AS classes, \
             queue.consecutive_absence_count, \
             queue.missing_assignment_count, \
             queue.last_absent_session_at::text \
                 AS last_absent_session_at, \
             queue.oldest_missing_assignment_due_at::text \
                 AS oldest_missing_assignment_due_at, \
             queue.last_care_log_at::text AS last_care_log_at, \
             queue.last_contacted_party, queue.last_reason_category, \
             queue.next_follow_up_at::text AS next_follow_up_at, \
             COALESCE(queue.follow_up_overdue, false) \
                 AS follow_up_overdue, \
             att.attendance_marked_count, \
             att.attendance_attended_count, \
             score.graded_assignment_count, \
             score.average_score_basis_points \
         FROM queue \
         LEFT JOIN LATERAL ( \
             SELECT count(*) AS attendance_marked_count, \
                 count(*) FILTER ( \
                     WHERE sa.status IN ('present', 'late')) \
                     AS attendance_attended_count \
             FROM student_attendance sa \
             JOIN class_sessions s ON s.id = sa.session_id \
                 AND s.center_id = $1::uuid \
                 AND s.deleted_at IS NULL \
                 AND s.status <> 'cancelled' \
                 AND s.starts_at <= now() \
             JOIN enrollments e ON e.class_id = sa.class_id \
                 AND e.student_id = sa.student_id \
                 AND e.center_id = $1::uuid \
                 AND e.status = 'active' AND e.deleted_at IS NULL \
             JOIN classes c ON c.id = sa.class_id \
                 AND c.center_id = $1::uuid \
                 AND c.deleted_at IS NULL \
                 AND c.status IN ('planned', 'ongoing') \
             WHERE sa.student_id = queue.student_id \
               AND sa.center_id = $1::uuid \
               AND sa.deleted_at IS NULL \
         ) att ON true \
         LEFT JOIN LATERAL ( \
             SELECT count(*) AS graded_assignment_count, \
                 CASE WHEN sum(a.weight) > 0 THEN \
                     round(sum(sub.score / a.max_score * a.weight) \
                         / sum(a.weight) * 10000)::bigint \
                 END AS average_score_basis_points \
             FROM assignment_submissions sub \
             JOIN assignments a ON a.id = sub.assignment_id \
                 AND a.center_id = $1::uuid \
                 AND a.deleted_at IS NULL \
                 AND a.status = 'published' \
             JOIN enrollments e ON e.class_id = a.class_id \
                 AND e.student_id = sub.student_id \
                 AND e.center_id = $1::uuid \
                 AND e.status = 'active' AND e.deleted_at IS NULL \
             JOIN classes c ON c.id = a.class_id \
                 AND c.center_id = $1::uuid \
                 AND c.deleted_at IS NULL \
                 AND c.status IN ('planned', 'ongoing') \
             WHERE sub.student_id = queue.student_id \
               AND sub.center_id = $1::uuid \
               AND sub.deleted_at IS NULL \
               AND sub.score IS NOT NULL \
         ) score ON true"
    )))
    .bind(&center_id)
    .bind(0_i64)
    .bind(0_i64)
    .fetch_all(&state.pool)
    .await?;

    let mut items = Vec::new();
    for row in &rows {
        let classes: String = row.try_get("classes")?;
        if let Some(item) = churn_risk_item(ChurnRiskCounts {
            student_id: row.try_get("student_id")?,
            student_name: row.try_get("student_name")?,
            student_email: row.try_get("student_email")?,
            classes: serde_json::from_str(&classes).unwrap_or_default(),
            consecutive_absence_count: row.try_get("consecutive_absence_count")?,
            missing_assignment_count: row.try_get("missing_assignment_count")?,
            last_absent_session_at: row.try_get("last_absent_session_at")?,
            oldest_missing_assignment_due_at: row.try_get("oldest_missing_assignment_due_at")?,
            attendance_marked_count: row.try_get("attendance_marked_count")?,
            attendance_attended_count: row.try_get("attendance_attended_count")?,
            graded_assignment_count: row.try_get("graded_assignment_count")?,
            average_score_basis_points: row.try_get("average_score_basis_points")?,
            last_care_log_at: row.try_get("last_care_log_at")?,
            last_contacted_party: row.try_get("last_contacted_party")?,
            last_reason_category: row.try_get("last_reason_category")?,
            next_follow_up_at: row.try_get("next_follow_up_at")?,
            follow_up_overdue: row.try_get("follow_up_overdue")?,
        }) {
            items.push(item);
        }
    }
    sort_churn_risk(&mut items);
    let (page_items, total) = paginate_churn_risk(items, page, per_page);
    Ok(Envelope::paged(
        page_items,
        page_meta(page, per_page, total),
    ))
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

    fn teacher_counts(name: &str) -> TeacherCounts {
        TeacherCounts {
            teacher_id: format!("id-{name}"),
            display_name: name.to_string(),
            ..TeacherCounts::default()
        }
    }

    #[test]
    fn teacher_row_derives_every_rate_from_source_counts() {
        let row = teacher_matrix_row(TeacherCounts {
            session_count: 20,
            feedback_count: 30,
            // 140 / 30 = 4.666... -> 467.
            feedback_rating_sum: 140,
            check_in_count: 18,
            on_time_check_in_count: 15,
            late_check_in_count: 3,
            missing_check_in_count: 2,
            graded_submission_count: 4,
            // 48 hours over 4 submissions -> 12.00 hours each.
            grading_turnaround_seconds_sum: 48 * 3_600,
            attendance_marked_count: 200,
            attendance_attended_count: 190,
            capstone_finalized_count: 8,
            capstone_passed_count: 6,
            ..teacher_counts("An")
        });
        assert_eq!(row.session_count, 20);
        assert_eq!(row.feedback_average_x100, Some(467));
        // 15 / 18 = 83.33%.
        assert_eq!(row.punctuality_rate_basis_points, Some(8_333));
        assert_eq!(row.missing_check_in_count, 2);
        assert_eq!(row.average_grading_turnaround_hours_x100, Some(1_200));
        assert_eq!(row.attendance_rate_basis_points, Some(9_500));
        assert_eq!(row.capstone_pass_rate_basis_points, Some(7_500));
    }

    #[test]
    fn teacher_row_without_activity_is_zeroes_and_null_rates() {
        let row = teacher_matrix_row(teacher_counts("Bình"));
        assert_eq!(row.session_count, 0);
        assert_eq!(row.feedback_average_x100, None);
        assert_eq!(row.punctuality_rate_basis_points, None);
        assert_eq!(row.average_grading_turnaround_hours_x100, None);
        assert_eq!(row.attendance_rate_basis_points, None);
        assert_eq!(row.capstone_pass_rate_basis_points, None);
    }

    #[test]
    fn grading_turnaround_rounds_to_hundredths_of_an_hour() {
        assert_eq!(average_turnaround_hours_x100(0, 0), None);
        assert_eq!(average_turnaround_hours_x100(3_600, 1), Some(100));
        // 90 minutes over 2 submissions -> 0.75 hours each.
        assert_eq!(average_turnaround_hours_x100(5_400, 2), Some(75));
        // 100 seconds -> 0.0277... hours -> 3 hundredths.
        assert_eq!(average_turnaround_hours_x100(100, 1), Some(3));
    }

    #[test]
    fn matrix_sorts_by_feedback_with_unrated_teachers_last() {
        let rated = |name: &str, rating_sum: i64, feedback: i64, sessions: i64| {
            teacher_matrix_row(TeacherCounts {
                feedback_rating_sum: rating_sum,
                feedback_count: feedback,
                session_count: sessions,
                ..teacher_counts(name)
            })
        };
        let mut rows = vec![
            rated("Chưa có feedback", 0, 0, 50),
            rated("Trung bình", 40, 10, 10),
            // Same 4.50 average as "Nhiều feedback" but fewer
            // ratings, so it ranks below despite more sessions.
            rated("Ít feedback", 9, 2, 30),
            rated("Nhiều feedback", 90, 20, 5),
            rated("Cao nhất", 49, 10, 8),
        ];
        sort_teacher_matrix(&mut rows);
        let names: Vec<&str> = rows.iter().map(|row| row.display_name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Cao nhất",
                "Nhiều feedback",
                "Ít feedback",
                "Trung bình",
                "Chưa có feedback"
            ]
        );
    }

    fn churn_counts(name: &str) -> ChurnRiskCounts {
        ChurnRiskCounts {
            student_id: format!("id-{name}"),
            student_name: name.to_string(),
            student_email: format!("{name}@example.test"),
            ..ChurnRiskCounts::default()
        }
    }

    #[test]
    fn churn_radar_flags_each_of_the_four_reasons() {
        // Care-queue reasons reuse the shared thresholds.
        let streak = churn_risk_item(ChurnRiskCounts {
            consecutive_absence_count: 2,
            ..churn_counts("streak")
        })
        .expect("two consecutive absences flag");
        assert_eq!(streak.reasons, ["consecutive_absences"]);
        assert_eq!(streak.severity, "CRITICAL");
        let missing = churn_risk_item(ChurnRiskCounts {
            missing_assignment_count: 3,
            ..churn_counts("missing")
        })
        .expect("three missing assignments flag");
        assert_eq!(missing.reasons, ["missing_assignments"]);
        assert_eq!(missing.severity, "CRITICAL");
        // 6/10 attended = 60% cumulative, past the minimum
        // marked sample.
        let attendance = churn_risk_item(ChurnRiskCounts {
            attendance_marked_count: 10,
            attendance_attended_count: 6,
            ..churn_counts("attendance")
        })
        .expect("60% cumulative attendance flags");
        assert_eq!(attendance.reasons, ["low_attendance"]);
        assert_eq!(attendance.severity, "WARNING");
        assert_eq!(attendance.attendance_rate_basis_points, Some(6_000));
        // Weighted average 49.99/100.
        let score = churn_risk_item(ChurnRiskCounts {
            graded_assignment_count: 4,
            average_score_basis_points: Some(4_999),
            ..churn_counts("score")
        })
        .expect("average below 50/100 flags");
        assert_eq!(score.reasons, ["low_average_score"]);
        assert_eq!(score.severity, "WARNING");
        // All four at once, in the documented order.
        let all = churn_risk_item(ChurnRiskCounts {
            consecutive_absence_count: 3,
            missing_assignment_count: 5,
            attendance_marked_count: 10,
            attendance_attended_count: 5,
            graded_assignment_count: 2,
            average_score_basis_points: Some(3_000),
            ..churn_counts("all")
        })
        .expect("every reason flags");
        assert_eq!(
            all.reasons,
            [
                "consecutive_absences",
                "missing_assignments",
                "low_attendance",
                "low_average_score"
            ]
        );
        assert_eq!(all.severity, "CRITICAL");
        // Two wider reasons without a care-queue flag are
        // still CRITICAL.
        let wider_pair = churn_risk_item(ChurnRiskCounts {
            attendance_marked_count: 10,
            attendance_attended_count: 5,
            graded_assignment_count: 1,
            average_score_basis_points: Some(4_000),
            ..churn_counts("wider")
        })
        .expect("two wider reasons flag");
        assert_eq!(wider_pair.severity, "CRITICAL");
    }

    #[test]
    fn churn_radar_boundaries_and_empty_denominators_do_not_flag() {
        // Just under every threshold.
        assert!(churn_risk_item(ChurnRiskCounts {
            consecutive_absence_count: 1,
            missing_assignment_count: 2,
            ..churn_counts("under")
        })
        .is_none());
        // Exactly 70% cumulative attendance is not below 70%.
        assert!(churn_risk_item(ChurnRiskCounts {
            attendance_marked_count: 10,
            attendance_attended_count: 7,
            ..churn_counts("seventy")
        })
        .is_none());
        // Below 70% but under the minimum marked sample: one
        // absence in a new class must not flag on rate alone.
        assert!(churn_risk_item(ChurnRiskCounts {
            attendance_marked_count: CHURN_LOW_ATTENDANCE_MIN_MARKED - 1,
            attendance_attended_count: 0,
            ..churn_counts("new")
        })
        .is_none());
        // At the minimum sample the same rate does flag.
        assert!(churn_risk_item(ChurnRiskCounts {
            attendance_marked_count: CHURN_LOW_ATTENDANCE_MIN_MARKED,
            attendance_attended_count: 3,
            ..churn_counts("sampled")
        })
        .is_some());
        // Exactly 50/100 is not below 50/100.
        assert!(churn_risk_item(ChurnRiskCounts {
            graded_assignment_count: 3,
            average_score_basis_points: Some(5_000),
            ..churn_counts("fifty")
        })
        .is_none());
        // Empty denominators never flag: no marks, no graded
        // work, and a stale average without graded work.
        assert!(churn_risk_item(churn_counts("empty")).is_none());
        assert!(churn_risk_item(ChurnRiskCounts {
            average_score_basis_points: Some(1_000),
            ..churn_counts("ungraded")
        })
        .is_none());
    }

    #[test]
    fn churn_radar_sorts_by_reason_count_then_severity() {
        let item = |name: &str, counts: ChurnRiskCounts| {
            churn_risk_item(ChurnRiskCounts { ..counts }).unwrap_or_else(|| panic!("{name} flags"))
        };
        let mut items = vec![
            item(
                "warning",
                ChurnRiskCounts {
                    attendance_marked_count: 10,
                    attendance_attended_count: 6,
                    ..churn_counts("warning")
                },
            ),
            item(
                "critical-single",
                ChurnRiskCounts {
                    missing_assignment_count: 9,
                    ..churn_counts("critical-single")
                },
            ),
            item(
                "two-reasons",
                ChurnRiskCounts {
                    consecutive_absence_count: 2,
                    missing_assignment_count: 3,
                    ..churn_counts("two-reasons")
                },
            ),
            item(
                "four-reasons",
                ChurnRiskCounts {
                    consecutive_absence_count: 4,
                    missing_assignment_count: 6,
                    attendance_marked_count: 10,
                    attendance_attended_count: 4,
                    graded_assignment_count: 2,
                    average_score_basis_points: Some(2_500),
                    ..churn_counts("four-reasons")
                },
            ),
        ];
        sort_churn_risk(&mut items);
        let names: Vec<&str> = items
            .iter()
            .map(|item| item.student_name.as_str())
            .collect();
        assert_eq!(
            names,
            ["four-reasons", "two-reasons", "critical-single", "warning"]
        );
    }

    #[test]
    fn churn_radar_pagination_slices_the_sorted_total() {
        let items: Vec<AnalyticsChurnRiskItem> = (0..45)
            .map(|index| {
                churn_risk_item(ChurnRiskCounts {
                    missing_assignment_count: 3,
                    ..churn_counts(&format!("student-{index:02}"))
                })
                .expect("missing assignments flag")
            })
            .collect();
        let (first, total) = paginate_churn_risk(items.clone(), 1, 20);
        assert_eq!(total, 45);
        assert_eq!(first.len(), 20);
        let (third, total) = paginate_churn_risk(items.clone(), 3, 20);
        assert_eq!(total, 45);
        assert_eq!(third.len(), 5);
        let (past_end, total) = paginate_churn_risk(items, 4, 20);
        assert_eq!(total, 45);
        assert!(past_end.is_empty());
        let (empty, total) = paginate_churn_risk(Vec::new(), 1, 20);
        assert_eq!(total, 0);
        assert!(empty.is_empty());
    }
}
