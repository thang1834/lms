//! HTTP handlers for course video lessons and anti-skip watch
//! progress (phase 4, issue #8).
//!
//! Tenant isolation mirrors assignments/discussions: the caller's
//! `center_id` scopes every read and write, another center's
//! course or lesson (or a soft-deleted one, or one outside the
//! caller's assignment/enrollment scope) answers the same
//! `COURSE_NOT_FOUND`/`LESSON_NOT_FOUND` as a missing record, and
//! platform-level accounts are refused. RBAC matrix sections 3.2
//! and 3.8: `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR` reach the whole center, `TEACHER`/`TA`
//! only published lessons of courses they teach or assist a class
//! of, `STUDENT` only published lessons of a published course
//! they are actively enrolled in through a class; `PARENT` reads
//! only the linked child's progress and never receives a video
//! URL. Lesson create/update/delete need `lessons:create` /
//! `lessons:update` / `lessons:delete` (seeded to `SUPER_ADMIN`
//! and `ACADEMIC_MANAGER`, matching courses).
//!
//! Anti-skip is a deterrent, not DRM. The heartbeat endpoint
//! trusts only the server clock: `max_watched_seconds` never
//! decreases and one heartbeat may advance it by at most the real
//! elapsed time since the previous heartbeat (capped per
//! heartbeat so a long pause grants no skip credit) times the
//! maximum credited playback rate, plus a small tolerance. A
//! reported position beyond that ceiling is clamped to the
//! ceiling and the response carries `clamped: true` with
//! `allowedPositionSeconds` so the player seeks back; the
//! `VIDEO_SEEK_NOT_ALLOWED` code stays reserved for a future
//! hard-reject mode. Lessons unlock sequentially: the first
//! published lesson is open, each next one opens when the
//! previous completes at 95% of its declared duration (the tail
//! is usually credits), and a locked lesson exposes no
//! `videoUrl` and refuses heartbeats with `422 LESSON_LOCKED`.
//! There is no upload/transcoding, signed URL or real DRM yet.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that reach lessons/progress for the whole center.
const LESSON_MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
const LESSON_STAFF_ROLES: [&str; 2] = ["TEACHER", "TA"];
const LESSON_STATUSES: [&str; 3] = ["draft", "published", "archived"];
const MAX_TITLE_CHARS: usize = 200;
const MAX_VIDEO_URL_CHARS: usize = 2048;
const MAX_DURATION_SECONDS: i64 = 86_400;
const MAX_SORT_ORDER: i64 = 10_000;
/// Completion threshold: max watched reaching this percent of the
/// declared duration completes the lesson.
const COMPLETION_PERCENT: i64 = 95;
/// Fastest playback the server credits (2x speed plus jitter
/// headroom), as a numerator over 2 to stay in integer math:
/// credited advance = elapsed * 5 / 2.
const CREDIT_RATE_NUMERATOR: i64 = 5;
const CREDIT_RATE_DENOMINATOR: i64 = 2;
/// Elapsed time credited per heartbeat at most; the player beats
/// every few seconds, so a longer gap is a pause, not watching.
const MAX_CREDITED_ELAPSED_SECONDS: i64 = 60;
/// Small slack for clock/network jitter and the first seconds of
/// a lesson, added to every ceiling.
const SEEK_TOLERANCE_SECONDS: i64 = 5;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One course video lesson with the subject student's progress.
/// `videoUrl` is null while the lesson is locked for the subject
/// (and always null in a parent's progress view).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CourseLesson {
    pub id: String,
    pub course_id: String,
    pub title: String,
    pub video_url: Option<String>,
    pub duration_seconds: i64,
    pub sort_order: i64,
    /// `draft`, `published` or `archived`.
    pub status: String,
    /// Sequential unlock state for the subject student; staff
    /// preview without a subject sees every lesson unlocked.
    pub unlocked: bool,
    pub completed: bool,
    pub last_position_seconds: i64,
    pub max_watched_seconds: i64,
    /// Watched percent of this lesson, 0-100.
    pub progress_percent: i64,
    pub completed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Lessons of one course in watch order with the subject
/// student's course-level progress. The list is returned whole
/// (no pagination) because sequential unlock is defined over the
/// full ordered list; `studentUserId` is null in staff preview.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CourseLessons {
    pub course_id: String,
    pub course_code: String,
    pub course_name: String,
    pub course_status: String,
    pub student_user_id: Option<String>,
    pub student_name: Option<String>,
    pub total_lessons: i64,
    pub completed_lessons: i64,
    /// Completed lessons over total lessons, 0-100.
    pub progress_percent: i64,
    pub lessons: Vec<CourseLesson>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateLessonRequest {
    pub title: String,
    pub video_url: String,
    pub duration_seconds: i64,
    pub sort_order: Option<i64>,
    /// `draft` (default), `published` or `archived`.
    pub status: Option<String>,
}

/// Partial update; omitted fields keep their current values.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateLessonRequest {
    pub title: Option<String>,
    pub video_url: Option<String>,
    pub duration_seconds: Option<i64>,
    pub sort_order: Option<i64>,
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct CourseProgressQuery {
    /// Subject student; required for staff and parents, defaults
    /// to the caller for a student.
    pub student_id: Option<String>,
}

/// One watch-progress heartbeat from the player. The server
/// credits at most the real elapsed time since the previous
/// heartbeat; there is deliberately no completed flag to declare.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatRequest {
    pub position_seconds: i64,
}

/// Server-computed progress after one heartbeat. When `clamped`
/// is true the reported position jumped past the watched
/// frontier and the player must seek back to
/// `allowedPositionSeconds`.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatResult {
    pub lesson_id: String,
    pub last_position_seconds: i64,
    pub max_watched_seconds: i64,
    pub allowed_position_seconds: i64,
    pub clamped: bool,
    pub completed: bool,
    pub completed_at: Option<String>,
    /// Watched percent of this lesson, 0-100.
    pub progress_percent: i64,
    pub total_lessons: i64,
    pub completed_lessons: i64,
    /// Completed published lessons over total, 0-100.
    pub course_progress_percent: i64,
    /// True when this heartbeat completed the lesson and a next
    /// published lesson exists to unlock.
    pub next_lesson_unlocked: bool,
}

