//! HTTP handlers for teacher-class matching (phase 3,
//! feature 65). Managers keep one competency profile
//! per teacher/TA and subject (proficiency, weekly
//! load cap, preferred campus), ask for a ranked
//! candidate list for a planned/ongoing class, and
//! confirm one assignment; applying writes the class
//! teacher/assistant, propagates to future scheduled
//! sessions and records the score snapshot in the
//! assignment history, all in one transaction.
//!
//! The ranking is deterministic and explainable, out
//! of 100 points: subject competency 35, weekly
//! availability coverage of the class's future
//! sessions 25, current weekly load against the cap
//! 20, preferred-campus match 10 and prior teaching
//! of the same course/subject 10. Candidates with a
//! session conflict, an approved leave overlapping
//! the class sessions, an inactive account or an
//! existing assignment on the class are hard-excluded
//! (returned only with `includeExcluded=true`, with
//! the exclusion reasons). Availability slots are
//! read in `Asia/Ho_Chi_Minh` local time, the fixed
//! timezone the availability calendar already uses.
//!
//! Boundary: no automatic assignment, no timetable
//! generation or rescheduling to fit a teacher, no
//! payroll effect and no notification fan-out.
//!
//! Assumptions pending the owner's word: the score
//! weights and proficiency points below, the default
//! weekly cap (20 sessions / 40 hours) without a
//! competency row, load measured over the next 7 days
//! excluding the target class, a neutral availability
//! score when the class has no future sessions yet,
//! assignment propagating to future scheduled
//! sessions only, and `CLASS_COORDINATOR` reading the
//! board without applying assignments.
//!
//! RBAC: `teacher-matching:read` for `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER` and `CLASS_COORDINATOR`;
//! `teacher-matching:manage` for `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER`. Every handler also requires a
//! matrix role plus a center scope. Audit metadata
//! carries role/score/status only -- never the note.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac;

/// Roles that may read the matching board.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage competencies and assignments.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

const PROFICIENCY_LEVELS: [&str; 4] = ["beginner", "intermediate", "advanced", "expert"];
const ASSIGNMENT_ROLES: [&str; 2] = ["teacher", "assistant"];
const CLASS_STATUSES: [&str; 2] = ["planned", "ongoing"];

/// Weekly cap used when a candidate has no competency
/// row for the class subject (assumption above).
const DEFAULT_MAX_WEEKLY_SESSIONS: i64 = 20;
const DEFAULT_MAX_WEEKLY_HOURS: i64 = 40;

// ---------------------------------------------------------------------
// Pure scoring helpers
// ---------------------------------------------------------------------

/// Canonical UUID text form, so a malformed id answers
/// the same not-found as a foreign one instead of
/// failing the SQL cast.
fn valid_uuid(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.chars().all(|ch| ch.is_ascii_hexdigit()))
}

/// Escapes LIKE wildcards in a search keyword.
fn escape_like(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// Competency points out of 35 by proficiency level;
/// no profile for the subject scores zero.
fn competency_points(level: Option<&str>) -> i64 {
    match level {
        Some("expert") => 35,
        Some("advanced") => 30,
        Some("intermediate") => 22,
        Some("beginner") => 14,
        _ => 0,
    }
}

/// Availability points out of 25: the covered share of
/// the class's future sessions, rounded. A class with
/// no future sessions yet is neutral (12), because
/// there is nothing to cover or clash with.
fn availability_points(covered: i64, total: i64) -> i64 {
    if total <= 0 {
        return 12;
    }
    let covered = covered.clamp(0, total);
    (25 * covered * 2 + total) / (2 * total)
}

/// Load points out of 20 from the tighter of the
/// session and hour ratios against the weekly cap:
/// an empty week scores 20, a full or over-cap week 0.
fn load_points(
    weekly_sessions: i64,
    max_weekly_sessions: i64,
    weekly_minutes: i64,
    max_weekly_hours: i64,
) -> i64 {
    let session_ratio = ratio_milli(weekly_sessions, max_weekly_sessions);
    let hour_ratio = ratio_milli(weekly_minutes, max_weekly_hours.saturating_mul(60));
    let used = session_ratio.max(hour_ratio).clamp(0, 1000);
    (20 * (1000 - used) + 500) / 1000
}

/// `value / cap` in thousandths, capped inputs only;
/// a non-positive cap reads as fully used.
fn ratio_milli(value: i64, cap: i64) -> i64 {
    if cap <= 0 {
        return 1000;
    }
    value.max(0).saturating_mul(1000) / cap
}

/// Campus-preference points out of 10: preferred
/// campus matches the class campus (10), no
/// preference declared (5, neutral), another campus
/// preferred (0).
fn campus_points(preferred_matches: Option<bool>) -> i64 {
    match preferred_matches {
        Some(true) => 10,
        Some(false) => 0,
        None => 5,
    }
}

/// Prior-experience points out of 10: taught the same
/// course before (7, or 10 from the second class),
/// else the same subject in another course (4).
fn prior_points(same_course_classes: i64, same_subject_classes: i64) -> i64 {
    if same_course_classes >= 2 {
        10
    } else if same_course_classes == 1 {
        7
    } else if same_subject_classes >= 1 {
        4
    } else {
        0
    }
}

/// One future session of the target class in local
/// (`Asia/Ho_Chi_Minh`) weekly coordinates.
#[derive(Clone, Copy)]
struct SessionSlot {
    weekday: i64,
    start_minute: i64,
    duration_minutes: i64,
}

/// One declared weekly availability slot.
#[derive(Clone, Copy)]
struct AvailabilitySlot {
    weekday: i64,
    start_minute: i64,
    end_minute: i64,
    available: bool,
}

/// Whether one session is fully inside an `available`
/// slot and touched by no `unavailable` slot of the
/// same weekday. Half-open ranges: a slot ending
/// exactly when the session starts does not clash.
fn session_covered(session: &SessionSlot, slots: &[AvailabilitySlot]) -> bool {
    let end = session.start_minute + session.duration_minutes;
    let inside_available = slots.iter().any(|slot| {
        slot.available
            && slot.weekday == session.weekday
            && slot.start_minute <= session.start_minute
            && slot.end_minute >= end
    });
    let touches_unavailable = slots.iter().any(|slot| {
        !slot.available
            && slot.weekday == session.weekday
            && slot.start_minute < end
            && session.start_minute < slot.end_minute
    });
    inside_available && !touches_unavailable
}

/// Covered share of the target sessions for one
/// candidate's declared week.
fn covered_sessions(sessions: &[SessionSlot], slots: &[AvailabilitySlot]) -> i64 {
    i64::try_from(
        sessions
            .iter()
            .filter(|session| session_covered(session, slots))
            .count(),
    )
    .unwrap_or(i64::MAX)
}

/// Facts the score is computed from, gathered by the
/// candidate query; pure so ranking is unit-tested
/// without a database.
#[expect(
    clippy::struct_excessive_bools,
    reason = "the five hard-exclusion facts are independent booleans from the candidate query"
)]
struct CandidateFacts {
    active: bool,
    already_same_role: bool,
    already_other_role: bool,
    has_session_conflict: bool,
    on_approved_leave: bool,
    competency_level: Option<String>,
    max_weekly_sessions: i64,
    max_weekly_hours: i64,
    weekly_sessions: i64,
    weekly_minutes: i64,
    covered_sessions: i64,
    target_sessions: i64,
    preferred_campus_match: Option<bool>,
    prior_same_course: i64,
    prior_same_subject: i64,
}

/// Hard-exclusion reason codes, in reporting order.
fn exclusion_reasons(facts: &CandidateFacts) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    if !facts.active {
        reasons.push("inactive");
    }
    if facts.already_same_role {
        reasons.push("already_assigned");
    }
    if facts.already_other_role {
        reasons.push("already_assigned_other_role");
    }
    if facts.has_session_conflict {
        reasons.push("session_conflict");
    }
    if facts.on_approved_leave {
        reasons.push("on_approved_leave");
    }
    reasons
}

/// Component breakdown of one candidate score; the
/// five components always sum to the total (max 100).
#[derive(Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScoreBreakdown {
    pub competency: i64,
    pub availability: i64,
    pub load: i64,
    pub campus_preference: i64,
    pub prior_experience: i64,
}

impl ScoreBreakdown {
    fn total(self) -> i64 {
        self.competency
            + self.availability
            + self.load
            + self.campus_preference
            + self.prior_experience
    }
}

fn score_breakdown(facts: &CandidateFacts) -> ScoreBreakdown {
    ScoreBreakdown {
        competency: competency_points(facts.competency_level.as_deref()),
        availability: availability_points(facts.covered_sessions, facts.target_sessions),
        load: load_points(
            facts.weekly_sessions,
            facts.max_weekly_sessions,
            facts.weekly_minutes,
            facts.max_weekly_hours,
        ),
        campus_preference: campus_points(facts.preferred_campus_match),
        prior_experience: prior_points(facts.prior_same_course, facts.prior_same_subject),
    }
}

/// Explainable reason rows mirroring the breakdown,
/// with stable codes the frontend translates.
fn score_reasons(facts: &CandidateFacts, breakdown: ScoreBreakdown) -> Vec<ScoreReason> {
    let competency_code = match facts.competency_level.as_deref() {
        Some("expert") => "competency_expert",
        Some("advanced") => "competency_advanced",
        Some("intermediate") => "competency_intermediate",
        Some("beginner") => "competency_beginner",
        _ => "competency_missing",
    };
    let availability_detail = if facts.target_sessions <= 0 {
        "The class has no future sessions yet, so availability is neutral.".to_string()
    } else {
        format!(
            "Declared availability covers {} of {} future sessions.",
            facts.covered_sessions, facts.target_sessions
        )
    };
    let campus_code = match facts.preferred_campus_match {
        Some(true) => "campus_preferred_match",
        Some(false) => "campus_preferred_other",
        None => "campus_no_preference",
    };
    let prior_code = if facts.prior_same_course >= 1 {
        "prior_same_course"
    } else if facts.prior_same_subject >= 1 {
        "prior_same_subject"
    } else {
        "prior_none"
    };
    vec![
        ScoreReason {
            code: competency_code.to_string(),
            points: breakdown.competency,
            max_points: 35,
            detail: match facts.competency_level.as_deref() {
                Some(level) => format!("Subject competency profile at {level} level."),
                None => "No competency profile for this subject.".to_string(),
            },
        },
        ScoreReason {
            code: "availability_coverage".to_string(),
            points: breakdown.availability,
            max_points: 25,
            detail: availability_detail,
        },
        ScoreReason {
            code: "weekly_load".to_string(),
            points: breakdown.load,
            max_points: 20,
            detail: format!(
                "Teaching {} sessions ({} minutes) in the next 7 days against a cap of {} sessions / {} hours.",
                facts.weekly_sessions,
                facts.weekly_minutes,
                facts.max_weekly_sessions,
                facts.max_weekly_hours
            ),
        },
        ScoreReason {
            code: campus_code.to_string(),
            points: breakdown.campus_preference,
            max_points: 10,
            detail: match facts.preferred_campus_match {
                Some(true) => "Preferred campus matches the class campus.".to_string(),
                Some(false) => "Preferred campus is another campus.".to_string(),
                None => "No preferred campus declared.".to_string(),
            },
        },
        ScoreReason {
            code: prior_code.to_string(),
            points: breakdown.prior_experience,
            max_points: 10,
            detail: format!(
                "Previously taught {} class(es) of this course and {} other class(es) of this subject.",
                facts.prior_same_course, facts.prior_same_subject
            ),
        },
    ]
}