// ---------------------------------------------------------------------
// Pure validation, scope and anti-skip decisions
// ---------------------------------------------------------------------

/// How far a caller reaches into one course's lessons.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CourseReach {
    /// Manager role: the whole center, every lesson status.
    Center,
    /// TEACHER/TA assigned to a class of the course.
    Assigned,
    /// STUDENT actively enrolled in a class of the course.
    Enrolled,
}

/// The caller's staffing relation to the course, as a two-variant
/// enum instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallerAssignment {
    Assigned,
    NotAssigned,
}

/// Whether the caller is actively enrolled in a class of the
/// course, as a two-variant enum.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallerEnrollment {
    Enrolled,
    NotEnrolled,
}

fn course_reach(
    roles: &[String],
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
) -> Option<CourseReach> {
    if roles
        .iter()
        .any(|role| LESSON_MANAGER_ROLES.contains(&role.as_str()))
    {
        Some(CourseReach::Center)
    } else if assignment == CallerAssignment::Assigned
        && roles
            .iter()
            .any(|role| LESSON_STAFF_ROLES.contains(&role.as_str()))
    {
        Some(CourseReach::Assigned)
    } else if enrollment == CallerEnrollment::Enrolled && roles.iter().any(|role| role == "STUDENT")
    {
        Some(CourseReach::Enrolled)
    } else {
        None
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

/// Video URLs are plain http(s) links in this slice (no upload,
/// no signed URLs); anything else is refused so a lesson can
/// never smuggle a `javascript:` or credential-bearing URL into
/// the player.
fn validate_video_url(raw: &str) -> Result<String, ApiError> {
    let url = raw.trim();
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let host_ok = rest.is_some_and(|rest| {
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        !host.is_empty() && !host.contains('@') && host.contains('.')
    });
    if url.chars().count() > MAX_VIDEO_URL_CHARS
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
        || !host_ok
    {
        return Err(ApiError::validation(
            "videoUrl must be an http(s) URL with a host.",
        ));
    }
    Ok(url.to_string())
}

fn validate_duration(raw: i64) -> Result<i64, ApiError> {
    if (1..=MAX_DURATION_SECONDS).contains(&raw) {
        Ok(raw)
    } else {
        Err(ApiError::validation(
            "durationSeconds must be between 1 and 86400.",
        ))
    }
}

fn validate_sort_order(raw: i64) -> Result<i64, ApiError> {
    if (0..=MAX_SORT_ORDER).contains(&raw) {
        Ok(raw)
    } else {
        Err(ApiError::validation(
            "sortOrder must be between 0 and 10000.",
        ))
    }
}

fn validate_status(raw: &str) -> Result<String, ApiError> {
    if LESSON_STATUSES.contains(&raw) {
        Ok(raw.to_string())
    } else {
        Err(ApiError::validation(
            "status must be draft, published or archived.",
        ))
    }
}

/// Whether the subject may see the video URL of a lesson: staff
/// preview and unlocked lessons yes, locked lessons and the
/// parent progress view no.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum VideoVisibility {
    Visible,
    Hidden,
}

/// Sequential unlock flags over the ordered published lessons:
/// the first is open, each next opens once the previous one is
/// completed. A completed lesson stays unlocked even if an
/// earlier lesson was inserted later.
fn unlock_flags(completed: &[bool]) -> Vec<bool> {
    let mut previous_completed = true;
    completed
        .iter()
        .map(|done| {
            let unlocked = previous_completed || *done;
            previous_completed = *done;
            unlocked
        })
        .collect()
}

/// Whether a watched frontier completes a lesson (95% rule).
fn is_completed(max_watched_seconds: i64, duration_seconds: i64) -> bool {
    duration_seconds > 0
        && max_watched_seconds.saturating_mul(100)
            >= duration_seconds.saturating_mul(COMPLETION_PERCENT)
}

fn lesson_progress_percent(max_watched_seconds: i64, duration_seconds: i64) -> i64 {
    if duration_seconds <= 0 {
        return 0;
    }
    (max_watched_seconds.max(0).saturating_mul(100) / duration_seconds).min(100)
}

fn course_progress_percent(completed_lessons: i64, total_lessons: i64) -> i64 {
    if total_lessons <= 0 {
        return 0;
    }
    (completed_lessons.max(0).saturating_mul(100) / total_lessons).min(100)
}

/// Outcome of one heartbeat against the stored frontier.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct HeartbeatDecision {
    /// Position the player may sit at after this heartbeat.
    accepted_position_seconds: i64,
    /// New monotonic watched frontier.
    max_watched_seconds: i64,
    /// Ceiling the reported position was judged against.
    allowed_position_seconds: i64,
    /// The report jumped past the ceiling and was clamped.
    clamped: bool,
}

/// Anti-skip decision. The ceiling is the previous frontier plus
/// the credited advance for the real elapsed time since the
/// previous heartbeat (capped, so returning after a long pause
/// grants no skip credit) plus tolerance. Rewatching at or below
/// the frontier is always accepted and never lowers it.
fn heartbeat_decision(
    reported_position_seconds: i64,
    previous_max_watched_seconds: i64,
    elapsed_seconds: i64,
    duration_seconds: i64,
) -> HeartbeatDecision {
    let reported = reported_position_seconds.clamp(0, duration_seconds.max(0));
    let credited_elapsed = elapsed_seconds.clamp(0, MAX_CREDITED_ELAPSED_SECONDS);
    let credited_advance = credited_elapsed * CREDIT_RATE_NUMERATOR / CREDIT_RATE_DENOMINATOR;
    let ceiling = (previous_max_watched_seconds
        .saturating_add(credited_advance)
        .saturating_add(SEEK_TOLERANCE_SECONDS))
    .min(duration_seconds.max(0))
    .max(previous_max_watched_seconds.min(duration_seconds.max(0)));
    let clamped = reported > ceiling;
    let accepted = if clamped { ceiling } else { reported };
    HeartbeatDecision {
        accepted_position_seconds: accepted,
        max_watched_seconds: previous_max_watched_seconds.max(accepted),
        allowed_position_seconds: ceiling,
        clamped,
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

fn course_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "COURSE_NOT_FOUND",
        "Course was not found.",
    )
}

fn lesson_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "LESSON_NOT_FOUND",
        "Lesson was not found.",
    )
}

fn student_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "STUDENT_NOT_FOUND",
        "Student was not found.",
    )
}

fn lesson_locked() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "LESSON_LOCKED",
        "Lesson is locked; complete the previous lesson first.",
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

/// One live course of the center plus the caller's relation to
/// it (assigned to a class of it, enrolled in a class of it).
struct CourseScope {
    course_id: String,
    code: String,
    name: String,
    status: String,
    assignment: CallerAssignment,
    enrollment: CallerEnrollment,
}

async fn load_course_scope(
    pool: &sqlx::PgPool,
    center_id: &str,
    course_id: &str,
    caller_user_id: &str,
) -> Result<CourseScope, ApiError> {
    if uuid::Uuid::parse_str(course_id).is_err() {
        return Err(course_not_found());
    }
    let row = sqlx::query(
        "SELECT c.id::text AS course_id, c.code, c.name, c.status, \
             EXISTS( \
                 SELECT 1 FROM classes cl \
                 WHERE cl.course_id = c.id AND cl.deleted_at IS NULL \
                   AND (cl.teacher_id = $3::uuid \
                        OR cl.assistant_id = $3::uuid)) \
                 AS caller_assigned, \
             EXISTS( \
                 SELECT 1 FROM enrollments e \
                 JOIN classes cl ON cl.id = e.class_id \
                 WHERE cl.course_id = c.id AND e.student_id = $3::uuid \
                   AND e.status = 'active' AND e.deleted_at IS NULL \
                   AND cl.deleted_at IS NULL) \
                 AS caller_enrolled \
         FROM courses c \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL",
    )
    .bind(course_id)
    .bind(center_id)
    .bind(caller_user_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(course_not_found());
    };
    Ok(CourseScope {
        course_id: row.try_get("course_id")?,
        code: row.try_get("code")?,
        name: row.try_get("name")?,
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
    })
}

/// One live lesson with its course and the caller's relation to
/// that course.
struct LessonScope {
    lesson_id: String,
    course_id: String,
    course_status: String,
    status: String,
    duration_seconds: i64,
    sort_order: i64,
    created_at: String,
    enrollment: CallerEnrollment,
}

async fn load_lesson_scope(
    pool: &sqlx::PgPool,
    center_id: &str,
    lesson_id: &str,
    caller_user_id: &str,
) -> Result<LessonScope, ApiError> {
    if uuid::Uuid::parse_str(lesson_id).is_err() {
        return Err(lesson_not_found());
    }
    let row = sqlx::query(
        "SELECT l.id::text AS lesson_id, l.course_id::text AS course_id, \
             c.status AS course_status, l.status, l.duration_seconds, \
             l.sort_order, l.created_at::text AS created_at, \
             EXISTS( \
                 SELECT 1 FROM enrollments e \
                 JOIN classes cl ON cl.id = e.class_id \
                 WHERE cl.course_id = c.id AND e.student_id = $3::uuid \
                   AND e.status = 'active' AND e.deleted_at IS NULL \
                   AND cl.deleted_at IS NULL) \
                 AS caller_enrolled \
         FROM course_lessons l \
         JOIN courses c ON c.id = l.course_id \
         WHERE l.id = $1::uuid AND l.center_id = $2::uuid \
           AND l.deleted_at IS NULL AND c.deleted_at IS NULL",
    )
    .bind(lesson_id)
    .bind(center_id)
    .bind(caller_user_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(lesson_not_found());
    };
    Ok(LessonScope {
        lesson_id: row.try_get("lesson_id")?,
        course_id: row.try_get("course_id")?,
        course_status: row.try_get("course_status")?,
        status: row.try_get("status")?,
        duration_seconds: i64::from(row.try_get::<i32, _>("duration_seconds")?),
        sort_order: i64::from(row.try_get::<i32, _>("sort_order")?),
        created_at: row.try_get("created_at")?,
        enrollment: if row.try_get::<bool, _>("caller_enrolled")? {
            CallerEnrollment::Enrolled
        } else {
            CallerEnrollment::NotEnrolled
        },
    })
}

/// Subject student of a progress view, resolved and scope-checked
/// by the caller of [`load_course_lessons`].
struct SubjectStudent {
    user_id: String,
    name: String,
}

/// Which lessons a view includes: managers preview every status,
/// everyone else only published lessons.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LessonVisibility {
    AllStatuses,
    PublishedOnly,
}