/// Deterministic ranking order: eligible first, then
/// score, competency points, lighter load, name, id.
fn rank_candidates(candidates: &mut [MatchingCandidate]) {
    candidates.sort_by(|a, b| {
        b.eligible
            .cmp(&a.eligible)
            .then_with(|| b.score.cmp(&a.score))
            .then_with(|| b.breakdown.competency.cmp(&a.breakdown.competency))
            .then_with(|| a.current_weekly_sessions.cmp(&b.current_weekly_sessions))
            .then_with(|| a.full_name.cmp(&b.full_name))
            .then_with(|| a.user_id.cmp(&b.user_id))
    });
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create or replace one teacher competency profile.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertCompetencyRequest {
    /// Active TEACHER/TA user of the same center.
    pub teacher_id: String,
    /// Subject of the same center.
    pub subject_id: String,
    /// `beginner`, `intermediate`, `advanced` or `expert`.
    pub proficiency_level: String,
    pub years_experience: Option<i64>,
    /// Weekly session cap, 1-40 (default 20).
    pub max_weekly_sessions: Option<i64>,
    /// Weekly teaching-hour cap, 1-80 (default 40).
    pub max_weekly_hours: Option<i64>,
    /// Optional preferred campus of the same center.
    pub preferred_campus_id: Option<String>,
    pub note: Option<String>,
}

/// One teacher competency profile with names resolved.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeacherCompetency {
    pub id: String,
    pub teacher_id: String,
    pub teacher_name: String,
    pub subject_id: String,
    pub subject_code: String,
    pub subject_name: String,
    pub proficiency_level: String,
    pub years_experience: Option<i64>,
    pub max_weekly_sessions: i64,
    pub max_weekly_hours: i64,
    pub preferred_campus_id: Option<String>,
    pub preferred_campus_name: Option<String>,
    pub note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCompetenciesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub teacher_id: Option<String>,
    pub subject_id: Option<String>,
    /// Matches teacher name or subject code/name.
    pub search: Option<String>,
}

/// One planned/ongoing class open for matching.
#[derive(Clone, Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MatchableClass {
    pub id: String,
    pub code: String,
    pub name: String,
    /// `planned` or `ongoing`.
    pub status: String,
    pub course_id: String,
    pub course_code: String,
    pub course_name: String,
    pub subject_id: String,
    pub subject_code: String,
    pub subject_name: String,
    pub campus_id: String,
    pub campus_name: String,
    pub teacher_id: Option<String>,
    pub teacher_name: Option<String>,
    pub assistant_id: Option<String>,
    pub assistant_name: Option<String>,
    pub capacity: i64,
    pub start_date: String,
    pub end_date: Option<String>,
    /// Scheduled sessions still in the future.
    pub future_session_count: i64,
    pub enrolled_count: i64,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListMatchableClassesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `planned` or `ongoing`; absent means both.
    pub status: Option<String>,
    pub missing_teacher: Option<bool>,
    pub missing_assistant: Option<bool>,
    /// Matches class code/name or course code/name.
    pub search: Option<String>,
}

/// One explainable component of a candidate score.
#[derive(Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScoreReason {
    /// Stable machine-readable reason code.
    pub code: String,
    pub points: i64,
    pub max_points: i64,
    pub detail: String,
}

/// One ranked teacher/assistant candidate for a class.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MatchingCandidate {
    pub user_id: String,
    pub full_name: String,
    /// `teacher` or `assistant` (the ranked role).
    pub role: String,
    /// Total score, 0-100.
    pub score: i64,
    pub breakdown: ScoreBreakdown,
    pub reasons: Vec<ScoreReason>,
    /// False when hard-excluded; see `exclusionReasons`.
    pub eligible: bool,
    /// `inactive`, `already_assigned`,
    /// `already_assigned_other_role`, `session_conflict`
    /// and/or `on_approved_leave`.
    pub exclusion_reasons: Vec<String>,
    pub competency_level: Option<String>,
    pub max_weekly_sessions: i64,
    pub max_weekly_hours: i64,
    /// Sessions taught in the next 7 days, target class
    /// excluded.
    pub current_weekly_sessions: i64,
    pub current_weekly_minutes: i64,
    pub availability_covered_sessions: i64,
    pub target_session_count: i64,
    pub prior_same_course_classes: i64,
    pub prior_same_subject_classes: i64,
    /// True/false when a preferred campus is declared.
    pub preferred_campus_match: Option<bool>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCandidatesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `teacher` (default) or `assistant`.
    pub role: Option<String>,
    /// Also return hard-excluded candidates, ranked
    /// after the eligible ones, with their reasons.
    pub include_excluded: Option<bool>,
}

/// Apply one ranked candidate to a class.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssignTeacherRequest {
    pub user_id: String,
    /// `teacher` or `assistant`.
    pub role: String,
    pub note: Option<String>,
}

/// One applied matching assignment (history row).
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MatchingAssignment {
    pub id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub user_id: String,
    pub user_name: String,
    /// `teacher` or `assistant`.
    pub assignment_role: String,
    pub previous_user_id: Option<String>,
    pub previous_user_name: Option<String>,
    /// Matching score snapshot at apply time, 0-100.
    pub score: i64,
    pub score_breakdown: serde_json::Value,
    pub note: Option<String>,
    pub assigned_by_name: Option<String>,
    pub created_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListAssignmentsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub class_id: Option<String>,
    pub user_id: Option<String>,
}

/// One teacher/TA over their weekly cap next 7 days.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OverloadedTeacher {
    pub user_id: String,
    pub full_name: String,
    /// `teacher` or `assistant`.
    pub role: String,
    pub current_weekly_sessions: i64,
    pub max_weekly_sessions: i64,
    pub current_weekly_minutes: i64,
    pub max_weekly_hours: i64,
}

/// Matching board summary for the caller's center.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MatchingSummary {
    pub matchable_classes: i64,
    pub classes_without_teacher: i64,
    pub classes_without_assistant: i64,
    pub total_teachers: i64,
    pub total_assistants: i64,
    pub teachers_with_competency: i64,
    pub overloaded_teachers: i64,
    pub assignments_last_30_days: i64,
    /// First 20 classes without a teacher, soonest first.
    pub unassigned_classes: Vec<MatchableClass>,
    /// First 20 overloaded teachers/assistants.
    pub overloaded: Vec<OverloadedTeacher>,
}

// ---------------------------------------------------------------------
// Authorization and scope helpers
// ---------------------------------------------------------------------

struct Caller {
    user_id: String,
    center_id: String,
}

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn competency_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "TEACHER_MATCHING_COMPETENCY_NOT_FOUND",
        "The requested teacher competency does not exist.",
    )
}

fn class_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CLASS_NOT_FOUND",
        "Class was not found.",
    )
}

fn candidate_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "TEACHER_MATCHING_CANDIDATE_NOT_FOUND",
        "The requested teacher candidate does not exist in this center.",
    )
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing,
/// and a platform account has no center scope.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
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
    if !roles
        .iter()
        .any(|role| allowed_roles.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        user_id: authorized.user_id().to_string(),
        center_id,
    })
}

fn clean_optional(
    value: Option<String>,
    max_chars: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.chars().count() > max_chars {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(trimmed))
            }
        }
    }
}

/// Audit one write inside its transaction. Metadata is
/// role/score/status only -- never the free-text note.
async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    action: &str,
    entity: &str,
    entity_id: &str,
    metadata: serde_json::Value,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::jsonb)",
    )
    .bind(&caller.center_id)
    .bind(&caller.user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Competency profiles
// ---------------------------------------------------------------------

const COMPETENCY_COLUMNS: &str = "tc.id::text AS id, \
     tc.teacher_id::text AS teacher_id, u.full_name AS teacher_name, \
     tc.subject_id::text AS subject_id, su.code AS subject_code, \
     su.name AS subject_name, tc.proficiency_level, \
     tc.years_experience::bigint AS years_experience, \
     tc.max_weekly_sessions::bigint AS max_weekly_sessions, \
     tc.max_weekly_hours::bigint AS max_weekly_hours, \
     tc.preferred_campus_id::text AS preferred_campus_id, \
     ca.name AS preferred_campus_name, tc.note, \
     tc.created_at::text AS created_at, \
     tc.updated_at::text AS updated_at";

const COMPETENCY_FROM: &str = "FROM teacher_competencies tc \
     JOIN users u ON u.id = tc.teacher_id \
     JOIN subjects su ON su.id = tc.subject_id \
     LEFT JOIN campuses ca ON ca.id = tc.preferred_campus_id";

fn competency_from_row(row: &sqlx::postgres::PgRow) -> Result<TeacherCompetency, ApiError> {
    Ok(TeacherCompetency {
        id: row.try_get("id")?,
        teacher_id: row.try_get("teacher_id")?,
        teacher_name: row.try_get("teacher_name")?,
        subject_id: row.try_get("subject_id")?,
        subject_code: row.try_get("subject_code")?,
        subject_name: row.try_get("subject_name")?,
        proficiency_level: row.try_get("proficiency_level")?,
        years_experience: row.try_get("years_experience")?,
        max_weekly_sessions: row.try_get("max_weekly_sessions")?,
        max_weekly_hours: row.try_get("max_weekly_hours")?,
        preferred_campus_id: row.try_get("preferred_campus_id")?,
        preferred_campus_name: row.try_get("preferred_campus_name")?,
        note: row.try_get("note")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_competency(
    pool: &sqlx::PgPool,
    caller: &Caller,
    competency_id: &str,
) -> Result<TeacherCompetency, ApiError> {
    if !valid_uuid(competency_id) {
        return Err(competency_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COMPETENCY_COLUMNS} {COMPETENCY_FROM} \
         WHERE tc.id = $1::uuid AND tc.center_id = $2::uuid \
           AND tc.deleted_at IS NULL"
    )))
    .bind(competency_id)
    .bind(&caller.center_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(competency_not_found)?;
    competency_from_row(&row)
}

/// Validated competency fields, ready to bind.
struct CleanedCompetency {
    teacher_id: String,
    subject_id: String,
    proficiency_level: String,
    years_experience: Option<i64>,
    max_weekly_sessions: i64,
    max_weekly_hours: i64,
    preferred_campus_id: Option<String>,
    note: Option<String>,
}

fn clean_competency(request: UpsertCompetencyRequest) -> Result<CleanedCompetency, ApiError> {
    if !valid_uuid(request.teacher_id.trim()) {
        return Err(candidate_not_found());
    }
    if !valid_uuid(request.subject_id.trim()) {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "SUBJECT_NOT_FOUND",
            "The requested subject does not exist.",
        ));
    }
    if !PROFICIENCY_LEVELS.contains(&request.proficiency_level.as_str()) {
        return Err(ApiError::validation(
            "proficiencyLevel must be beginner, intermediate, advanced or expert.",
        ));
    }
    if request
        .years_experience
        .is_some_and(|years| !(0..=60).contains(&years))
    {
        return Err(ApiError::validation(
            "yearsExperience must be between 0 and 60.",
        ));
    }
    let max_weekly_sessions = request
        .max_weekly_sessions
        .unwrap_or(DEFAULT_MAX_WEEKLY_SESSIONS);
    if !(1..=40).contains(&max_weekly_sessions) {
        return Err(ApiError::validation(
            "maxWeeklySessions must be between 1 and 40.",
        ));
    }
    let max_weekly_hours = request.max_weekly_hours.unwrap_or(DEFAULT_MAX_WEEKLY_HOURS);
    if !(1..=80).contains(&max_weekly_hours) {
        return Err(ApiError::validation(
            "maxWeeklyHours must be between 1 and 80.",
        ));
    }
    let preferred_campus_id = clean_optional(
        request.preferred_campus_id,
        64,
        "preferredCampusId is invalid.",
    )?;
    if preferred_campus_id
        .as_deref()
        .is_some_and(|campus| !valid_uuid(campus))
    {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "CAMPUS_NOT_FOUND",
            "The requested campus does not exist.",
        ));
    }
    Ok(CleanedCompetency {
        teacher_id: request.teacher_id.trim().to_string(),
        subject_id: request.subject_id.trim().to_string(),
        proficiency_level: request.proficiency_level,
        years_experience: request.years_experience,
        max_weekly_sessions,
        max_weekly_hours,
        preferred_campus_id,
        note: clean_optional(request.note, 500, "note must be at most 500 characters.")?,
    })
}