/// Loads the ordered lessons of a course with the subject
/// student's progress (or staff preview when `subject` is None)
/// and applies sequential unlock + video-URL hiding.
async fn load_course_lessons(
    pool: &sqlx::PgPool,
    center_id: &str,
    course: &CourseScope,
    subject: Option<&SubjectStudent>,
    visibility: LessonVisibility,
    video: VideoVisibility,
) -> Result<CourseLessons, ApiError> {
    let subject_id = subject.map(|student| student.user_id.as_str());
    let rows = sqlx::query(
        "SELECT l.id::text AS id, l.title, l.video_url, \
             l.duration_seconds, l.sort_order, l.status, \
             COALESCE(p.last_position_seconds, 0) AS last_position_seconds, \
             COALESCE(p.max_watched_seconds, 0) AS max_watched_seconds, \
             p.completed_at::text AS completed_at, \
             l.created_at::text AS created_at, \
             l.updated_at::text AS updated_at \
         FROM course_lessons l \
         LEFT JOIN lesson_progress p \
           ON p.lesson_id = l.id AND p.deleted_at IS NULL \
          AND p.student_user_id = $3::uuid \
         WHERE l.course_id = $1::uuid AND l.center_id = $2::uuid \
           AND l.deleted_at IS NULL \
           AND ($4 OR l.status = 'published') \
         ORDER BY l.sort_order ASC, l.created_at ASC, l.id ASC",
    )
    .bind(&course.course_id)
    .bind(center_id)
    .bind(subject_id)
    .bind(visibility == LessonVisibility::AllStatuses)
    .fetch_all(pool)
    .await?;
    let mut lessons = Vec::with_capacity(rows.len());
    for row in &rows {
        let duration_seconds = i64::from(row.try_get::<i32, _>("duration_seconds")?);
        let max_watched_seconds = i64::from(row.try_get::<i32, _>("max_watched_seconds")?);
        let completed_at: Option<String> = row.try_get("completed_at")?;
        lessons.push(CourseLesson {
            id: row.try_get("id")?,
            course_id: course.course_id.clone(),
            title: row.try_get("title")?,
            video_url: Some(row.try_get("video_url")?),
            duration_seconds,
            sort_order: i64::from(row.try_get::<i32, _>("sort_order")?),
            status: row.try_get("status")?,
            unlocked: true,
            completed: completed_at.is_some()
                || is_completed(max_watched_seconds, duration_seconds),
            last_position_seconds: i64::from(row.try_get::<i32, _>("last_position_seconds")?),
            max_watched_seconds,
            progress_percent: lesson_progress_percent(max_watched_seconds, duration_seconds),
            completed_at,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        });
    }
    if subject.is_some() {
        // Sequential unlock is defined over published lessons; a
        // draft/archived row in a manager's subject view never
        // blocks the next published lesson.
        let published_completed: Vec<bool> = lessons
            .iter()
            .filter(|lesson| lesson.status == "published")
            .map(|lesson| lesson.completed)
            .collect();
        let flags = unlock_flags(&published_completed);
        let mut flag_iter = flags.into_iter();
        for lesson in &mut lessons {
            if lesson.status == "published" {
                lesson.unlocked = flag_iter.next().unwrap_or(true);
            }
        }
    }
    for lesson in &mut lessons {
        if video == VideoVisibility::Hidden || !lesson.unlocked {
            lesson.video_url = None;
        }
    }
    let total_lessons = i64::try_from(lessons.len()).unwrap_or(i64::MAX);
    let completed_lessons =
        i64::try_from(lessons.iter().filter(|lesson| lesson.completed).count()).unwrap_or(i64::MAX);
    Ok(CourseLessons {
        course_id: course.course_id.clone(),
        course_code: course.code.clone(),
        course_name: course.name.clone(),
        course_status: course.status.clone(),
        student_user_id: subject.map(|student| student.user_id.clone()),
        student_name: subject.map(|student| student.name.clone()),
        total_lessons,
        completed_lessons,
        progress_percent: course_progress_percent(completed_lessons, total_lessons),
        lessons,
    })
}

/// Loads one lesson as a DTO in staff-preview shape (no subject
/// progress), for create/update responses.
async fn load_lesson(
    pool: &sqlx::PgPool,
    center_id: &str,
    lesson_id: &str,
) -> Result<CourseLesson, ApiError> {
    let row = sqlx::query(
        "SELECT l.id::text AS id, l.course_id::text AS course_id, \
             l.title, l.video_url, l.duration_seconds, l.sort_order, \
             l.status, l.created_at::text AS created_at, \
             l.updated_at::text AS updated_at \
         FROM course_lessons l \
         WHERE l.id = $1::uuid AND l.center_id = $2::uuid \
           AND l.deleted_at IS NULL",
    )
    .bind(lesson_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(lesson_not_found());
    };
    let duration_seconds = i64::from(row.try_get::<i32, _>("duration_seconds")?);
    Ok(CourseLesson {
        id: row.try_get("id")?,
        course_id: row.try_get("course_id")?,
        title: row.try_get("title")?,
        video_url: Some(row.try_get("video_url")?),
        duration_seconds,
        sort_order: i64::from(row.try_get::<i32, _>("sort_order")?),
        status: row.try_get("status")?,
        unlocked: true,
        completed: false,
        last_position_seconds: 0,
        max_watched_seconds: 0,
        progress_percent: 0,
        completed_at: None,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

// ---------------------------------------------------------------------
// Lesson endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/courses/{id}/lessons` — ordered lessons of one
/// course; a student sees own progress and sequential unlock,
/// staff preview without a subject.
#[utoipa::path(
    get,
    path = "/api/v1/courses/{id}/lessons",
    tag = "lessons",
    description = "Ordered video lessons of one course with course progress percent; STUDENT sees own progress, sequential unlock flags and no videoUrl on locked lessons (published course and lessons only), TEACHER/TA published lessons of assigned courses, managers every status. Requires permission lessons:read.",
    params(("id" = String, Path, description = "Course id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Course lessons with progress", body = Envelope<CourseLessons>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_course_lessons(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(course_id): Path<String>,
) -> Result<Json<Envelope<CourseLessons>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "lessons:read").await?;
    let center_id = require_center(&caller)?;
    let course = load_course_scope(&state.pool, &center_id, &course_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    let reach =
        course_reach(&roles, course.assignment, course.enrollment).ok_or_else(course_not_found)?;
    let (subject, visibility) = match reach {
        CourseReach::Center => (None, LessonVisibility::AllStatuses),
        CourseReach::Assigned => (None, LessonVisibility::PublishedOnly),
        CourseReach::Enrolled => {
            if course.status != "published" {
                return Err(course_not_found());
            }
            let name: String =
                sqlx::query_scalar("SELECT full_name FROM users WHERE id = $1::uuid")
                    .bind(caller.user_id())
                    .fetch_one(&state.pool)
                    .await?;
            (
                Some(SubjectStudent {
                    user_id: caller.user_id().to_string(),
                    name,
                }),
                LessonVisibility::PublishedOnly,
            )
        }
    };
    Ok(Envelope::ok(
        load_course_lessons(
            &state.pool,
            &center_id,
            &course,
            subject.as_ref(),
            visibility,
            VideoVisibility::Visible,
        )
        .await?,
    ))
}

/// `POST /api/v1/courses/{id}/lessons` — create a lesson.
#[utoipa::path(
    post,
    path = "/api/v1/courses/{id}/lessons",
    tag = "lessons",
    description = "Create a video lesson in a course of the caller's center (title, http(s) videoUrl, durationSeconds, sortOrder, status draft/published/archived). Requires permission lessons:create.",
    params(("id" = String, Path, description = "Course id (UUID)")),
    request_body = CreateLessonRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created lesson", body = Envelope<CourseLesson>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_lesson(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(course_id): Path<String>,
    Json(request): Json<CreateLessonRequest>,
) -> Result<(StatusCode, Json<Envelope<CourseLesson>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "lessons:create").await?;
    let center_id = require_center(&caller)?;
    let title = validate_title(&request.title)?;
    let video_url = validate_video_url(&request.video_url)?;
    let duration_seconds = validate_duration(request.duration_seconds)?;
    let sort_order = validate_sort_order(request.sort_order.unwrap_or(0))?;
    let status = validate_status(request.status.as_deref().unwrap_or("draft"))?;
    let course = load_course_scope(&state.pool, &center_id, &course_id, caller.user_id()).await?;
    let mut tx = state.pool.begin().await?;
    let lesson_id: String = sqlx::query_scalar(
        "INSERT INTO course_lessons \
             (center_id, course_id, title, video_url, duration_seconds, \
              sort_order, status) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&course.course_id)
    .bind(&title)
    .bind(&video_url)
    .bind(i32::try_from(duration_seconds).unwrap_or(i32::MAX))
    .bind(i32::try_from(sort_order).unwrap_or(i32::MAX))
    .bind(&status)
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "lesson.created",
        "course_lesson",
        &lesson_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_lesson(&state.pool, &center_id, &lesson_id).await?),
    ))
}

/// `PUT /api/v1/lessons/{id}` — partial lesson update.
#[utoipa::path(
    put,
    path = "/api/v1/lessons/{id}",
    tag = "lessons",
    description = "Partially update a video lesson (title, videoUrl, durationSeconds, sortOrder, status); omitted fields keep current values. Requires permission lessons:update.",
    params(("id" = String, Path, description = "Lesson id (UUID)")),
    request_body = UpdateLessonRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated lesson", body = Envelope<CourseLesson>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_lesson(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(lesson_id): Path<String>,
    Json(request): Json<UpdateLessonRequest>,
) -> Result<Json<Envelope<CourseLesson>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "lessons:update").await?;
    let center_id = require_center(&caller)?;
    let title = request.title.as_deref().map(validate_title).transpose()?;
    let video_url = request
        .video_url
        .as_deref()
        .map(validate_video_url)
        .transpose()?;
    let duration_seconds = request
        .duration_seconds
        .map(validate_duration)
        .transpose()?;
    let sort_order = request.sort_order.map(validate_sort_order).transpose()?;
    let status = request.status.as_deref().map(validate_status).transpose()?;
    let scope = load_lesson_scope(&state.pool, &center_id, &lesson_id, caller.user_id()).await?;
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE course_lessons SET \
             title = COALESCE($3, title), \
             video_url = COALESCE($4, video_url), \
             duration_seconds = COALESCE($5, duration_seconds), \
             sort_order = COALESCE($6, sort_order), \
             status = COALESCE($7, status), \
             updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&scope.lesson_id)
    .bind(&center_id)
    .bind(title.as_deref())
    .bind(video_url.as_deref())
    .bind(duration_seconds.map(|value| i32::try_from(value).unwrap_or(i32::MAX)))
    .bind(sort_order.map(|value| i32::try_from(value).unwrap_or(i32::MAX)))
    .bind(status.as_deref())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "lesson.updated",
        "course_lesson",
        &scope.lesson_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_lesson(&state.pool, &center_id, &scope.lesson_id).await?,
    ))
}