/// Teacher (active TEACHER/TA), subject and preferred
/// campus must be live rows of the caller's center;
/// foreign or deleted ids answer the same not-found
/// codes as their owning modules.
async fn check_competency_refs(
    pool: &sqlx::PgPool,
    caller: &Caller,
    item: &CleanedCompetency,
) -> Result<(), ApiError> {
    let teacher_ok = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id \
         WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
           AND u.status = 'active' AND r.code IN ('TEACHER', 'TA'))",
    )
    .bind(&item.teacher_id)
    .bind(&caller.center_id)
    .fetch_one(pool)
    .await?;
    if !teacher_ok {
        return Err(candidate_not_found());
    }
    let subject_ok = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM subjects \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL)",
    )
    .bind(&item.subject_id)
    .bind(&caller.center_id)
    .fetch_one(pool)
    .await?;
    if !subject_ok {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "SUBJECT_NOT_FOUND",
            "The requested subject does not exist.",
        ));
    }
    if let Some(campus_id) = &item.preferred_campus_id {
        let campus_ok = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM campuses \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL)",
        )
        .bind(campus_id)
        .bind(&caller.center_id)
        .fetch_one(pool)
        .await?;
        if !campus_ok {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "CAMPUS_NOT_FOUND",
                "The requested campus does not exist.",
            ));
        }
    }
    Ok(())
}

fn map_unique_competency(error: sqlx::Error) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_MATCHING_COMPETENCY_ALREADY_EXISTS",
            "This teacher already has a live competency profile for this subject.",
        ),
        other => ApiError::from(other),
    }
}

/// `GET /api/v1/teacher-matching/competencies` — the
/// center's competency profiles, teacher name first.
#[utoipa::path(
    get,
    path = "/api/v1/teacher-matching/competencies",
    tag = "teacher-matching",
    description = "List teacher/TA competency profiles of the caller's center (feature 65), optionally filtered by teacher or subject and searched by teacher name or subject code/name. Requires permission teacher-matching:read.",
    params(ListCompetenciesQuery),
    responses((status = 200, description = "Competency page", body = Envelope<Vec<TeacherCompetency>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_competencies(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListCompetenciesQuery>,
) -> Result<Json<Envelope<Vec<TeacherCompetency>>>, ApiError> {
    let caller = authorize(&state, &headers, "teacher-matching:read", &READER_ROLES).await?;
    for (value, message) in [
        (query.teacher_id.as_deref(), "teacherId is invalid."),
        (query.subject_id.as_deref(), "subjectId is invalid."),
    ] {
        if value.is_some_and(|id| !valid_uuid(id)) {
            return Err(ApiError::validation(message));
        }
    }
    let search = clean_optional(query.search, 100, "search must be at most 100 characters.")?
        .map(|keyword| format!("%{}%", escape_like(&keyword)));
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let offset = (page - 1) * per_page;
    let filter = "tc.center_id = $1::uuid AND tc.deleted_at IS NULL \
         AND ($2::uuid IS NULL OR tc.teacher_id = $2::uuid) \
         AND ($3::uuid IS NULL OR tc.subject_id = $3::uuid) \
         AND ($4::text IS NULL OR u.full_name ILIKE $4 \
              OR su.code ILIKE $4 OR su.name ILIKE $4)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) {COMPETENCY_FROM} WHERE {filter}"
    )))
    .bind(&caller.center_id)
    .bind(&query.teacher_id)
    .bind(&query.subject_id)
    .bind(&search)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COMPETENCY_COLUMNS} {COMPETENCY_FROM} WHERE {filter} \
         ORDER BY u.full_name, su.code, tc.id LIMIT $5 OFFSET $6"
    )))
    .bind(&caller.center_id)
    .bind(&query.teacher_id)
    .bind(&query.subject_id)
    .bind(&search)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;
    let items = rows
        .iter()
        .map(competency_from_row)
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `POST /api/v1/teacher-matching/competencies` — add
/// one competency profile.
#[utoipa::path(
    post,
    path = "/api/v1/teacher-matching/competencies",
    tag = "teacher-matching",
    description = "Add a competency profile for an active TEACHER/TA of the caller's center and a subject of the center: proficiency level, optional years of experience, weekly session/hour caps and an optional preferred campus. One live profile per teacher and subject. Audit-logged with proficiency level only. Requires permission teacher-matching:manage.",
    request_body = UpsertCompetencyRequest,
    responses((status = 201, description = "Created competency profile", body = Envelope<TeacherCompetency>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_competency(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpsertCompetencyRequest>,
) -> Result<(StatusCode, Json<Envelope<TeacherCompetency>>), ApiError> {
    let caller = authorize(&state, &headers, "teacher-matching:manage", &MANAGER_ROLES).await?;
    let item = clean_competency(request)?;
    check_competency_refs(&state.pool, &caller, &item).await?;
    let mut tx = state.pool.begin().await?;
    let competency_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO teacher_competencies \
             (center_id, teacher_id, subject_id, proficiency_level, \
              years_experience, max_weekly_sessions, max_weekly_hours, \
              preferred_campus_id, note, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, $7, \
                 $8::uuid, $9, $10::uuid, $10::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&item.teacher_id)
    .bind(&item.subject_id)
    .bind(&item.proficiency_level)
    .bind(item.years_experience)
    .bind(item.max_weekly_sessions)
    .bind(item.max_weekly_hours)
    .bind(&item.preferred_campus_id)
    .bind(&item.note)
    .bind(&caller.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(map_unique_competency)?;
    audit_tx(
        &mut tx,
        &caller,
        "teacher_matching.competency_created",
        "teacher_competency",
        &competency_id,
        serde_json::json!({ "proficiencyLevel": item.proficiency_level }),
    )
    .await?;
    tx.commit().await?;
    let created = fetch_competency(&state.pool, &caller, &competency_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `PUT /api/v1/teacher-matching/competencies/{id}` —
/// replace one competency profile.
#[utoipa::path(
    put,
    path = "/api/v1/teacher-matching/competencies/{id}",
    tag = "teacher-matching",
    description = "Replace one competency profile of the caller's center, including moving it to another teacher/subject while the one-live-profile rule holds. Audit-logged with proficiency level only. Requires permission teacher-matching:manage.",
    params(("id" = String, Path, description = "Competency profile id")),
    request_body = UpsertCompetencyRequest,
    responses((status = 200, description = "Competency profile", body = Envelope<TeacherCompetency>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_competency(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(competency_id): Path<String>,
    Json(request): Json<UpsertCompetencyRequest>,
) -> Result<Json<Envelope<TeacherCompetency>>, ApiError> {
    let caller = authorize(&state, &headers, "teacher-matching:manage", &MANAGER_ROLES).await?;
    let item = clean_competency(request)?;
    check_competency_refs(&state.pool, &caller, &item).await?;
    if !valid_uuid(&competency_id) {
        return Err(competency_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let updated = sqlx::query(
        "UPDATE teacher_competencies SET \
             teacher_id = $3::uuid, subject_id = $4::uuid, \
             proficiency_level = $5, years_experience = $6, \
             max_weekly_sessions = $7, max_weekly_hours = $8, \
             preferred_campus_id = $9::uuid, note = $10, \
             updated_at = now(), updated_by = $11::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&competency_id)
    .bind(&caller.center_id)
    .bind(&item.teacher_id)
    .bind(&item.subject_id)
    .bind(&item.proficiency_level)
    .bind(item.years_experience)
    .bind(item.max_weekly_sessions)
    .bind(item.max_weekly_hours)
    .bind(&item.preferred_campus_id)
    .bind(&item.note)
    .bind(&caller.user_id)
    .execute(&mut *tx)
    .await
    .map_err(map_unique_competency)?;
    if updated.rows_affected() == 0 {
        return Err(competency_not_found());
    }
    audit_tx(
        &mut tx,
        &caller,
        "teacher_matching.competency_updated",
        "teacher_competency",
        &competency_id,
        serde_json::json!({ "proficiencyLevel": item.proficiency_level }),
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        fetch_competency(&state.pool, &caller, &competency_id).await?,
    ))
}

/// `DELETE /api/v1/teacher-matching/competencies/{id}`
/// — soft-delete one competency profile.
#[utoipa::path(
    delete,
    path = "/api/v1/teacher-matching/competencies/{id}",
    tag = "teacher-matching",
    description = "Soft-delete one competency profile of the caller's center; the teacher then ranks without a subject profile until a new one is added. Audit-logged with proficiency level only. Requires permission teacher-matching:manage.",
    params(("id" = String, Path, description = "Competency profile id")),
    responses((status = 204, description = "Competency profile removed"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_competency(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(competency_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = authorize(&state, &headers, "teacher-matching:manage", &MANAGER_ROLES).await?;
    if !valid_uuid(&competency_id) {
        return Err(competency_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let current = sqlx::query(
        "SELECT proficiency_level FROM teacher_competencies \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&competency_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(competency_not_found)?;
    let proficiency_level: String = current.try_get("proficiency_level")?;
    sqlx::query(
        "UPDATE teacher_competencies SET \
             deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&competency_id)
    .bind(&caller.center_id)
    .bind(&caller.user_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller,
        "teacher_matching.competency_deleted",
        "teacher_competency",
        &competency_id,
        serde_json::json!({ "proficiencyLevel": proficiency_level }),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------
// Matchable classes and candidate ranking
// ---------------------------------------------------------------------

const CLASS_COLUMNS: &str = "c.id::text AS id, c.code, c.name, c.status, \
     c.course_id::text AS course_id, co.code AS course_code, \
     co.name AS course_name, co.subject_id::text AS subject_id, \
     su.code AS subject_code, su.name AS subject_name, \
     c.campus_id::text AS campus_id, ca.name AS campus_name, \
     c.teacher_id::text AS teacher_id, t.full_name AS teacher_name, \
     c.assistant_id::text AS assistant_id, a.full_name AS assistant_name, \
     c.capacity::bigint AS capacity, \
     c.start_date::text AS start_date, c.end_date::text AS end_date, \
     (SELECT count(*) FROM class_sessions s \
      WHERE s.class_id = c.id AND s.deleted_at IS NULL \
        AND s.status = 'scheduled' AND s.starts_at >= now()) \
        AS future_session_count, \
     (SELECT count(*) FROM enrollments e \
      WHERE e.class_id = c.id AND e.status = 'active' \
        AND e.deleted_at IS NULL) AS enrolled_count";

const CLASS_FROM: &str = "FROM classes c \
     JOIN courses co ON co.id = c.course_id \
     JOIN subjects su ON su.id = co.subject_id \
     JOIN campuses ca ON ca.id = c.campus_id \
     LEFT JOIN users t ON t.id = c.teacher_id \
     LEFT JOIN users a ON a.id = c.assistant_id";

fn class_from_row(row: &sqlx::postgres::PgRow) -> Result<MatchableClass, ApiError> {
    Ok(MatchableClass {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        name: row.try_get("name")?,
        status: row.try_get("status")?,
        course_id: row.try_get("course_id")?,
        course_code: row.try_get("course_code")?,
        course_name: row.try_get("course_name")?,
        subject_id: row.try_get("subject_id")?,
        subject_code: row.try_get("subject_code")?,
        subject_name: row.try_get("subject_name")?,
        campus_id: row.try_get("campus_id")?,
        campus_name: row.try_get("campus_name")?,
        teacher_id: row.try_get("teacher_id")?,
        teacher_name: row.try_get("teacher_name")?,
        assistant_id: row.try_get("assistant_id")?,
        assistant_name: row.try_get("assistant_name")?,
        capacity: row.try_get("capacity")?,
        start_date: row.try_get("start_date")?,
        end_date: row.try_get("end_date")?,
        future_session_count: row.try_get("future_session_count")?,
        enrolled_count: row.try_get("enrolled_count")?,
    })
}

async fn fetch_class(
    pool: &sqlx::PgPool,
    caller: &Caller,
    class_id: &str,
) -> Result<MatchableClass, ApiError> {
    if !valid_uuid(class_id) {
        return Err(class_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CLASS_COLUMNS} {CLASS_FROM} \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL"
    )))
    .bind(class_id)
    .bind(&caller.center_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(class_not_found)?;
    class_from_row(&row)
}

/// Only planned/ongoing classes can be matched;
/// completed/cancelled classes answer a state error
/// instead of a misleading empty ranking.
fn require_matchable(class: &MatchableClass) -> Result<(), ApiError> {
    if CLASS_STATUSES.contains(&class.status.as_str()) {
        Ok(())
    } else {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "TEACHER_MATCHING_CLASS_NOT_MATCHABLE",
            "Only planned or ongoing classes can be matched with a teacher.",
        );
        error.details = Some(serde_json::json!({ "classStatus": class.status }));
        Err(error)
    }
}

fn clean_assignment_role(role: Option<&str>) -> Result<&'static str, ApiError> {
    match role {
        None | Some("teacher") => Ok("teacher"),
        Some("assistant") => Ok("assistant"),
        Some(_) => Err(ApiError::validation("role must be teacher or assistant.")),
    }
}

/// Matrix role a candidate for the assignment role
/// must hold, mirroring class scheduling validation.
fn candidate_role_code(assignment_role: &str) -> &'static str {
    if assignment_role == "assistant" {
        "TA"
    } else {
        "TEACHER"
    }
}

/// Future scheduled sessions of the target class in
/// local weekly coordinates for availability coverage.
async fn target_sessions(
    pool: &sqlx::PgPool,
    caller: &Caller,
    class_id: &str,
) -> Result<Vec<SessionSlot>, ApiError> {
    let rows = sqlx::query(
        "SELECT extract(isodow FROM starts_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::bigint \
                    AS weekday, \
                (extract(hour FROM starts_at AT TIME ZONE 'Asia/Ho_Chi_Minh') * 60 \
                 + extract(minute FROM starts_at AT TIME ZONE 'Asia/Ho_Chi_Minh'))::bigint \
                    AS start_minute, \
                (extract(epoch FROM ends_at - starts_at) / 60)::bigint \
                    AS duration_minutes \
         FROM class_sessions \
         WHERE class_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL AND status = 'scheduled' \
           AND starts_at >= now() \
         ORDER BY starts_at",
    )
    .bind(class_id)
    .bind(&caller.center_id)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(SessionSlot {
                weekday: row.try_get("weekday")?,
                start_minute: row.try_get("start_minute")?,
                duration_minutes: row.try_get("duration_minutes")?,
            })
        })
        .collect()
}

/// Declared weekly availability of the whole center,
/// grouped by teacher id.
async fn availability_by_teacher(
    pool: &sqlx::PgPool,
    caller: &Caller,
) -> Result<std::collections::HashMap<String, Vec<AvailabilitySlot>>, ApiError> {
    let rows = sqlx::query(
        "SELECT teacher_id::text AS teacher_id, \
                weekday::bigint AS weekday, \
                start_minute::bigint AS start_minute, \
                end_minute::bigint AS end_minute, kind \
         FROM teacher_availability_slots \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&caller.center_id)
    .fetch_all(pool)
    .await?;
    let mut grouped: std::collections::HashMap<String, Vec<AvailabilitySlot>> =
        std::collections::HashMap::new();
    for row in &rows {
        let teacher_id: String = row.try_get("teacher_id")?;
        let kind: String = row.try_get("kind")?;
        grouped
            .entry(teacher_id)
            .or_default()
            .push(AvailabilitySlot {
                weekday: row.try_get("weekday")?,
                start_minute: row.try_get("start_minute")?,
                end_minute: row.try_get("end_minute")?,
                available: kind == "available",
            });
    }
    Ok(grouped)
}

/// Rank every TEACHER (or TA) of the center for one
/// class and role, eligible candidates first. The
/// pool is one center's staff, so ranking and
/// pagination happen in memory after one query.
async fn compute_candidates(
    pool: &sqlx::PgPool,
    caller: &Caller,
    class: &MatchableClass,
    assignment_role: &str,
) -> Result<Vec<MatchingCandidate>, ApiError> {
    let sessions = target_sessions(pool, caller, &class.id).await?;
    let availability = availability_by_teacher(pool, caller).await?;
    let rows = sqlx::query(
        "SELECT u.id::text AS user_id, u.full_name, u.status, \
                tc.proficiency_level, \
                tc.max_weekly_sessions::bigint AS max_weekly_sessions, \
                tc.max_weekly_hours::bigint AS max_weekly_hours, \
                tc.preferred_campus_id::text AS preferred_campus_id, \
                (SELECT count(*) FROM class_sessions s \
                 WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
                   AND s.status = 'scheduled' \
                   AND s.starts_at >= now() \
                   AND s.starts_at < now() + interval '7 days' \
                   AND s.class_id <> $2::uuid \
                   AND (s.teacher_id = u.id OR s.assistant_id = u.id)) \
                    AS weekly_sessions, \
                (SELECT coalesce(sum(extract(epoch FROM s.ends_at - s.starts_at) / 60), 0)::bigint \
                 FROM class_sessions s \
                 WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
                   AND s.status = 'scheduled' \
                   AND s.starts_at >= now() \
                   AND s.starts_at < now() + interval '7 days' \
                   AND s.class_id <> $2::uuid \
                   AND (s.teacher_id = u.id OR s.assistant_id = u.id)) \
                    AS weekly_minutes, \
                (SELECT count(*) FROM classes pc \
                 WHERE pc.center_id = $1::uuid AND pc.deleted_at IS NULL \
                   AND pc.id <> $2::uuid AND pc.status <> 'cancelled' \
                   AND pc.course_id = $3::uuid \
                   AND (pc.teacher_id = u.id OR pc.assistant_id = u.id)) \
                    AS prior_same_course, \
                (SELECT count(*) FROM classes pc \
                 JOIN courses pco ON pco.id = pc.course_id \
                 WHERE pc.center_id = $1::uuid AND pc.deleted_at IS NULL \
                   AND pc.id <> $2::uuid AND pc.status <> 'cancelled' \
                   AND pc.course_id <> $3::uuid \
                   AND pco.subject_id = $4::uuid \
                   AND (pc.teacher_id = u.id OR pc.assistant_id = u.id)) \
                    AS prior_same_subject, \
                EXISTS (SELECT 1 FROM class_sessions ts \
                        JOIN class_sessions os \
                          ON os.class_id <> ts.class_id \
                         AND os.center_id = ts.center_id \
                         AND os.deleted_at IS NULL \
                         AND os.status = 'scheduled' \
                         AND (os.teacher_id = u.id OR os.assistant_id = u.id) \
                         AND os.starts_at < ts.ends_at \
                         AND ts.starts_at < os.ends_at \
                        WHERE ts.class_id = $2::uuid \
                          AND ts.center_id = $1::uuid \
                          AND ts.deleted_at IS NULL \
                          AND ts.status = 'scheduled' \
                          AND ts.starts_at >= now()) \
                    AS has_session_conflict, \
                EXISTS (SELECT 1 FROM leave_requests lr \
                        WHERE lr.center_id = $1::uuid \
                          AND lr.requested_by = u.id \
                          AND lr.status = 'approved' \
                          AND lr.deleted_at IS NULL \
                          AND (EXISTS (SELECT 1 FROM class_sessions ts \
                                       WHERE ts.class_id = $2::uuid \
                                         AND ts.center_id = $1::uuid \
                                         AND ts.deleted_at IS NULL \
                                         AND ts.status = 'scheduled' \
                                         AND ts.starts_at >= now() \
                                         AND lr.starts_at < ts.ends_at \
                                         AND ts.starts_at < lr.ends_at) \
                               OR (NOT EXISTS (SELECT 1 FROM class_sessions ts \
                                               WHERE ts.class_id = $2::uuid \
                                                 AND ts.center_id = $1::uuid \
                                                 AND ts.deleted_at IS NULL \
                                                 AND ts.status = 'scheduled' \
                                                 AND ts.starts_at >= now()) \
                                   AND EXISTS (SELECT 1 FROM classes c \
                                               WHERE c.id = $2::uuid \
                                                 AND lr.starts_at < \
                                                     ((coalesce(c.end_date, c.start_date) + 1)::timestamp \
                                                      AT TIME ZONE 'Asia/Ho_Chi_Minh') \
                                                 AND (c.start_date::timestamp \
                                                      AT TIME ZONE 'Asia/Ho_Chi_Minh') \
                                                     < lr.ends_at)))) \
                    AS on_approved_leave \
         FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id AND r.code = $5 \
         LEFT JOIN teacher_competencies tc \
           ON tc.teacher_id = u.id AND tc.center_id = $1::uuid \
          AND tc.subject_id = $4::uuid AND tc.deleted_at IS NULL \
         WHERE u.center_id = $1::uuid",
    )
    .bind(&caller.center_id)
    .bind(&class.id)
    .bind(&class.course_id)
    .bind(&class.subject_id)
    .bind(candidate_role_code(assignment_role))
    .fetch_all(pool)
    .await?;

    let mut candidates = Vec::with_capacity(rows.len());
    for row in &rows {
        let user_id: String = row.try_get("user_id")?;
        let status: String = row.try_get("status")?;
        let preferred_campus_id: Option<String> = row.try_get("preferred_campus_id")?;
        let slots = availability.get(&user_id).map_or(&[][..], Vec::as_slice);
        let facts = CandidateFacts {
            active: status == "active",
            already_same_role: if assignment_role == "assistant" {
                class.assistant_id.as_deref() == Some(user_id.as_str())
            } else {
                class.teacher_id.as_deref() == Some(user_id.as_str())
            },
            already_other_role: if assignment_role == "assistant" {
                class.teacher_id.as_deref() == Some(user_id.as_str())
            } else {
                class.assistant_id.as_deref() == Some(user_id.as_str())
            },
            has_session_conflict: row.try_get("has_session_conflict")?,
            on_approved_leave: row.try_get("on_approved_leave")?,
            competency_level: row.try_get("proficiency_level")?,
            max_weekly_sessions: row
                .try_get::<Option<i64>, _>("max_weekly_sessions")?
                .unwrap_or(DEFAULT_MAX_WEEKLY_SESSIONS),
            max_weekly_hours: row
                .try_get::<Option<i64>, _>("max_weekly_hours")?
                .unwrap_or(DEFAULT_MAX_WEEKLY_HOURS),
            weekly_sessions: row.try_get("weekly_sessions")?,
            weekly_minutes: row.try_get("weekly_minutes")?,
            covered_sessions: covered_sessions(&sessions, slots),
            target_sessions: i64::try_from(sessions.len()).unwrap_or(i64::MAX),
            preferred_campus_match: preferred_campus_id
                .as_deref()
                .map(|campus| campus == class.campus_id),
            prior_same_course: row.try_get("prior_same_course")?,
            prior_same_subject: row.try_get("prior_same_subject")?,
        };
        let breakdown = score_breakdown(&facts);
        let exclusions = exclusion_reasons(&facts);
        candidates.push(MatchingCandidate {
            user_id,
            full_name: row.try_get("full_name")?,
            role: assignment_role.to_string(),
            score: breakdown.total(),
            breakdown,
            reasons: score_reasons(&facts, breakdown),
            eligible: exclusions.is_empty(),
            exclusion_reasons: exclusions.iter().map(|code| (*code).to_string()).collect(),
            competency_level: facts.competency_level.clone(),
            max_weekly_sessions: facts.max_weekly_sessions,
            max_weekly_hours: facts.max_weekly_hours,
            current_weekly_sessions: facts.weekly_sessions,
            current_weekly_minutes: facts.weekly_minutes,
            availability_covered_sessions: facts.covered_sessions,
            target_session_count: facts.target_sessions,
            prior_same_course_classes: facts.prior_same_course,
            prior_same_subject_classes: facts.prior_same_subject,
            preferred_campus_match: facts.preferred_campus_match,
        });
    }
    rank_candidates(&mut candidates);
    Ok(candidates)
}

/// `GET /api/v1/teacher-matching/classes` — planned/
/// ongoing classes open for matching, soonest first.
#[utoipa::path(
    get,
    path = "/api/v1/teacher-matching/classes",
    tag = "teacher-matching",
    description = "List planned/ongoing classes of the caller's center open for teacher matching, soonest start first, optionally filtered by status, missing teacher/assistant and searched by class or course code/name. Requires permission teacher-matching:read.",
    params(ListMatchableClassesQuery),
    responses((status = 200, description = "Matchable class page", body = Envelope<Vec<MatchableClass>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_matchable_classes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListMatchableClassesQuery>,
) -> Result<Json<Envelope<Vec<MatchableClass>>>, ApiError> {
    let caller = authorize(&state, &headers, "teacher-matching:read", &READER_ROLES).await?;
    if query
        .status
        .as_deref()
        .is_some_and(|status| !CLASS_STATUSES.contains(&status))
    {
        return Err(ApiError::validation("status must be planned or ongoing."));
    }
    let search = clean_optional(query.search, 100, "search must be at most 100 characters.")?
        .map(|keyword| format!("%{}%", escape_like(&keyword)));
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let offset = (page - 1) * per_page;
    let filter = "c.center_id = $1::uuid AND c.deleted_at IS NULL \
         AND c.status IN ('planned', 'ongoing') \
         AND ($2::text IS NULL OR c.status = $2) \
         AND ($3::boolean IS NULL OR (c.teacher_id IS NULL) = $3) \
         AND ($4::boolean IS NULL OR (c.assistant_id IS NULL) = $4) \
         AND ($5::text IS NULL OR c.code ILIKE $5 OR c.name ILIKE $5 \
              OR co.code ILIKE $5 OR co.name ILIKE $5)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) {CLASS_FROM} WHERE {filter}"
    )))
    .bind(&caller.center_id)
    .bind(&query.status)
    .bind(query.missing_teacher)
    .bind(query.missing_assistant)
    .bind(&search)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CLASS_COLUMNS} {CLASS_FROM} WHERE {filter} \
         ORDER BY c.start_date, c.code, c.id LIMIT $6 OFFSET $7"
    )))
    .bind(&caller.center_id)
    .bind(&query.status)
    .bind(query.missing_teacher)
    .bind(query.missing_assistant)
    .bind(&search)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;
    let items = rows
        .iter()
        .map(class_from_row)
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `GET /api/v1/teacher-matching/classes/{classId}/candidates`
/// — ranked candidates for one class and role.
#[utoipa::path(
    get,
    path = "/api/v1/teacher-matching/classes/{classId}/candidates",
    tag = "teacher-matching",
    description = "Rank TEACHER (role=teacher, default) or TA (role=assistant) candidates of the caller's center for one planned/ongoing class by a deterministic 0-100 score: subject competency 35, declared-availability coverage of future sessions 25, weekly load against cap 20, preferred campus 10, prior same course/subject teaching 10, each with explainable reasons. Inactive, already-assigned, session-conflicted or approved-leave candidates are hard-excluded unless includeExcluded=true. Requires permission teacher-matching:read.",
    params(("classId" = String, Path, description = "Class id"), ListCandidatesQuery),
    responses((status = 200, description = "Candidate page", body = Envelope<Vec<MatchingCandidate>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_candidates(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Query(query): Query<ListCandidatesQuery>,
) -> Result<Json<Envelope<Vec<MatchingCandidate>>>, ApiError> {
    let caller = authorize(&state, &headers, "teacher-matching:read", &READER_ROLES).await?;
    let assignment_role = clean_assignment_role(query.role.as_deref())?;
    let class = fetch_class(&state.pool, &caller, &class_id).await?;
    require_matchable(&class)?;
    let mut candidates = compute_candidates(&state.pool, &caller, &class, assignment_role).await?;
    if !query.include_excluded.unwrap_or(false) {
        candidates.retain(|candidate| candidate.eligible);
    }
    let total = i64::try_from(candidates.len()).unwrap_or(i64::MAX);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let start = usize::try_from(((page - 1) * per_page).max(0)).unwrap_or(usize::MAX);
    let items: Vec<MatchingCandidate> = candidates
        .into_iter()
        .skip(start)
        .take(usize::try_from(per_page.max(0)).unwrap_or(usize::MAX))
        .collect();
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

// ---------------------------------------------------------------------
// Applying an assignment and the history
// ---------------------------------------------------------------------

const ASSIGNMENT_COLUMNS: &str = "ma.id::text AS id, \
     ma.class_id::text AS class_id, c.code AS class_code, \
     c.name AS class_name, ma.user_id::text AS user_id, \
     u.full_name AS user_name, ma.assignment_role, \
     ma.previous_user_id::text AS previous_user_id, \
     p.full_name AS previous_user_name, \
     ma.score::bigint AS score, ma.score_breakdown::text AS score_breakdown, ma.note, \
     ab.full_name AS assigned_by_name, \
     ma.created_at::text AS created_at";

const ASSIGNMENT_FROM: &str = "FROM teacher_matching_assignments ma \
     JOIN classes c ON c.id = ma.class_id \
     JOIN users u ON u.id = ma.user_id \
     LEFT JOIN users p ON p.id = ma.previous_user_id \
     LEFT JOIN users ab ON ab.id = ma.assigned_by";

fn assignment_from_row(row: &sqlx::postgres::PgRow) -> Result<MatchingAssignment, ApiError> {
    Ok(MatchingAssignment {
        id: row.try_get("id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        user_id: row.try_get("user_id")?,
        user_name: row.try_get("user_name")?,
        assignment_role: row.try_get("assignment_role")?,
        previous_user_id: row.try_get("previous_user_id")?,
        previous_user_name: row.try_get("previous_user_name")?,
        score: row.try_get("score")?,
        score_breakdown: serde_json::from_str(&row.try_get::<String, _>("score_breakdown")?)
            .unwrap_or_else(|_| serde_json::json!({})),
        note: row.try_get("note")?,
        assigned_by_name: row.try_get("assigned_by_name")?,
        created_at: row.try_get("created_at")?,
    })
}

async fn fetch_assignment(
    pool: &sqlx::PgPool,
    caller: &Caller,
    assignment_id: &str,
) -> Result<MatchingAssignment, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ASSIGNMENT_COLUMNS} {ASSIGNMENT_FROM} \
         WHERE ma.id = $1::uuid AND ma.center_id = $2::uuid \
           AND ma.deleted_at IS NULL"
    )))
    .bind(assignment_id)
    .bind(&caller.center_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "TEACHER_MATCHING_ASSIGNMENT_NOT_FOUND",
            "The requested matching assignment does not exist.",
        )
    })?;
    assignment_from_row(&row)
}

/// Hard-exclusion refusal for applying one candidate,
/// with the reason codes in `details`.
fn exclusion_error(candidate: &MatchingCandidate) -> ApiError {
    let (code, message) = if candidate
        .exclusion_reasons
        .iter()
        .any(|reason| reason == "already_assigned")
    {
        (
            "TEACHER_MATCHING_ALREADY_ASSIGNED",
            "This teacher is already assigned to the class in this role.",
        )
    } else if candidate
        .exclusion_reasons
        .iter()
        .any(|reason| reason == "on_approved_leave")
    {
        (
            "TEACHER_MATCHING_ON_LEAVE",
            "This teacher has approved leave overlapping the class sessions.",
        )
    } else {
        (
            "TEACHER_MATCHING_CONFLICT",
            "This teacher cannot take the class: inactive, already assigned in the other role, or a session conflict.",
        )
    };
    let mut error = ApiError::new(StatusCode::CONFLICT, code, message);
    error.details = Some(serde_json::json!({
        "exclusionReasons": candidate.exclusion_reasons,
    }));
    error
}

/// Core assignment flow behind the handler, callable
/// from the PostgreSQL scenario tests: rank, refuse
/// hard-excluded candidates, then re-check and apply
/// inside one transaction.
async fn assign_core(
    pool: &sqlx::PgPool,
    caller: &Caller,
    class_id: &str,
    user_id: &str,
    assignment_role: &str,
    note: Option<String>,
) -> Result<MatchingAssignment, ApiError> {
    let class = fetch_class(pool, caller, class_id).await?;
    require_matchable(&class)?;
    let candidates = compute_candidates(pool, caller, &class, assignment_role).await?;
    let candidate = candidates
        .iter()
        .find(|candidate| candidate.user_id == user_id)
        .ok_or_else(candidate_not_found)?;
    if !candidate.eligible {
        return Err(exclusion_error(candidate));
    }
    let score = candidate.score;
    let breakdown = serde_json::json!({
        "competency": candidate.breakdown.competency,
        "availability": candidate.breakdown.availability,
        "load": candidate.breakdown.load,
        "campusPreference": candidate.breakdown.campus_preference,
        "priorExperience": candidate.breakdown.prior_experience,
    });

    let mut tx = pool.begin().await?;
    // Serialize with scheduling writes of this center so
    // the conflict re-check and the assignment are
    // atomic against concurrent session creation.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("lms-schedule:{}", caller.center_id))
        .execute(&mut *tx)
        .await?;
    let locked = sqlx::query(
        "SELECT status, teacher_id::text AS teacher_id, \
                assistant_id::text AS assistant_id \
         FROM classes \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&class.id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(class_not_found)?;
    let status: String = locked.try_get("status")?;
    if !CLASS_STATUSES.contains(&status.as_str()) {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "TEACHER_MATCHING_CLASS_NOT_MATCHABLE",
            "Only planned or ongoing classes can be matched with a teacher.",
        );
        error.details = Some(serde_json::json!({ "classStatus": status }));
        return Err(error);
    }
    let current_teacher: Option<String> = locked.try_get("teacher_id")?;
    let current_assistant: Option<String> = locked.try_get("assistant_id")?;
    let (previous_user_id, other_user_id) = if assignment_role == "assistant" {
        (current_assistant, current_teacher)
    } else {
        (current_teacher, current_assistant)
    };
    if previous_user_id.as_deref() == Some(user_id) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_MATCHING_ALREADY_ASSIGNED",
            "This teacher is already assigned to the class in this role.",
        ));
    }
    if other_user_id.as_deref() == Some(user_id) {
        let mut error = ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_MATCHING_CONFLICT",
            "This teacher is already assigned to the class in the other role.",
        );
        error.details = Some(serde_json::json!({
            "exclusionReasons": ["already_assigned_other_role"],
        }));
        return Err(error);
    }
    // Re-check the candidate and the hard exclusions
    // inside the transaction: the ranking read above
    // may be stale by the time the lock is held.
    let recheck = sqlx::query(
        "SELECT \
           EXISTS (SELECT 1 FROM users u \
                   JOIN user_roles ur ON ur.user_id = u.id \
                   JOIN roles r ON r.id = ur.role_id AND r.code = $3 \
                   WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
                     AND u.status = 'active') AS candidate_ok, \
           EXISTS (SELECT 1 FROM class_sessions ts \
                   JOIN class_sessions os \
                     ON os.class_id <> ts.class_id \
                    AND os.center_id = ts.center_id \
                    AND os.deleted_at IS NULL \
                    AND os.status = 'scheduled' \
                    AND (os.teacher_id = $1::uuid \
                         OR os.assistant_id = $1::uuid) \
                    AND os.starts_at < ts.ends_at \
                    AND ts.starts_at < os.ends_at \
                   WHERE ts.class_id = $4::uuid \
                     AND ts.center_id = $2::uuid \
                     AND ts.deleted_at IS NULL \
                     AND ts.status = 'scheduled' \
                     AND ts.starts_at >= now()) AS has_conflict, \
           EXISTS (SELECT 1 FROM leave_requests lr \
                   JOIN class_sessions ts \
                     ON ts.class_id = $4::uuid \
                    AND ts.center_id = $2::uuid \
                    AND ts.deleted_at IS NULL \
                    AND ts.status = 'scheduled' \
                    AND ts.starts_at >= now() \
                    AND lr.starts_at < ts.ends_at \
                    AND ts.starts_at < lr.ends_at \
                   WHERE lr.center_id = $2::uuid \
                     AND lr.requested_by = $1::uuid \
                     AND lr.status = 'approved' \
                     AND lr.deleted_at IS NULL) AS on_leave",
    )
    .bind(user_id)
    .bind(&caller.center_id)
    .bind(candidate_role_code(assignment_role))
    .bind(&class.id)
    .fetch_one(&mut *tx)
    .await?;
    let candidate_ok: bool = recheck.try_get("candidate_ok")?;
    if !candidate_ok {
        return Err(candidate_not_found());
    }
    let has_conflict: bool = recheck.try_get("has_conflict")?;
    if has_conflict {
        let mut error = ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_MATCHING_CONFLICT",
            "This teacher has a session conflict with the class sessions.",
        );
        error.details = Some(serde_json::json!({
            "exclusionReasons": ["session_conflict"],
        }));
        return Err(error);
    }
    let on_leave: bool = recheck.try_get("on_leave")?;
    if on_leave {
        let mut error = ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_MATCHING_ON_LEAVE",
            "This teacher has approved leave overlapping the class sessions.",
        );
        error.details = Some(serde_json::json!({
            "exclusionReasons": ["on_approved_leave"],
        }));
        return Err(error);
    }

    if assignment_role == "assistant" {
        sqlx::query(
            "UPDATE classes SET assistant_id = $3::uuid, updated_at = now() \
             WHERE id = $1::uuid AND center_id = $2::uuid",
        )
        .bind(&class.id)
        .bind(&caller.center_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE class_sessions SET assistant_id = $3::uuid, updated_at = now() \
             WHERE class_id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL AND status = 'scheduled' \
               AND starts_at >= now()",
        )
        .bind(&class.id)
        .bind(&caller.center_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(
            "UPDATE classes SET teacher_id = $3::uuid, updated_at = now() \
             WHERE id = $1::uuid AND center_id = $2::uuid",
        )
        .bind(&class.id)
        .bind(&caller.center_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE class_sessions SET teacher_id = $3::uuid, updated_at = now() \
             WHERE class_id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL AND status = 'scheduled' \
               AND starts_at >= now()",
        )
        .bind(&class.id)
        .bind(&caller.center_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    }
    let assignment_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO teacher_matching_assignments \
             (center_id, class_id, user_id, assignment_role, \
              previous_user_id, score, score_breakdown, note, \
              assigned_by, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid, $6, \
                 $7::jsonb, $8, $9::uuid, $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&class.id)
    .bind(user_id)
    .bind(assignment_role)
    .bind(&previous_user_id)
    .bind(score)
    .bind(breakdown.to_string())
    .bind(&note)
    .bind(&caller.user_id)
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        caller,
        "teacher_matching.assigned",
        "class",
        &class.id,
        serde_json::json!({ "role": assignment_role, "score": score }),
    )
    .await?;
    tx.commit().await?;
    fetch_assignment(pool, caller, &assignment_id).await
}