/// `DELETE /api/v1/lessons/{id}` — soft-delete a lesson; stored
/// progress rows stay for history but stop counting.
#[utoipa::path(
    delete,
    path = "/api/v1/lessons/{id}",
    tag = "lessons",
    description = "Soft-delete a video lesson; stored progress stays for history but no longer counts. Requires permission lessons:delete.",
    params(("id" = String, Path, description = "Lesson id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_lesson(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(lesson_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "lessons:delete").await?;
    let center_id = require_center(&caller)?;
    let scope = load_lesson_scope(&state.pool, &center_id, &lesson_id, caller.user_id()).await?;
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE course_lessons SET deleted_at = now(), updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&scope.lesson_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "lesson.deleted",
        "course_lesson",
        &scope.lesson_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------
// Progress endpoints
// ---------------------------------------------------------------------

/// Subject-student facts for the progress view: enrollment in a
/// class of the course and an active parent link to the caller.
struct SubjectFacts {
    student: SubjectStudent,
    enrolled: CallerEnrollment,
    linked_to_caller: bool,
}

async fn load_subject_facts(
    pool: &sqlx::PgPool,
    center_id: &str,
    course_id: &str,
    student_id: &str,
    caller_user_id: &str,
) -> Result<SubjectFacts, ApiError> {
    if uuid::Uuid::parse_str(student_id).is_err() {
        return Err(student_not_found());
    }
    let row = sqlx::query(
        "SELECT u.id::text AS user_id, u.full_name, \
             EXISTS( \
                 SELECT 1 FROM enrollments e \
                 JOIN classes cl ON cl.id = e.class_id \
                 WHERE cl.course_id = $3::uuid \
                   AND e.student_id = u.id \
                   AND e.status = 'active' AND e.deleted_at IS NULL \
                   AND cl.deleted_at IS NULL) \
                 AS subject_enrolled, \
             EXISTS( \
                 SELECT 1 FROM parent_student_links l \
                 WHERE l.parent_user_id = $4::uuid \
                   AND l.student_user_id = u.id \
                   AND l.deleted_at IS NULL \
                   AND (l.center_id IS NULL \
                        OR l.center_id = $2::uuid)) \
                 AS linked_to_caller \
         FROM users u \
         WHERE u.id = $1::uuid AND u.center_id = $2::uuid",
    )
    .bind(student_id)
    .bind(center_id)
    .bind(course_id)
    .bind(caller_user_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(student_not_found());
    };
    Ok(SubjectFacts {
        student: SubjectStudent {
            user_id: row.try_get("user_id")?,
            name: row.try_get("full_name")?,
        },
        enrolled: if row.try_get::<bool, _>("subject_enrolled")? {
            CallerEnrollment::Enrolled
        } else {
            CallerEnrollment::NotEnrolled
        },
        linked_to_caller: row.try_get("linked_to_caller")?,
    })
}

/// `GET /api/v1/courses/{id}/progress` — one student's progress
/// over the published lessons of a course (CLASS/OWN/CHILD).
#[utoipa::path(
    get,
    path = "/api/v1/courses/{id}/progress",
    tag = "lessons",
    description = "One student's watch progress over the published lessons of a course with completed/total and progress percent; STUDENT own (studentId optional), PARENT linked child only and without videoUrl, TEACHER/TA assigned courses, managers whole center. Requires permission lesson-progress:read.",
    params(("id" = String, Path, description = "Course id (UUID)"), CourseProgressQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Course progress of the subject student", body = Envelope<CourseLessons>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_course_progress(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(course_id): Path<String>,
    Query(query): Query<CourseProgressQuery>,
) -> Result<Json<Envelope<CourseLessons>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "lesson-progress:read").await?;
    let center_id = require_center(&caller)?;
    let course = load_course_scope(&state.pool, &center_id, &course_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    let is_manager = roles
        .iter()
        .any(|role| LESSON_MANAGER_ROLES.contains(&role.as_str()));
    let is_staff = roles
        .iter()
        .any(|role| LESSON_STAFF_ROLES.contains(&role.as_str()));
    let is_student = roles.iter().any(|role| role == "STUDENT");
    let is_parent = roles.iter().any(|role| role == "PARENT");
    let requested = query
        .student_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let (subject, video) =
        if is_student && requested.is_none_or(|student_id| student_id == caller.user_id()) {
            if course.enrollment != CallerEnrollment::Enrolled || course.status != "published" {
                return Err(course_not_found());
            }
            let facts = load_subject_facts(
                &state.pool,
                &center_id,
                &course.course_id,
                caller.user_id(),
                caller.user_id(),
            )
            .await?;
            (facts.student, VideoVisibility::Visible)
        } else {
            let Some(student_id) = requested else {
                return Err(ApiError::validation(
                    "studentId is required for staff and parent progress views.",
                ));
            };
            if is_student && !is_manager && !is_staff && !is_parent {
                return Err(student_not_found());
            }
            let facts = load_subject_facts(
                &state.pool,
                &center_id,
                &course.course_id,
                student_id,
                caller.user_id(),
            )
            .await?;
            let video = if is_manager {
                VideoVisibility::Visible
            } else if is_staff {
                if course.assignment != CallerAssignment::Assigned {
                    return Err(course_not_found());
                }
                if facts.enrolled != CallerEnrollment::Enrolled {
                    return Err(student_not_found());
                }
                VideoVisibility::Visible
            } else if is_parent {
                if !facts.linked_to_caller || facts.enrolled != CallerEnrollment::Enrolled {
                    return Err(student_not_found());
                }
                VideoVisibility::Hidden
            } else {
                return Err(permission_denied());
            };
            (facts.student, video)
        };
    Ok(Envelope::ok(
        load_course_lessons(
            &state.pool,
            &center_id,
            &course,
            Some(&subject),
            LessonVisibility::PublishedOnly,
            video,
        )
        .await?,
    ))
}

/// `POST /api/v1/lessons/{id}/heartbeat` — anti-skip watch
/// heartbeat; the server credits only real elapsed time.
#[utoipa::path(
    post,
    path = "/api/v1/lessons/{id}/heartbeat",
    tag = "lessons",
    description = "Anti-skip watch heartbeat (deterrent, not DRM): maxWatchedSeconds never decreases and advances at most by the real elapsed time since the previous heartbeat (capped per heartbeat) times the maximum credited playback rate plus tolerance; a position beyond the ceiling is clamped and flagged with allowedPositionSeconds. Completing at 95% of duration unlocks the next published lesson; a locked lesson answers 422 LESSON_LOCKED. Requires permission lesson-progress:update.",
    params(("id" = String, Path, description = "Lesson id (UUID)")),
    request_body = HeartbeatRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Server-computed progress after the heartbeat", body = Envelope<HeartbeatResult>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn lesson_heartbeat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(lesson_id): Path<String>,
    Json(request): Json<HeartbeatRequest>,
) -> Result<Json<Envelope<HeartbeatResult>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "lesson-progress:update").await?;
    let center_id = require_center(&caller)?;
    if request.position_seconds < 0 {
        return Err(ApiError::validation(
            "positionSeconds must not be negative.",
        ));
    }
    let scope = load_lesson_scope(&state.pool, &center_id, &lesson_id, caller.user_id()).await?;
    let roles = caller_roles(&state, &caller).await?;
    if !roles.iter().any(|role| role == "STUDENT") {
        return Err(permission_denied());
    }
    if scope.enrollment != CallerEnrollment::Enrolled
        || scope.status != "published"
        || scope.course_status != "published"
    {
        return Err(lesson_not_found());
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!(
            "lesson-progress:{}:{}",
            scope.lesson_id,
            caller.user_id()
        ))
        .execute(&mut *tx)
        .await?;
    // Sequential unlock: the previous published lesson must be
    // completed before this one accepts heartbeats.
    let previous = sqlx::query(
        "SELECT l.duration_seconds, \
             COALESCE(p.max_watched_seconds, 0) AS max_watched_seconds, \
             p.completed_at::text AS completed_at \
         FROM course_lessons l \
         LEFT JOIN lesson_progress p \
           ON p.lesson_id = l.id AND p.deleted_at IS NULL \
          AND p.student_user_id = $4::uuid \
         WHERE l.course_id = $1::uuid AND l.center_id = $2::uuid \
           AND l.status = 'published' AND l.deleted_at IS NULL \
           AND (l.sort_order, l.created_at, l.id) \
               < ($3::integer, $5::timestamptz, $6::uuid) \
         ORDER BY l.sort_order DESC, l.created_at DESC, l.id DESC \
         LIMIT 1",
    )
    .bind(&scope.course_id)
    .bind(&center_id)
    .bind(i32::try_from(scope.sort_order).unwrap_or(i32::MAX))
    .bind(caller.user_id())
    .bind(&scope.created_at)
    .bind(&scope.lesson_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(previous) = previous {
        let previous_duration = i64::from(previous.try_get::<i32, _>("duration_seconds")?);
        let previous_max = i64::from(previous.try_get::<i32, _>("max_watched_seconds")?);
        let previous_completed_at: Option<String> = previous.try_get("completed_at")?;
        if previous_completed_at.is_none() && !is_completed(previous_max, previous_duration) {
            return Err(lesson_locked());
        }
    }
    let existing = sqlx::query(
        "SELECT max_watched_seconds, completed_at::text AS completed_at, \
             GREATEST(0, extract(epoch FROM now() - last_heartbeat_at))::bigint \
                 AS elapsed_seconds \
         FROM lesson_progress \
         WHERE lesson_id = $1::uuid AND student_user_id = $2::uuid \
           AND center_id = $3::uuid AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(&scope.lesson_id)
    .bind(caller.user_id())
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (previous_max, previous_completed_at, elapsed_seconds) = match &existing {
        Some(row) => (
            i64::from(row.try_get::<i32, _>("max_watched_seconds")?),
            row.try_get::<Option<String>, _>("completed_at")?,
            row.try_get::<i64, _>("elapsed_seconds")?,
        ),
        None => (0, None, 0),
    };
    let decision = heartbeat_decision(
        request.position_seconds,
        previous_max,
        elapsed_seconds,
        scope.duration_seconds,
    );
    let completed_now = is_completed(decision.max_watched_seconds, scope.duration_seconds);
    let completed_at: Option<String> = sqlx::query_scalar(
        "INSERT INTO lesson_progress \
             (center_id, course_id, lesson_id, student_user_id, \
              last_position_seconds, max_watched_seconds, completed_at, \
              last_heartbeat_at) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, \
                 CASE WHEN $7 THEN now() END, now()) \
         ON CONFLICT (lesson_id, student_user_id) \
             WHERE deleted_at IS NULL \
         DO UPDATE SET \
             last_position_seconds = EXCLUDED.last_position_seconds, \
             max_watched_seconds = GREATEST( \
                 lesson_progress.max_watched_seconds, \
                 EXCLUDED.max_watched_seconds), \
             completed_at = COALESCE( \
                 lesson_progress.completed_at, EXCLUDED.completed_at), \
             last_heartbeat_at = now(), \
             updated_at = now() \
         RETURNING completed_at::text",
    )
    .bind(&center_id)
    .bind(&scope.course_id)
    .bind(&scope.lesson_id)
    .bind(caller.user_id())
    .bind(i32::try_from(decision.accepted_position_seconds).unwrap_or(i32::MAX))
    .bind(i32::try_from(decision.max_watched_seconds).unwrap_or(i32::MAX))
    .bind(completed_now)
    .fetch_one(&mut *tx)
    .await?;
    let was_completed =
        previous_completed_at.is_some() || is_completed(previous_max, scope.duration_seconds);
    if completed_now && !was_completed {
        audit_tx(
            &mut tx,
            &center_id,
            caller.user_id(),
            "lesson_progress.completed",
            "course_lesson",
            &scope.lesson_id,
        )
        .await?;
    }
    let counts = sqlx::query(
        "SELECT count(*) AS total_lessons, \
             count(*) FILTER ( \
                 WHERE p.completed_at IS NOT NULL \
                    OR COALESCE(p.max_watched_seconds, 0) * 100 \
                       >= l.duration_seconds * 95) AS completed_lessons, \
             EXISTS( \
                 SELECT 1 FROM course_lessons n \
                 WHERE n.course_id = $1::uuid \
                   AND n.center_id = $2::uuid \
                   AND n.status = 'published' \
                   AND n.deleted_at IS NULL \
                   AND (n.sort_order, n.created_at, n.id) \
                       > ($3::integer, $4::timestamptz, $5::uuid)) \
                 AS has_next \
         FROM course_lessons l \
         LEFT JOIN lesson_progress p \
           ON p.lesson_id = l.id AND p.deleted_at IS NULL \
          AND p.student_user_id = $6::uuid \
         WHERE l.course_id = $1::uuid AND l.center_id = $2::uuid \
           AND l.status = 'published' AND l.deleted_at IS NULL",
    )
    .bind(&scope.course_id)
    .bind(&center_id)
    .bind(i32::try_from(scope.sort_order).unwrap_or(i32::MAX))
    .bind(&scope.created_at)
    .bind(&scope.lesson_id)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    let total_lessons: i64 = counts.try_get("total_lessons")?;
    let completed_lessons: i64 = counts.try_get("completed_lessons")?;
    let has_next: bool = counts.try_get("has_next")?;
    tx.commit().await?;
    Ok(Envelope::ok(HeartbeatResult {
        lesson_id: scope.lesson_id,
        last_position_seconds: decision.accepted_position_seconds,
        max_watched_seconds: decision.max_watched_seconds,
        allowed_position_seconds: decision.allowed_position_seconds,
        clamped: decision.clamped,
        completed: completed_now || previous_completed_at.is_some(),
        completed_at,
        progress_percent: lesson_progress_percent(
            decision.max_watched_seconds,
            scope.duration_seconds,
        ),
        total_lessons,
        completed_lessons,
        course_progress_percent: course_progress_percent(completed_lessons, total_lessons),
        next_lesson_unlocked: completed_now && has_next,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn course_reach_scopes_managers_staff_and_students() {
        use CallerAssignment::{Assigned, NotAssigned};
        use CallerEnrollment::{Enrolled, NotEnrolled};
        for role in ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"] {
            assert_eq!(
                course_reach(&roles(&[role]), NotAssigned, NotEnrolled),
                Some(CourseReach::Center)
            );
        }
        for role in ["TEACHER", "TA"] {
            assert_eq!(
                course_reach(&roles(&[role]), Assigned, NotEnrolled),
                Some(CourseReach::Assigned)
            );
            assert_eq!(course_reach(&roles(&[role]), NotAssigned, Enrolled), None);
        }
        assert_eq!(
            course_reach(&roles(&["STUDENT"]), NotAssigned, Enrolled),
            Some(CourseReach::Enrolled)
        );
        assert_eq!(
            course_reach(&roles(&["STUDENT"]), Assigned, NotEnrolled),
            None
        );
        // Parents use the progress endpoint, never the lesson list.
        for role in ["PARENT", "EXAMINER", "PLATFORM_ADMIN"] {
            assert_eq!(course_reach(&roles(&[role]), Assigned, Enrolled), None);
        }
    }

    #[test]
    fn lesson_payload_validation() {
        assert_eq!(validate_title("  Bài 1  ").unwrap(), "Bài 1");
        assert!(validate_title("").is_err());
        assert!(validate_title(&"x".repeat(MAX_TITLE_CHARS + 1)).is_err());
        assert_eq!(
            validate_video_url(" https://cdn.example.com/a.mp4 ").unwrap(),
            "https://cdn.example.com/a.mp4"
        );
        assert!(validate_video_url("http://videos.example.com/a.mp4").is_ok());
        for bad in [
            "javascript:alert(1)",
            "ftp://cdn.example.com/a.mp4",
            "https://localhost/a.mp4",
            "https://user:pass@cdn.example.com/a.mp4",
            "https://cdn.example.com/a b.mp4",
            "",
        ] {
            assert!(validate_video_url(bad).is_err(), "rejected: {bad}");
        }
        assert_eq!(validate_duration(600).unwrap(), 600);
        assert!(validate_duration(0).is_err());
        assert!(validate_duration(MAX_DURATION_SECONDS + 1).is_err());
        assert_eq!(validate_sort_order(0).unwrap(), 0);
        assert!(validate_sort_order(-1).is_err());
        assert_eq!(validate_status("published").unwrap(), "published");
        assert!(validate_status("open").is_err());
    }

    #[test]
    fn heartbeat_credits_only_real_elapsed_time() {
        // Normal playback: 5s elapsed, position advanced 5s.
        let decision = heartbeat_decision(105, 100, 5, 600);
        assert!(!decision.clamped);
        assert_eq!(decision.accepted_position_seconds, 105);
        assert_eq!(decision.max_watched_seconds, 105);
        // 2x playback stays inside the credited rate.
        let decision = heartbeat_decision(110, 100, 5, 600);
        assert!(!decision.clamped);
        assert_eq!(decision.max_watched_seconds, 110);
        // Seek jump: clamped to frontier + credited + tolerance.
        let decision = heartbeat_decision(500, 100, 5, 600);
        assert!(decision.clamped);
        assert_eq!(decision.allowed_position_seconds, 100 + 12 + 5);
        assert_eq!(decision.accepted_position_seconds, 117);
        assert_eq!(decision.max_watched_seconds, 117);
        // First heartbeat cannot start deep into the lesson.
        let decision = heartbeat_decision(300, 0, 0, 600);
        assert!(decision.clamped);
        assert_eq!(decision.max_watched_seconds, SEEK_TOLERANCE_SECONDS);
        // A long pause grants no skip credit beyond the cap.
        let decision = heartbeat_decision(600, 100, 86_400, 600);
        assert!(decision.clamped);
        assert_eq!(
            decision.allowed_position_seconds,
            100 + MAX_CREDITED_ELAPSED_SECONDS * CREDIT_RATE_NUMERATOR / CREDIT_RATE_DENOMINATOR
                + SEEK_TOLERANCE_SECONDS
        );
    }

    #[test]
    fn heartbeat_frontier_never_decreases_on_rewatch() {
        // Seeking back to rewatch is accepted, frontier stays.
        let decision = heartbeat_decision(40, 300, 5, 600);
        assert!(!decision.clamped);
        assert_eq!(decision.accepted_position_seconds, 40);
        assert_eq!(decision.max_watched_seconds, 300);
        // Reporting past the end clamps to the duration.
        let decision = heartbeat_decision(9_999, 590, 60, 600);
        assert_eq!(decision.accepted_position_seconds, 600);
        assert_eq!(decision.max_watched_seconds, 600);
        // Negative elapsed (clock skew) credits nothing extra.
        let decision = heartbeat_decision(200, 100, -30, 600);
        assert!(decision.clamped);
        assert_eq!(decision.allowed_position_seconds, 105);
    }

    #[test]
    fn completion_and_progress_percents() {
        // 95% rule: 570/600 completes, 569 does not.
        assert!(is_completed(570, 600));
        assert!(!is_completed(569, 600));
        assert!(is_completed(600, 600));
        assert!(!is_completed(0, 0));
        assert_eq!(lesson_progress_percent(300, 600), 50);
        assert_eq!(lesson_progress_percent(900, 600), 100);
        assert_eq!(lesson_progress_percent(10, 0), 0);
        assert_eq!(course_progress_percent(1, 4), 25);
        assert_eq!(course_progress_percent(0, 0), 0);
        assert_eq!(course_progress_percent(5, 4), 100);
    }

    #[test]
    fn sequential_unlock_flags() {
        assert_eq!(unlock_flags(&[]), Vec::<bool>::new());
        assert_eq!(unlock_flags(&[false, false, false]), [true, false, false]);
        assert_eq!(unlock_flags(&[true, false, false]), [true, true, false]);
        assert_eq!(unlock_flags(&[true, true, false]), [true, true, true]);
        // A completed lesson stays unlocked even behind a gap
        // (lesson inserted later), and it opens the next one.
        assert_eq!(unlock_flags(&[false, true, false]), [true, true, true]);
    }
}