/// `POST /api/v1/teacher-matching/classes/{classId}/assign`
/// — confirm one candidate as teacher/assistant.
#[utoipa::path(
    post,
    path = "/api/v1/teacher-matching/classes/{classId}/assign",
    tag = "teacher-matching",
    description = "Apply one candidate as teacher or assistant of a planned/ongoing class: the score snapshot is computed from the live ranking, then inside one transaction (serialized with schedule writes) the class status, candidate role/activity, existing assignment, session conflicts and approved leave are re-checked before classes.teacher_id/assistant_id and the future scheduled sessions are updated and the assignment history row plus audit log are written. Audit metadata carries role and score only. Requires permission teacher-matching:manage.",
    params(("classId" = String, Path, description = "Class id")),
    request_body = AssignTeacherRequest,
    responses((status = 201, description = "Applied assignment", body = Envelope<MatchingAssignment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn assign_teacher(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Json(request): Json<AssignTeacherRequest>,
) -> Result<(StatusCode, Json<Envelope<MatchingAssignment>>), ApiError> {
    let caller = authorize(&state, &headers, "teacher-matching:manage", &MANAGER_ROLES).await?;
    if !ASSIGNMENT_ROLES.contains(&request.role.as_str()) {
        return Err(ApiError::validation("role must be teacher or assistant."));
    }
    let assignment_role = request.role.clone();
    let note = clean_optional(request.note, 500, "note must be at most 500 characters.")?;
    if !valid_uuid(request.user_id.trim()) {
        return Err(candidate_not_found());
    }
    let user_id = request.user_id.trim().to_string();
    let created = assign_core(
        &state.pool,
        &caller,
        &class_id,
        &user_id,
        &assignment_role,
        note,
    )
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/teacher-matching/assignments` — the
/// applied-assignment history, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/teacher-matching/assignments",
    tag = "teacher-matching",
    description = "List applied teacher-matching assignments of the caller's center, newest first, optionally filtered by class or teacher, with the score snapshot taken at apply time. Requires permission teacher-matching:read.",
    params(ListAssignmentsQuery),
    responses((status = 200, description = "Assignment page", body = Envelope<Vec<MatchingAssignment>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_assignments(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListAssignmentsQuery>,
) -> Result<Json<Envelope<Vec<MatchingAssignment>>>, ApiError> {
    let caller = authorize(&state, &headers, "teacher-matching:read", &READER_ROLES).await?;
    for (value, message) in [
        (query.class_id.as_deref(), "classId is invalid."),
        (query.user_id.as_deref(), "userId is invalid."),
    ] {
        if value.is_some_and(|id| !valid_uuid(id)) {
            return Err(ApiError::validation(message));
        }
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let offset = (page - 1) * per_page;
    let filter = "ma.center_id = $1::uuid AND ma.deleted_at IS NULL \
         AND ($2::uuid IS NULL OR ma.class_id = $2::uuid) \
         AND ($3::uuid IS NULL OR ma.user_id = $3::uuid)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) {ASSIGNMENT_FROM} WHERE {filter}"
    )))
    .bind(&caller.center_id)
    .bind(&query.class_id)
    .bind(&query.user_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ASSIGNMENT_COLUMNS} {ASSIGNMENT_FROM} WHERE {filter} \
         ORDER BY ma.created_at DESC, ma.id LIMIT $4 OFFSET $5"
    )))
    .bind(&caller.center_id)
    .bind(&query.class_id)
    .bind(&query.user_id)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;
    let items = rows
        .iter()
        .map(assignment_from_row)
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `GET /api/v1/teacher-matching/summary` — staffing
/// pressure: unassigned classes and overloaded staff.
#[utoipa::path(
    get,
    path = "/api/v1/teacher-matching/summary",
    tag = "teacher-matching",
    description = "Teacher-matching summary of the caller's center: planned/ongoing classes, classes without teacher/assistant, active teacher/assistant counts, teachers with a competency profile, staff over their weekly cap in the next 7 days (most restrictive competency cap, default 20 sessions / 40 hours), assignments applied in the last 30 days, plus the first 20 unassigned classes and overloaded staff. Requires permission teacher-matching:read.",
    responses((status = 200, description = "Matching summary", body = Envelope<MatchingSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn matching_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<MatchingSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "teacher-matching:read", &READER_ROLES).await?;
    let counts = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM classes \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status IN ('planned', 'ongoing')) AS matchable_classes, \
           (SELECT count(*) FROM classes \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status IN ('planned', 'ongoing') \
              AND teacher_id IS NULL) AS classes_without_teacher, \
           (SELECT count(*) FROM classes \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status IN ('planned', 'ongoing') \
              AND assistant_id IS NULL) AS classes_without_assistant, \
           (SELECT count(DISTINCT u.id) FROM users u \
            JOIN user_roles ur ON ur.user_id = u.id \
            JOIN roles r ON r.id = ur.role_id AND r.code = 'TEACHER' \
            WHERE u.center_id = $1::uuid \
              AND u.status = 'active') AS total_teachers, \
           (SELECT count(DISTINCT u.id) FROM users u \
            JOIN user_roles ur ON ur.user_id = u.id \
            JOIN roles r ON r.id = ur.role_id AND r.code = 'TA' \
            WHERE u.center_id = $1::uuid \
              AND u.status = 'active') AS total_assistants, \
           (SELECT count(DISTINCT teacher_id) FROM teacher_competencies \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS teachers_with_competency, \
           (SELECT count(*) FROM teacher_matching_assignments \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND created_at >= now() - interval '30 days') \
              AS assignments_last_30_days",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;

    // Weekly load against the most restrictive cap the
    // person declared on any competency profile.
    let overloaded_rows = sqlx::query(
        "SELECT user_id, full_name, role, weekly_sessions, \
                max_weekly_sessions, weekly_minutes, max_weekly_hours \
         FROM ( \
           SELECT u.id::text AS user_id, u.full_name, \
                  CASE WHEN r.code = 'TA' THEN 'assistant' \
                       ELSE 'teacher' END AS role, \
                  (SELECT count(*) FROM class_sessions s \
                   WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
                     AND s.status = 'scheduled' \
                     AND s.starts_at >= now() \
                     AND s.starts_at < now() + interval '7 days' \
                     AND (s.teacher_id = u.id \
                          OR s.assistant_id = u.id)) AS weekly_sessions, \
                  coalesce((SELECT min(tc.max_weekly_sessions) \
                            FROM teacher_competencies tc \
                            WHERE tc.center_id = $1::uuid \
                              AND tc.teacher_id = u.id \
                              AND tc.deleted_at IS NULL), $2)::bigint \
                      AS max_weekly_sessions, \
                  (SELECT coalesce(sum(extract(epoch FROM s.ends_at - s.starts_at) / 60), 0)::bigint \
                   FROM class_sessions s \
                   WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
                     AND s.status = 'scheduled' \
                     AND s.starts_at >= now() \
                     AND s.starts_at < now() + interval '7 days' \
                     AND (s.teacher_id = u.id \
                          OR s.assistant_id = u.id)) AS weekly_minutes, \
                  coalesce((SELECT min(tc.max_weekly_hours) \
                            FROM teacher_competencies tc \
                            WHERE tc.center_id = $1::uuid \
                              AND tc.teacher_id = u.id \
                              AND tc.deleted_at IS NULL), $3)::bigint \
                      AS max_weekly_hours \
           FROM users u \
           JOIN user_roles ur ON ur.user_id = u.id \
           JOIN roles r ON r.id = ur.role_id \
             AND r.code IN ('TEACHER', 'TA') \
           WHERE u.center_id = $1::uuid AND u.status = 'active' \
         ) load \
         WHERE weekly_sessions > max_weekly_sessions \
            OR weekly_minutes > max_weekly_hours * 60 \
         ORDER BY weekly_sessions - max_weekly_sessions DESC, \
                  full_name, user_id",
    )
    .bind(&caller.center_id)
    .bind(DEFAULT_MAX_WEEKLY_SESSIONS)
    .bind(DEFAULT_MAX_WEEKLY_HOURS)
    .fetch_all(&state.pool)
    .await?;
    let overloaded_total = i64::try_from(overloaded_rows.len()).unwrap_or(i64::MAX);
    let overloaded = overloaded_rows
        .iter()
        .take(20)
        .map(|row| {
            Ok(OverloadedTeacher {
                user_id: row.try_get("user_id")?,
                full_name: row.try_get("full_name")?,
                role: row.try_get("role")?,
                current_weekly_sessions: row.try_get("weekly_sessions")?,
                max_weekly_sessions: row.try_get("max_weekly_sessions")?,
                current_weekly_minutes: row.try_get("weekly_minutes")?,
                max_weekly_hours: row.try_get("max_weekly_hours")?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    let unassigned_rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CLASS_COLUMNS} {CLASS_FROM} \
         WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
           AND c.status IN ('planned', 'ongoing') \
           AND c.teacher_id IS NULL \
         ORDER BY c.start_date, c.code, c.id LIMIT 20"
    )))
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?;
    let unassigned_classes = unassigned_rows
        .iter()
        .map(class_from_row)
        .collect::<Result<Vec<_>, ApiError>>()?;

    Ok(Envelope::ok(MatchingSummary {
        matchable_classes: counts.try_get("matchable_classes")?,
        classes_without_teacher: counts.try_get("classes_without_teacher")?,
        classes_without_assistant: counts.try_get("classes_without_assistant")?,
        total_teachers: counts.try_get("total_teachers")?,
        total_assistants: counts.try_get("total_assistants")?,
        teachers_with_competency: counts.try_get("teachers_with_competency")?,
        overloaded_teachers: overloaded_total,
        assignments_last_30_days: counts.try_get("assignments_last_30_days")?,
        unassigned_classes,
        overloaded,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> CandidateFacts {
        CandidateFacts {
            active: true,
            already_same_role: false,
            already_other_role: false,
            has_session_conflict: false,
            on_approved_leave: false,
            competency_level: Some("expert".to_string()),
            max_weekly_sessions: 20,
            max_weekly_hours: 40,
            weekly_sessions: 0,
            weekly_minutes: 0,
            covered_sessions: 4,
            target_sessions: 4,
            preferred_campus_match: Some(true),
            prior_same_course: 2,
            prior_same_subject: 0,
        }
    }

    #[test]
    fn competency_points_by_level() {
        assert_eq!(competency_points(Some("expert")), 35);
        assert_eq!(competency_points(Some("advanced")), 30);
        assert_eq!(competency_points(Some("intermediate")), 22);
        assert_eq!(competency_points(Some("beginner")), 14);
        assert_eq!(competency_points(None), 0);
        assert_eq!(competency_points(Some("guru")), 0);
    }

    #[test]
    fn availability_points_share_and_neutral() {
        assert_eq!(availability_points(4, 4), 25);
        assert_eq!(availability_points(2, 4), 13);
        assert_eq!(availability_points(1, 3), 8);
        assert_eq!(availability_points(0, 4), 0);
        assert_eq!(availability_points(0, 0), 12);
        assert_eq!(availability_points(9, 4), 25);
    }

    #[test]
    fn load_points_use_tighter_ratio() {
        assert_eq!(load_points(0, 20, 0, 40), 20);
        assert_eq!(load_points(10, 20, 0, 40), 10);
        assert_eq!(load_points(20, 20, 0, 40), 0);
        assert_eq!(load_points(30, 20, 0, 40), 0);
        // Hours bind tighter than sessions here.
        assert_eq!(load_points(2, 20, 1800, 40), 5);
        assert_eq!(load_points(0, 0, 0, 40), 0);
    }

    #[test]
    fn campus_and_prior_points() {
        assert_eq!(campus_points(Some(true)), 10);
        assert_eq!(campus_points(None), 5);
        assert_eq!(campus_points(Some(false)), 0);
        assert_eq!(prior_points(2, 0), 10);
        assert_eq!(prior_points(1, 3), 7);
        assert_eq!(prior_points(0, 1), 4);
        assert_eq!(prior_points(0, 0), 0);
    }

    #[test]
    fn perfect_candidate_scores_100() {
        let breakdown = score_breakdown(&facts());
        assert_eq!(breakdown.total(), 100);
        let reasons = score_reasons(&facts(), breakdown);
        assert_eq!(reasons.len(), 5);
        assert_eq!(reasons.iter().map(|reason| reason.points).sum::<i64>(), 100);
        assert_eq!(reasons[0].code, "competency_expert");
    }

    #[test]
    fn missing_profile_scores_without_competency() {
        let mut candidate = facts();
        candidate.competency_level = None;
        candidate.preferred_campus_match = None;
        candidate.prior_same_course = 0;
        let breakdown = score_breakdown(&candidate);
        assert_eq!(breakdown.competency, 0);
        assert_eq!(breakdown.campus_preference, 5);
        assert_eq!(breakdown.total(), 25 + 20 + 5);
    }

    #[test]
    fn session_coverage_rules() {
        let session = SessionSlot {
            weekday: 1,
            start_minute: 18 * 60,
            duration_minutes: 90,
        };
        let available = AvailabilitySlot {
            weekday: 1,
            start_minute: 17 * 60,
            end_minute: 20 * 60,
            available: true,
        };
        assert!(session_covered(&session, &[available]));
        // Wrong weekday or a slot ending mid-session does not cover.
        let wrong_day = AvailabilitySlot {
            weekday: 2,
            ..available
        };
        assert!(!session_covered(&session, &[wrong_day]));
        let short = AvailabilitySlot {
            end_minute: 19 * 60,
            ..available
        };
        assert!(!session_covered(&session, &[short]));
        // An unavailable slot touching the session breaks coverage,
        // one ending exactly at the start does not.
        let busy = AvailabilitySlot {
            weekday: 1,
            start_minute: 19 * 60,
            end_minute: 21 * 60,
            available: false,
        };
        assert!(!session_covered(&session, &[available, busy]));
        let busy_before = AvailabilitySlot {
            weekday: 1,
            start_minute: 16 * 60,
            end_minute: 18 * 60,
            available: false,
        };
        assert!(session_covered(&session, &[available, busy_before]));
        assert_eq!(covered_sessions(&[session, session], &[available]), 2);
        assert_eq!(covered_sessions(&[], &[available]), 0);
    }

    #[test]
    fn exclusion_reasons_cover_hard_rules() {
        assert_eq!(exclusion_reasons(&facts()), Vec::<&str>::new());
        let mut candidate = facts();
        candidate.active = false;
        candidate.has_session_conflict = true;
        candidate.on_approved_leave = true;
        assert_eq!(
            exclusion_reasons(&candidate),
            vec!["inactive", "session_conflict", "on_approved_leave"]
        );
        let mut assigned = facts();
        assigned.already_same_role = true;
        assert_eq!(exclusion_reasons(&assigned), vec!["already_assigned"]);
        let mut other_role = facts();
        other_role.already_other_role = true;
        assert_eq!(
            exclusion_reasons(&other_role),
            vec!["already_assigned_other_role"]
        );
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "test fixture builder mirrors the candidate eligibility flag"
    )]
    fn candidate(name: &str, score: i64, eligible: bool, load: i64) -> MatchingCandidate {
        MatchingCandidate {
            user_id: format!("id-{name}"),
            full_name: name.to_string(),
            role: "teacher".to_string(),
            score,
            breakdown: ScoreBreakdown {
                competency: score,
                availability: 0,
                load: 0,
                campus_preference: 0,
                prior_experience: 0,
            },
            reasons: Vec::new(),
            eligible,
            exclusion_reasons: Vec::new(),
            competency_level: None,
            max_weekly_sessions: 20,
            max_weekly_hours: 40,
            current_weekly_sessions: load,
            current_weekly_minutes: 0,
            availability_covered_sessions: 0,
            target_session_count: 0,
            prior_same_course_classes: 0,
            prior_same_subject_classes: 0,
            preferred_campus_match: None,
        }
    }

    #[test]
    fn ranking_is_deterministic() {
        let mut candidates = vec![
            candidate("Zed", 90, true, 5),
            candidate("Excluded Star", 100, false, 0),
            candidate("Anna", 90, true, 5),
            candidate("Light Load", 90, true, 1),
            candidate("Top", 95, true, 9),
        ];
        rank_candidates(&mut candidates);
        let names: Vec<&str> = candidates
            .iter()
            .map(|candidate| candidate.full_name.as_str())
            .collect();
        assert_eq!(
            names,
            vec!["Top", "Light Load", "Anna", "Zed", "Excluded Star"]
        );
    }

    #[test]
    fn role_and_pagination_and_uuid_rules() {
        assert_eq!(clean_assignment_role(None).expect("default"), "teacher");
        assert_eq!(
            clean_assignment_role(Some("assistant")).expect("assistant"),
            "assistant"
        );
        assert!(clean_assignment_role(Some("principal")).is_err());
        assert_eq!(candidate_role_code("teacher"), "TEACHER");
        assert_eq!(candidate_role_code("assistant"), "TA");
        assert_eq!(normalize_pagination(None, None), (1, 20));
        assert_eq!(normalize_pagination(Some(2), Some(50)), (2, 50));
        assert!(valid_uuid("123e4567-e89b-12d3-a456-426614174000"));
        assert!(!valid_uuid("not-a-uuid"));
    }
}

/// Database-backed scenario tests. They are ignored in
/// the plain unit run and executed by the CI
/// `Integration (real PostgreSQL)` job against its
/// ephemeral database (`DATABASE_URL`), where startup
/// has already applied every migration. Each test
/// seeds its own center so tests stay parallel-safe.
#[cfg(test)]
mod integration_tests {
    use super::*;
    use sqlx::PgPool;

    #[expect(
        clippy::struct_field_names,
        reason = "every fixture field is the id of the seeded row it names"
    )]
    struct Fixture {
        center_id: String,
        manager_id: String,
        expert_id: String,
        beginner_id: String,
        conflicted_id: String,
        on_leave_id: String,
        inactive_id: String,
        assistant_id: String,
        class_id: String,
        other_center_id: String,
        other_teacher_id: String,
    }

    async fn pool() -> PgPool {
        let url = std::env::var("DATABASE_URL")
            .expect("DATABASE_URL must point at the CI PostgreSQL service");
        PgPool::connect(&url).await.expect("connect test database")
    }

    async fn insert_id(pool: &PgPool, sql: &str, binds: &[&str]) -> String {
        let mut query = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_string()));
        for bind in binds {
            query = query.bind(*bind);
        }
        query.fetch_one(pool).await.expect("seed insert")
    }

    async fn seed_user(
        pool: &PgPool,
        center_id: &str,
        suffix: &str,
        name: &str,
        role_code: &str,
        status: &str,
    ) -> String {
        let email = format!("{name}-{suffix}@example.com");
        let user_id = insert_id(
            pool,
            &format!(
                "INSERT INTO users (center_id, email, password_hash, full_name, status) \
                 VALUES ($1::uuid, $2, 'test-only', $3, '{status}') RETURNING id::text"
            ),
            &[center_id, &email, name],
        )
        .await;
        sqlx::query(
            "INSERT INTO user_roles (user_id, role_id) \
             SELECT $1::uuid, id FROM roles \
             WHERE code = $2 AND center_id IS NULL",
        )
        .bind(&user_id)
        .bind(role_code)
        .execute(pool)
        .await
        .expect("seed user role");
        user_id
    }

    async fn seed(pool: &PgPool) -> Fixture {
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("matching-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) VALUES ('Matching Test', $1) \
             RETURNING id::text",
            &[&slug],
        )
        .await;
        let other_slug = format!("matching-other-{suffix}");
        let other_center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) VALUES ('Matching Other', $1) \
             RETURNING id::text",
            &[&other_slug],
        )
        .await;
        let manager_id = seed_user(
            pool,
            &center_id,
            &suffix,
            "manager",
            "ACADEMIC_MANAGER",
            "active",
        )
        .await;
        let expert_id = seed_user(pool, &center_id, &suffix, "expert", "TEACHER", "active").await;
        let beginner_id =
            seed_user(pool, &center_id, &suffix, "beginner", "TEACHER", "active").await;
        let conflicted_id =
            seed_user(pool, &center_id, &suffix, "conflicted", "TEACHER", "active").await;
        let on_leave_id =
            seed_user(pool, &center_id, &suffix, "on-leave", "TEACHER", "active").await;
        let inactive_id =
            seed_user(pool, &center_id, &suffix, "inactive", "TEACHER", "inactive").await;
        let assistant_id = seed_user(pool, &center_id, &suffix, "assistant", "TA", "active").await;
        let other_teacher_id = seed_user(
            pool,
            &other_center_id,
            &suffix,
            "other-teacher",
            "TEACHER",
            "active",
        )
        .await;

        let campus_id = insert_id(
            pool,
            "INSERT INTO campuses (center_id, code, name) \
             VALUES ($1::uuid, 'CS1', 'Campus') RETURNING id::text",
            &[&center_id],
        )
        .await;
        let subject_id = insert_id(
            pool,
            "INSERT INTO subjects (center_id, code, name) \
             VALUES ($1::uuid, 'MATH', 'Math') RETURNING id::text",
            &[&center_id],
        )
        .await;
        let course_id = insert_id(
            pool,
            "INSERT INTO courses (center_id, subject_id, code, name) \
             VALUES ($1::uuid, $2::uuid, 'MATH-1', 'Math 1') RETURNING id::text",
            &[&center_id, &subject_id],
        )
        .await;
        // Target class plus one future session next
        // Monday 18:00-19:30 Asia/Ho_Chi_Minh.
        let class_id = insert_id(
            pool,
            "INSERT INTO classes (center_id, course_id, campus_id, code, name, \
                                  start_date, status) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, 'C1', 'Class 1', \
                     '2026-01-01', 'planned') RETURNING id::text",
            &[&center_id, &course_id, &campus_id],
        )
        .await;
        let session_window = "((date_trunc('week', now() AT TIME ZONE 'Asia/Ho_Chi_Minh') \
             + interval '7 days' + interval '18 hours') \
             AT TIME ZONE 'Asia/Ho_Chi_Minh')";
        insert_id(
            pool,
            &format!(
                "INSERT INTO class_sessions \
                     (center_id, class_id, starts_at, ends_at, status) \
                 VALUES ($1::uuid, $2::uuid, {session_window}, \
                         {session_window} + interval '90 minutes', 'scheduled') \
                 RETURNING id::text"
            ),
            &[&center_id, &class_id],
        )
        .await;
        // A second class whose session overlaps the
        // target, taught by the conflicted teacher.
        let other_class_id = insert_id(
            pool,
            "INSERT INTO classes (center_id, course_id, campus_id, code, name, \
                                  teacher_id, start_date, status) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, 'C2', 'Class 2', \
                     $4::uuid, '2026-01-01', 'ongoing') RETURNING id::text",
            &[&center_id, &course_id, &campus_id, &conflicted_id],
        )
        .await;
        insert_id(
            pool,
            &format!(
                "INSERT INTO class_sessions \
                     (center_id, class_id, teacher_id, starts_at, ends_at, status) \
                 VALUES ($1::uuid, $2::uuid, $3::uuid, {session_window}, \
                         {session_window} + interval '90 minutes', 'scheduled') \
                 RETURNING id::text"
            ),
            &[&center_id, &other_class_id, &conflicted_id],
        )
        .await;
        // The expert already taught this course once.
        insert_id(
            pool,
            "INSERT INTO classes (center_id, course_id, campus_id, code, name, \
                                  teacher_id, start_date, status) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, 'C0', 'Class 0', \
                     $4::uuid, '2025-01-01', 'completed') RETURNING id::text",
            &[&center_id, &course_id, &campus_id, &expert_id],
        )
        .await;
        // Competency profiles: expert (preferred campus)
        // and beginner; the rest rank without a profile.
        insert_id(
            pool,
            "INSERT INTO teacher_competencies \
                 (center_id, teacher_id, subject_id, proficiency_level, \
                  years_experience, max_weekly_sessions, max_weekly_hours, \
                  preferred_campus_id) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, 'expert', 8, 10, 20, \
                     $4::uuid) RETURNING id::text",
            &[&center_id, &expert_id, &subject_id, &campus_id],
        )
        .await;
        insert_id(
            pool,
            "INSERT INTO teacher_competencies \
                 (center_id, teacher_id, subject_id, proficiency_level) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, 'beginner') \
             RETURNING id::text",
            &[&center_id, &beginner_id, &subject_id],
        )
        .await;
        // Expert availability covers Monday evening.
        insert_id(
            pool,
            "INSERT INTO teacher_availability_slots \
                 (center_id, teacher_id, weekday, start_minute, end_minute, kind) \
             VALUES ($1::uuid, $2::uuid, 1, 1020, 1200, 'available') \
             RETURNING id::text",
            &[&center_id, &expert_id],
        )
        .await;
        // Approved leave overlapping the target session.
        insert_id(
            pool,
            &format!(
                "INSERT INTO leave_requests \
                     (center_id, requested_by, leave_type, starts_at, ends_at, \
                      reason, status, decided_by, decided_at) \
                 VALUES ($1::uuid, $2::uuid, 'annual', \
                         {session_window} - interval '1 hour', \
                         {session_window} + interval '2 hours', \
                         'Family trip', 'approved', $3::uuid, now()) \
                 RETURNING id::text"
            ),
            &[&center_id, &on_leave_id, &manager_id],
        )
        .await;

        Fixture {
            center_id,
            manager_id,
            expert_id,
            beginner_id,
            conflicted_id,
            on_leave_id,
            inactive_id,
            assistant_id,
            class_id,
            other_center_id,
            other_teacher_id,
        }
    }

    fn caller(fixture: &Fixture) -> Caller {
        Caller {
            user_id: fixture.manager_id.clone(),
            center_id: fixture.center_id.clone(),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn ranking_excludes_conflict_leave_and_inactive() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let caller = caller(&fixture);
        let class = fetch_class(&pool, &caller, &fixture.class_id)
            .await
            .expect("target class");
        let candidates = compute_candidates(&pool, &caller, &class, "teacher")
            .await
            .expect("ranking");
        let by_id = |user_id: &str| {
            candidates
                .iter()
                .find(|candidate| candidate.user_id == user_id)
                .expect("candidate present")
        };
        // The expert leads: competency, covered
        // availability, preferred campus, prior course.
        assert_eq!(candidates[0].user_id, fixture.expert_id);
        let expert = by_id(&fixture.expert_id);
        assert!(expert.eligible);
        assert_eq!(expert.breakdown.competency, 35);
        assert_eq!(expert.breakdown.availability, 25);
        assert_eq!(expert.breakdown.campus_preference, 10);
        assert_eq!(expert.breakdown.prior_experience, 7);
        assert!(expert.score > by_id(&fixture.beginner_id).score);
        assert!(by_id(&fixture.beginner_id).eligible);
        assert_eq!(
            by_id(&fixture.conflicted_id).exclusion_reasons,
            vec!["session_conflict".to_string()]
        );
        assert_eq!(
            by_id(&fixture.on_leave_id).exclusion_reasons,
            vec!["on_approved_leave".to_string()]
        );
        assert_eq!(
            by_id(&fixture.inactive_id).exclusion_reasons,
            vec!["inactive".to_string()]
        );
        // Cross-center candidates never enter the pool.
        assert!(candidates
            .iter()
            .all(|candidate| candidate.user_id != fixture.other_teacher_id));
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn assign_applies_propagates_and_refuses_repeats() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let caller = caller(&fixture);

        let applied = assign_core(
            &pool,
            &caller,
            &fixture.class_id,
            &fixture.expert_id,
            "teacher",
            Some("Best match".to_string()),
        )
        .await
        .expect("assign expert");
        assert_eq!(applied.assignment_role, "teacher");
        assert!(applied.score > 0);
        assert!(applied.previous_user_id.is_none());

        let class = fetch_class(&pool, &caller, &fixture.class_id)
            .await
            .expect("class after assign");
        assert_eq!(
            class.teacher_id.as_deref(),
            Some(fixture.expert_id.as_str())
        );
        // The future session picked the teacher up too.
        let session_teacher = sqlx::query_scalar::<_, Option<String>>(
            "SELECT teacher_id::text FROM class_sessions \
             WHERE class_id = $1::uuid AND deleted_at IS NULL",
        )
        .bind(&fixture.class_id)
        .fetch_one(&pool)
        .await
        .expect("session teacher");
        assert_eq!(session_teacher.as_deref(), Some(fixture.expert_id.as_str()));

        // Re-assigning the same teacher is a conflict,
        // and the conflicted teacher stays refused.
        let repeat = assign_core(
            &pool,
            &caller,
            &fixture.class_id,
            &fixture.expert_id,
            "teacher",
            None,
        )
        .await
        .expect_err("repeat assignment refused");
        assert_eq!(repeat.code, "TEACHER_MATCHING_ALREADY_ASSIGNED");
        let conflicted = assign_core(
            &pool,
            &caller,
            &fixture.class_id,
            &fixture.conflicted_id,
            "teacher",
            None,
        )
        .await
        .expect_err("conflicted assignment refused");
        assert_eq!(conflicted.code, "TEACHER_MATCHING_CONFLICT");
        let on_leave = assign_core(
            &pool,
            &caller,
            &fixture.class_id,
            &fixture.on_leave_id,
            "teacher",
            None,
        )
        .await
        .expect_err("on-leave assignment refused");
        assert_eq!(on_leave.code, "TEACHER_MATCHING_ON_LEAVE");

        // Assistant assignment takes the TA pool.
        let assistant = assign_core(
            &pool,
            &caller,
            &fixture.class_id,
            &fixture.assistant_id,
            "assistant",
            None,
        )
        .await
        .expect("assign assistant");
        assert_eq!(assistant.assignment_role, "assistant");
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn cross_center_class_and_candidate_are_not_found() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let caller = caller(&fixture);
        let foreign_caller = Caller {
            user_id: fixture.manager_id.clone(),
            center_id: fixture.other_center_id.clone(),
        };
        let foreign_class = fetch_class(&pool, &foreign_caller, &fixture.class_id)
            .await
            .expect_err("foreign class hidden");
        assert_eq!(foreign_class.code, "CLASS_NOT_FOUND");
        let foreign_candidate = assign_core(
            &pool,
            &caller,
            &fixture.class_id,
            &fixture.other_teacher_id,
            "teacher",
            None,
        )
        .await
        .expect_err("foreign candidate hidden");
        assert_eq!(
            foreign_candidate.code,
            "TEACHER_MATCHING_CANDIDATE_NOT_FOUND"
        );
    }
}
