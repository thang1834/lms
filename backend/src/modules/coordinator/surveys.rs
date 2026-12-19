//! HTTP handlers for satisfaction surveys & NPS
//! (phase 5, feature 45, FR-EVAL-02): a center runs a
//! mid-course or end-of-course survey, optionally scoped
//! to one course and/or class, moving `draft` -> `open`
//! -> `closed` with an optional response window. Students
//! and parents answer once with an NPS score 0-10, a star
//! rating 1-5 and an optional comment; the summary
//! aggregates the NPS (`%promoter(9-10) - %detractor(0-6)`),
//! the average rating and the promoter/passive/detractor
//! split.
//!
//! Anonymity (FR-EVAL-02): `respondent_id` is stored only
//! so one account cannot answer twice. It is never
//! returned by any endpoint, never shown next to a
//! comment, and the response audit row carries no actor.
//! Managers see aggregates and bare comment text only.
//!
//! Boundary: this slice stores surveys/responses and
//! reports aggregates only. It sends no reminder through
//! Zalo/email/SMS (the phase-9 notification channel owns
//! delivery), it does not feed teacher pay/reward, and
//! there is no per-teacher question set yet.
//!
//! Assumptions pending the owner's word: parents may
//! respond alongside students (they are the paying
//! customer for child learners), one response per account
//! per survey with no editing after submit, editing only
//! while `draft`, and no reopening after `closed`.
//!
//! RBAC: `surveys:manage` (create/edit/move) and
//! `surveys:read` (list/detail/summary) both go to
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`; `surveys:respond` (list open
//! surveys, submit) goes to `STUDENT` and `PARENT`.
//! Teachers receive nothing: the results are about them.
//! Every handler additionally requires a matrix role plus
//! a center scope, so a custom role holding the permission
//! alone and a platform-level account reach nothing.
//! Every query is scoped to the caller's `center_id`; a
//! survey outside the scope answers `SURVEY_NOT_FOUND`,
//! never leaking existence.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Survey lifecycle states, in order.
const STATUSES: [&str; 3] = ["draft", "open", "closed"];
/// Roles that read and manage surveys center-wide.
const MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may answer an open survey.
const RESPONDENT_ROLES: [&str; 2] = ["STUDENT", "PARENT"];

/// Whether a lifecycle move is allowed: `draft` opens,
/// `open` closes, `closed` is terminal, and staying in
/// place is not a move.
fn transition_allowed(from: &str, to: &str) -> bool {
    matches!((from, to), ("draft", "open") | ("open", "closed"))
}

/// NPS bucket of one score: promoter 9-10, passive 7-8,
/// detractor 0-6. The summary query buckets in SQL; this
/// is the same split stated once for the unit tests.
#[cfg(test)]
fn nps_bucket(score: i64) -> &'static str {
    match score {
        9..=10 => "promoter",
        7..=8 => "passive",
        _ => "detractor",
    }
}

/// Percentage share with one decimal; an empty survey
/// shares 0, never a division by zero.
fn percent(part: i64, total: i64) -> f64 {
    if total <= 0 {
        return 0.0;
    }
    // Integer permille first, so no float cast of counts.
    let permille = (part.saturating_mul(1000) + total / 2) / total;
    f64::from(i32::try_from(permille).unwrap_or(1000)) / 10.0
}

/// NPS = %promoter - %detractor, one decimal, in
/// [-100, 100]; zero responses score 0.
fn nps_score(promoters: i64, detractors: i64, total: i64) -> f64 {
    if total <= 0 {
        return 0.0;
    }
    // Tenths of a point via integer permille of the gap.
    let gap = promoters - detractors;
    let permille =
        (gap.saturating_mul(1000) + if gap >= 0 { total / 2 } else { -total / 2 }) / total;
    f64::from(i32::try_from(permille).unwrap_or(0)) / 10.0
}

/// Average star rating with two decimals; zero responses
/// average 0.
fn average_rating(rating_sum: i64, total: i64) -> f64 {
    if total <= 0 {
        return 0.0;
    }
    let hundredths = (rating_sum.saturating_mul(100) + total / 2) / total;
    f64::from(i32::try_from(hundredths).unwrap_or(0)) / 100.0
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create one survey; it starts as a `draft`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateSurveyRequest {
    pub title: String,
    pub description: Option<String>,
    /// Optional course scope (same center).
    pub course_id: Option<String>,
    /// Optional class scope (same center); alone it
    /// derives the course, with `courseId` the class must
    /// belong to that course.
    pub class_id: Option<String>,
    /// Optional response window start, ISO-8601 with offset.
    pub opens_at: Option<String>,
    /// Optional response window end, ISO-8601 with offset,
    /// after `opensAt` when both are sent.
    pub closes_at: Option<String>,
}

/// Edit one draft survey (full replacement of the editable
/// fields; the lifecycle moves through the status
/// endpoint).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSurveyRequest {
    pub title: String,
    pub description: Option<String>,
    pub course_id: Option<String>,
    pub class_id: Option<String>,
    pub opens_at: Option<String>,
    pub closes_at: Option<String>,
}

/// Move one survey through `draft` -> `open` -> `closed`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSurveyStatusRequest {
    /// One of `draft`, `open`, `closed`.
    pub status: String,
}

/// Submit one anonymous response to an open survey.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubmitSurveyResponseRequest {
    /// NPS score, integer 0-10.
    pub nps_score: i64,
    /// Star rating, integer 1-5.
    pub rating: i64,
    pub comment: Option<String>,
}

/// One survey. Never carries any respondent identity.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Survey {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub course_id: Option<String>,
    pub course_name: Option<String>,
    pub class_id: Option<String>,
    pub class_name: Option<String>,
    pub status: String,
    pub opens_at: Option<String>,
    pub closes_at: Option<String>,
    /// Live responses received so far.
    pub response_count: i64,
    /// True when the caller already answered this survey.
    pub has_responded: bool,
    pub status_changed_at: String,
    pub created_at: String,
    pub updated_at: String,
}

/// The caller's own submitted response, echoed back once;
/// no respondent identity is ever returned.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SurveyResponse {
    pub id: String,
    pub survey_id: String,
    pub nps_score: i64,
    pub rating: i64,
    pub comment: Option<String>,
    pub created_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListSurveysQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub course_id: Option<String>,
    pub class_id: Option<String>,
}

/// One star-rating bucket of the summary.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SurveyRatingCount {
    pub rating: i64,
    pub count: i64,
}

/// Aggregated result of one survey; anonymous by
/// construction (counts, averages, bare comments).
#[derive(Serialize, ToSchema, Clone, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SurveySummary {
    pub survey_id: String,
    pub status: String,
    pub response_count: i64,
    /// %promoter(9-10) - %detractor(0-6), one decimal.
    pub nps_score: f64,
    /// Mean star rating, two decimals.
    pub average_rating: f64,
    pub promoters: i64,
    pub passives: i64,
    pub detractors: i64,
    pub promoter_percent: f64,
    pub passive_percent: f64,
    pub detractor_percent: f64,
    /// Zero-filled counts for stars 1-5.
    pub by_rating: Vec<SurveyRatingCount>,
    pub comment_count: i64,
    /// Latest anonymous comments, newest first, at most 50.
    pub comments: Vec<String>,
    pub generated_at: String,
}

// ---------------------------------------------------------------------
// Validation (pure, unit-tested without a database)
// ---------------------------------------------------------------------

fn validate_choice(
    message: &'static str,
    raw: Option<String>,
    allowed: &[&str],
    default: &str,
) -> Result<String, ApiError> {
    let Some(value) = raw else {
        return Ok(default.to_string());
    };
    let value = value.trim();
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
    raw: Option<String>,
    max_chars: usize,
) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.trim().to_string();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > max_chars {
        return Err(ApiError::validation(message));
    }
    Ok(Some(value))
}

/// ISO-8601 timestamp with an explicit offset
/// (`YYYY-MM-DDTHH:MM[:SS](Z|±HH:MM)`), shape-checked here
/// so a malformed value is a validation error, never a
/// database cast failure.
fn validate_timestamp(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    let invalid = || ApiError::validation(message);
    let bytes = value.as_bytes();
    // Shortest accepted form: 2026-12-19T08:00Z (17 chars).
    if bytes.len() < 17
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
    {
        return Err(invalid());
    }
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    if !digits(0..4) || !digits(5..7) || !digits(8..10) || !digits(11..13) || !digits(14..16) {
        return Err(invalid());
    }
    let month: u32 = value[5..7].parse().unwrap_or(0);
    let day: u32 = value[8..10].parse().unwrap_or(0);
    let hour: u32 = value[11..13].parse().unwrap_or(99);
    let minute: u32 = value[14..16].parse().unwrap_or(99);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return Err(invalid());
    }
    let rest = &value[16..];
    let offset_ok = |offset: &str| {
        offset == "Z"
            || (offset.len() == 6
                && (offset.starts_with('+') || offset.starts_with('-'))
                && offset.as_bytes()[3] == b':'
                && offset[1..3].bytes().all(|b| b.is_ascii_digit())
                && offset[4..6].bytes().all(|b| b.is_ascii_digit()))
    };
    let shape_ok = offset_ok(rest)
        || (rest.len() > 3
            && rest.starts_with(':')
            && rest[1..3].bytes().all(|b| b.is_ascii_digit())
            && offset_ok(&rest[3..]));
    if shape_ok {
        Ok(value.to_string())
    } else {
        Err(invalid())
    }
}

fn validate_uuid(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

fn validate_optional_uuid(
    message: &'static str,
    raw: Option<String>,
) -> Result<Option<String>, ApiError> {
    match raw {
        Some(value) if !value.trim().is_empty() => Ok(Some(validate_uuid(message, &value)?)),
        _ => Ok(None),
    }
}

struct ValidatedSurvey {
    title: String,
    description: Option<String>,
    course_id: Option<String>,
    class_id: Option<String>,
    opens_at: Option<String>,
    closes_at: Option<String>,
}

fn validate_survey(
    title: &str,
    description: Option<String>,
    course_id: Option<String>,
    class_id: Option<String>,
    opens_at: Option<&str>,
    closes_at: Option<&str>,
) -> Result<ValidatedSurvey, ApiError> {
    Ok(ValidatedSurvey {
        title: validate_required_text("title must be 1-200 characters.", title, 200)?,
        description: validate_optional_text(
            "description must be at most 2000 characters.",
            description,
            2000,
        )?,
        course_id: validate_optional_uuid("courseId must be a course id.", course_id)?,
        class_id: validate_optional_uuid("classId must be a class id.", class_id)?,
        opens_at: opens_at
            .map(|value| {
                validate_timestamp(
                    "opensAt must be an ISO-8601 timestamp with an explicit offset.",
                    value,
                )
            })
            .transpose()?,
        closes_at: closes_at
            .map(|value| {
                validate_timestamp(
                    "closesAt must be an ISO-8601 timestamp with an explicit offset.",
                    value,
                )
            })
            .transpose()?,
    })
}

fn validate_create(request: CreateSurveyRequest) -> Result<ValidatedSurvey, ApiError> {
    validate_survey(
        &request.title,
        request.description,
        request.course_id,
        request.class_id,
        request.opens_at.as_deref(),
        request.closes_at.as_deref(),
    )
}

fn validate_update(request: UpdateSurveyRequest) -> Result<ValidatedSurvey, ApiError> {
    validate_survey(
        &request.title,
        request.description,
        request.course_id,
        request.class_id,
        request.opens_at.as_deref(),
        request.closes_at.as_deref(),
    )
}

struct ValidatedResponse {
    nps_score: i64,
    rating: i64,
    comment: Option<String>,
}

fn validate_response(request: SubmitSurveyResponseRequest) -> Result<ValidatedResponse, ApiError> {
    if !(0..=10).contains(&request.nps_score) {
        return Err(ApiError::validation("npsScore must be between 0 and 10."));
    }
    if !(1..=5).contains(&request.rating) {
        return Err(ApiError::validation("rating must be between 1 and 5."));
    }
    Ok(ValidatedResponse {
        nps_score: request.nps_score,
        rating: request.rating,
        comment: validate_optional_text(
            "comment must be at most 2000 characters.",
            request.comment,
            2000,
        )?,
    })
}

/// Builds the summary from raw aggregates, zero-filling
/// every star bucket 1-5.
#[expect(
    clippy::too_many_arguments,
    reason = "one argument per raw aggregate the summary query returns"
)]
fn summarize(
    survey_id: String,
    status: String,
    response_count: i64,
    rating_sum: i64,
    promoters: i64,
    passives: i64,
    detractors: i64,
    by_rating: &[(i64, i64)],
    comment_count: i64,
    comments: Vec<String>,
    generated_at: String,
) -> SurveySummary {
    SurveySummary {
        survey_id,
        status,
        response_count,
        nps_score: nps_score(promoters, detractors, response_count),
        average_rating: average_rating(rating_sum, response_count),
        promoters,
        passives,
        detractors,
        promoter_percent: percent(promoters, response_count),
        passive_percent: percent(passives, response_count),
        detractor_percent: percent(detractors, response_count),
        by_rating: (1..=5)
            .map(|rating| SurveyRatingCount {
                rating,
                count: by_rating
                    .iter()
                    .find(|(star, _)| *star == rating)
                    .map_or(0, |(_, count)| *count),
            })
            .collect(),
        comment_count,
        comments,
        generated_at,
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

fn survey_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SURVEY_NOT_FOUND",
        "Survey not found.",
    )
}

fn invalid_transition(message: &'static str) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "INVALID_STATE_TRANSITION",
        message,
    )
}

fn response_duplicate() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "SURVEY_RESPONSE_DUPLICATE",
        "You have already answered this survey.",
    )
}

/// Maps the one-response partial-unique-index race to the
/// same 409 the pre-check returns.
fn map_response_write_error(error: sqlx::Error) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => response_duplicate(),
        other => ApiError::from(other),
    }
}

struct Caller {
    authorized: Authorized,
    center_id: String,
    is_manager: bool,
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing.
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
    let is_manager = roles
        .iter()
        .any(|role| MANAGER_ROLES.contains(&role.as_str()));
    Ok(Caller {
        authorized,
        center_id,
        is_manager,
    })
}

/// Audit row inside the caller's transaction, so a survey
/// change and its audit entry commit or roll back
/// together. A submitted response passes no actor, so the
/// audit trail cannot de-anonymise the respondent.
async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: Option<&str>,
    action: &str,
    entity_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, $3, 'survey', $4)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(entity_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Course/class scope, when given, must be live catalog
/// entries of the same center; a class alone derives its
/// course, and a class with a course must belong to it.
/// Returns the effective course id.
async fn require_scope(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    survey: &ValidatedSurvey,
) -> Result<Option<String>, ApiError> {
    if let Some(course_id) = &survey.course_id {
        let ok = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM courses \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL)",
        )
        .bind(course_id)
        .bind(center_id)
        .fetch_one(&mut **tx)
        .await?;
        if !ok {
            return Err(ApiError::validation(
                "courseId must be a course of this center.",
            ));
        }
    }
    let Some(class_id) = &survey.class_id else {
        return Ok(survey.course_id.clone());
    };
    let class_course_id = sqlx::query_scalar::<_, String>(
        "SELECT course_id::text FROM classes \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(class_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(class_course_id) = class_course_id else {
        return Err(ApiError::validation(
            "classId must be a class of this center.",
        ));
    };
    if let Some(course_id) = &survey.course_id {
        if course_id != &class_course_id {
            return Err(ApiError::validation(
                "classId must belong to the given courseId.",
            ));
        }
    }
    Ok(Some(class_course_id))
}

/// The response window, when both ends are set, must end
/// after it starts (offsets make a text compare useless,
/// so the database compares the instants).
async fn require_window(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    survey: &ValidatedSurvey,
) -> Result<(), ApiError> {
    let (Some(opens_at), Some(closes_at)) = (&survey.opens_at, &survey.closes_at) else {
        return Ok(());
    };
    let ok = sqlx::query_scalar::<_, bool>("SELECT $2::timestamptz > $1::timestamptz")
        .bind(opens_at)
        .bind(closes_at)
        .fetch_one(&mut **tx)
        .await?;
    if ok {
        Ok(())
    } else {
        Err(ApiError::validation("closesAt must be after opensAt."))
    }
}

const SURVEY_SELECT: &str = "SELECT s.id::text AS id, s.title, s.description, \
    s.course_id::text AS course_id, c.name AS course_name, \
    s.class_id::text AS class_id, cl.name AS class_name, \
    s.status, s.opens_at::text AS opens_at, \
    s.closes_at::text AS closes_at, \
    (SELECT count(*) FROM survey_responses r \
      WHERE r.survey_id = s.id AND r.deleted_at IS NULL) \
        AS response_count, \
    EXISTS (SELECT 1 FROM survey_responses r \
      WHERE r.survey_id = s.id AND r.deleted_at IS NULL \
        AND r.respondent_id = $CALLER::uuid) AS has_responded, \
    s.status_changed_at::text AS status_changed_at, \
    s.created_at::text AS created_at, \
    s.updated_at::text AS updated_at \
    FROM surveys s \
    LEFT JOIN courses c ON c.id = s.course_id \
    LEFT JOIN classes cl ON cl.id = s.class_id";

/// Maps one database row; manual because sqlx is built
/// without the derive feature and the column count
/// exceeds tuple `FromRow`.
fn survey_from_row(row: &sqlx::postgres::PgRow) -> Result<Survey, ApiError> {
    use sqlx::Row;
    Ok(Survey {
        id: row.try_get("id")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        course_id: row.try_get("course_id")?,
        course_name: row.try_get("course_name")?,
        class_id: row.try_get("class_id")?,
        class_name: row.try_get("class_name")?,
        status: row.try_get("status")?,
        opens_at: row.try_get("opens_at")?,
        closes_at: row.try_get("closes_at")?,
        response_count: row.try_get("response_count")?,
        has_responded: row.try_get("has_responded")?,
        status_changed_at: row.try_get("status_changed_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_survey(
    pool: &sqlx::PgPool,
    center_id: &str,
    caller_user_id: &str,
    survey_id: &str,
) -> Result<Survey, ApiError> {
    let select = SURVEY_SELECT.replace("$CALLER", "$3");
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{select} WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
         AND s.deleted_at IS NULL"
    )))
    .bind(survey_id)
    .bind(center_id)
    .bind(caller_user_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => survey_from_row(&row),
        None => Err(survey_not_found()),
    }
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/coordinator/surveys` — creates one draft
/// satisfaction survey.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/surveys",
    tag = "coordinator",
    description = "Create one satisfaction survey of the caller's center (feature 45, FR-EVAL-02): title 1-200 characters, optional description up to 2000, optional courseId/classId scope of the same center (class alone derives its course; both together require the class to belong to the course), optional opensAt/closesAt ISO-8601 window with offset (closesAt after opensAt). The survey starts draft; open it through the status endpoint. No reminder is sent in this slice. Requires permission surveys:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = CreateSurveyRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created draft survey", body = Envelope<Survey>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_survey(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateSurveyRequest>,
) -> Result<(StatusCode, Json<Envelope<Survey>>), ApiError> {
    let caller = authorize(&state, &headers, "surveys:manage", &MANAGER_ROLES).await?;
    let survey = validate_create(request)?;

    let mut tx = state.pool.begin().await?;
    let course_id = require_scope(&mut tx, &caller.center_id, &survey).await?;
    require_window(&mut tx, &survey).await?;
    let survey_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO surveys \
             (center_id, title, description, course_id, class_id, \
              opens_at, closes_at, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4::uuid, $5::uuid, \
              $6::timestamptz, $7::timestamptz, $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&survey.title)
    .bind(survey.description.as_deref())
    .bind(course_id.as_deref())
    .bind(survey.class_id.as_deref())
    .bind(survey.opens_at.as_deref())
    .bind(survey.closes_at.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        Some(caller.authorized.user_id()),
        "coordinator.survey_created",
        &survey_id,
    )
    .await?;
    tx.commit().await?;

    let created = fetch_survey(
        &state.pool,
        &caller.center_id,
        caller.authorized.user_id(),
        &survey_id,
    )
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/coordinator/surveys` — surveys of the
/// center; managers see every state, respondents only the
/// open ones they can still answer.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/surveys",
    tag = "coordinator",
    description = "List satisfaction surveys of the caller's center only (feature 45), newest first, paginated (page/perPage, default 20, max 100), optionally filtered by status, courseId and classId, each row carrying responseCount and hasResponded for the caller. Managers (surveys:read, SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR) see every state; respondents (surveys:respond, STUDENT/PARENT) see open surveys inside their response window only, whatever status filter they send. No respondent identity is ever returned.",
    params(ListSurveysQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of surveys with meta", body = Envelope<Vec<Survey>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_surveys(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListSurveysQuery>,
) -> Result<Json<Envelope<Vec<Survey>>>, ApiError> {
    // Managers first; a permission denial falls through to
    // the respondent gate, any other failure (401, locked
    // account) is final.
    let caller = match authorize(&state, &headers, "surveys:read", &MANAGER_ROLES).await {
        Ok(caller) => caller,
        Err(error) if error.code == "PERMISSION_DENIED" => {
            authorize(&state, &headers, "surveys:respond", &RESPONDENT_ROLES).await?
        }
        Err(error) => return Err(error),
    };
    let status = query
        .status
        .map(|value| {
            validate_choice(
                "status must be one of draft, open, closed.",
                Some(value),
                &STATUSES,
                "draft",
            )
        })
        .transpose()?;
    let course_id = query
        .course_id
        .as_deref()
        .map(|value| validate_uuid("courseId must be a course id.", value))
        .transpose()?;
    let class_id = query
        .class_id
        .as_deref()
        .map(|value| validate_uuid("classId must be a class id.", value))
        .transpose()?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    // Respondents only ever see answerable surveys.
    let respondent_only = !caller.is_manager;

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM surveys s \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND ($2::text IS NULL OR s.status = $2) \
           AND ($3::uuid IS NULL OR s.course_id = $3::uuid) \
           AND ($4::uuid IS NULL OR s.class_id = $4::uuid) \
           AND (NOT $5 OR (s.status = 'open' \
                AND (s.opens_at IS NULL OR s.opens_at <= now()) \
                AND (s.closes_at IS NULL OR s.closes_at > now())))",
    )
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(course_id.as_deref())
    .bind(class_id.as_deref())
    .bind(respondent_only)
    .fetch_one(&state.pool)
    .await?;
    let select = SURVEY_SELECT.replace("$CALLER", "$6");
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{select} WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND ($2::text IS NULL OR s.status = $2) \
           AND ($3::uuid IS NULL OR s.course_id = $3::uuid) \
           AND ($4::uuid IS NULL OR s.class_id = $4::uuid) \
           AND (NOT $5 OR (s.status = 'open' \
                AND (s.opens_at IS NULL OR s.opens_at <= now()) \
                AND (s.closes_at IS NULL OR s.closes_at > now()))) \
         ORDER BY s.created_at DESC \
         LIMIT $7 OFFSET $8"
    )))
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(course_id.as_deref())
    .bind(class_id.as_deref())
    .bind(respondent_only)
    .bind(caller.authorized.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.iter()
            .map(survey_from_row)
            .collect::<Result<Vec<_>, _>>()?,
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/coordinator/surveys/{id}` — one survey.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/surveys/{id}",
    tag = "coordinator",
    description = "One satisfaction survey of the caller's center (feature 45) with responseCount and hasResponded for the caller. A missing or other-center survey answers SURVEY_NOT_FOUND. Requires permission surveys:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "Survey id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The survey", body = Envelope<Survey>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_survey(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(survey_id): Path<String>,
) -> Result<Json<Envelope<Survey>>, ApiError> {
    let caller = authorize(&state, &headers, "surveys:read", &MANAGER_ROLES).await?;
    let survey_id =
        validate_uuid("id must be a survey id.", &survey_id).map_err(|_| survey_not_found())?;
    let survey = fetch_survey(
        &state.pool,
        &caller.center_id,
        caller.authorized.user_id(),
        &survey_id,
    )
    .await?;
    Ok(Envelope::ok(survey))
}

/// `PUT /api/v1/coordinator/surveys/{id}` — edits one
/// draft survey.
#[utoipa::path(
    put,
    path = "/api/v1/coordinator/surveys/{id}",
    tag = "coordinator",
    description = "Edit one draft satisfaction survey of the caller's center (feature 45, full replacement of title, description, courseId/classId scope and opensAt/closesAt window; the lifecycle moves through the status endpoint). An open or closed survey answers INVALID_STATE_TRANSITION, a missing or other-center survey SURVEY_NOT_FOUND. Requires permission surveys:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "Survey id")),
    request_body = UpdateSurveyRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The survey after the edit", body = Envelope<Survey>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_survey(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(survey_id): Path<String>,
    Json(request): Json<UpdateSurveyRequest>,
) -> Result<Json<Envelope<Survey>>, ApiError> {
    let caller = authorize(&state, &headers, "surveys:manage", &MANAGER_ROLES).await?;
    let survey_id =
        validate_uuid("id must be a survey id.", &survey_id).map_err(|_| survey_not_found())?;
    let survey = validate_update(request)?;

    let mut tx = state.pool.begin().await?;
    let current_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM surveys \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&survey_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(current_status) = current_status else {
        return Err(survey_not_found());
    };
    if current_status != "draft" {
        return Err(invalid_transition("Only a draft survey can be edited."));
    }
    let course_id = require_scope(&mut tx, &caller.center_id, &survey).await?;
    require_window(&mut tx, &survey).await?;
    sqlx::query(
        "UPDATE surveys SET title = $3, description = $4, \
             course_id = $5::uuid, class_id = $6::uuid, \
             opens_at = $7::timestamptz, closes_at = $8::timestamptz, \
             updated_at = now(), updated_by = $9::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&survey_id)
    .bind(&caller.center_id)
    .bind(&survey.title)
    .bind(survey.description.as_deref())
    .bind(course_id.as_deref())
    .bind(survey.class_id.as_deref())
    .bind(survey.opens_at.as_deref())
    .bind(survey.closes_at.as_deref())
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        Some(caller.authorized.user_id()),
        "coordinator.survey_updated",
        &survey_id,
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_survey(
        &state.pool,
        &caller.center_id,
        caller.authorized.user_id(),
        &survey_id,
    )
    .await?;
    Ok(Envelope::ok(updated))
}

/// `POST /api/v1/coordinator/surveys/{id}/status` — moves
/// one survey `draft` -> `open` -> `closed`.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/surveys/{id}/status",
    tag = "coordinator",
    description = "Move one satisfaction survey through its lifecycle (feature 45): draft to open, open to closed, closed is terminal and there is no reopening; anything else answers INVALID_STATE_TRANSITION. A missing or other-center survey answers SURVEY_NOT_FOUND. Requires permission surveys:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "Survey id")),
    request_body = UpdateSurveyStatusRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The survey after the lifecycle move", body = Envelope<Survey>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_survey_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(survey_id): Path<String>,
    Json(request): Json<UpdateSurveyStatusRequest>,
) -> Result<Json<Envelope<Survey>>, ApiError> {
    let caller = authorize(&state, &headers, "surveys:manage", &MANAGER_ROLES).await?;
    let survey_id =
        validate_uuid("id must be a survey id.", &survey_id).map_err(|_| survey_not_found())?;
    let next_status = validate_choice(
        "status must be one of draft, open, closed.",
        Some(request.status),
        &STATUSES,
        "draft",
    )?;

    let mut tx = state.pool.begin().await?;
    let current_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM surveys \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&survey_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(current_status) = current_status else {
        return Err(survey_not_found());
    };
    if !transition_allowed(&current_status, &next_status) {
        return Err(invalid_transition(
            "This survey lifecycle move is not allowed.",
        ));
    }
    sqlx::query(
        "UPDATE surveys SET status = $3, status_changed_at = now(), \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&survey_id)
    .bind(&caller.center_id)
    .bind(&next_status)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        Some(caller.authorized.user_id()),
        "coordinator.survey_status_changed",
        &survey_id,
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_survey(
        &state.pool,
        &caller.center_id,
        caller.authorized.user_id(),
        &survey_id,
    )
    .await?;
    Ok(Envelope::ok(updated))
}

/// `POST /api/v1/coordinator/surveys/{id}/responses` —
/// submits the caller's one anonymous response.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/surveys/{id}/responses",
    tag = "coordinator",
    description = "Submit one anonymous response to an open satisfaction survey of the caller's center (feature 45, FR-EVAL-02): npsScore integer 0-10, rating integer 1-5, optional comment up to 2000 characters. The survey must be open and inside its opensAt/closesAt window, otherwise INVALID_STATE_TRANSITION; a second response from the same account answers 409 SURVEY_RESPONSE_DUPLICATE and cannot be edited; a missing or other-center survey answers SURVEY_NOT_FOUND. The respondent identity is stored only for that dedupe and is never returned. Requires permission surveys:respond (STUDENT/PARENT).",
    params(("id" = String, Path, description = "Survey id")),
    request_body = SubmitSurveyResponseRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "The submitted response, without respondent identity", body = Envelope<SurveyResponse>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn submit_survey_response(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(survey_id): Path<String>,
    Json(request): Json<SubmitSurveyResponseRequest>,
) -> Result<(StatusCode, Json<Envelope<SurveyResponse>>), ApiError> {
    let caller = authorize(&state, &headers, "surveys:respond", &RESPONDENT_ROLES).await?;
    let survey_id =
        validate_uuid("id must be a survey id.", &survey_id).map_err(|_| survey_not_found())?;
    let response = validate_response(request)?;

    let mut tx = state.pool.begin().await?;
    // Lock the survey row so a close racing this submit
    // cannot accept a response into a closed survey.
    let answerable = sqlx::query_scalar::<_, bool>(
        "SELECT status = 'open' \
            AND (opens_at IS NULL OR opens_at <= now()) \
            AND (closes_at IS NULL OR closes_at > now()) \
         FROM surveys \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&survey_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(answerable) = answerable else {
        return Err(survey_not_found());
    };
    if !answerable {
        return Err(invalid_transition("This survey is not open for responses."));
    }
    let already = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM survey_responses \
         WHERE survey_id = $1::uuid AND respondent_id = $2::uuid \
           AND deleted_at IS NULL)",
    )
    .bind(&survey_id)
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await?;
    if already {
        return Err(response_duplicate());
    }
    let (response_id, created_at) = sqlx::query_as::<_, (String, String)>(
        "INSERT INTO survey_responses \
             (survey_id, center_id, respondent_id, nps_score, rating, comment) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6) \
         RETURNING id::text, created_at::text",
    )
    .bind(&survey_id)
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(response.nps_score)
    .bind(response.rating)
    .bind(response.comment.as_deref())
    .fetch_one(&mut *tx)
    .await
    .map_err(map_response_write_error)?;
    // No actor on purpose: the audit trail must not
    // de-anonymise the respondent.
    audit_tx(
        &mut tx,
        &caller.center_id,
        None,
        "coordinator.survey_response_submitted",
        &survey_id,
    )
    .await?;
    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Envelope::ok(SurveyResponse {
            id: response_id,
            survey_id,
            nps_score: response.nps_score,
            rating: response.rating,
            comment: response.comment,
            created_at,
        }),
    ))
}

/// `GET /api/v1/coordinator/surveys/{id}/summary` — NPS
/// and satisfaction aggregates of one survey.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/surveys/{id}/summary",
    tag = "coordinator",
    description = "Aggregated result of one satisfaction survey of the caller's center (feature 45): responseCount, npsScore (%promoter 9-10 minus %detractor 0-6, one decimal), averageRating (two decimals), promoter/passive/detractor counts and percents, zero-filled counts per star 1-5, commentCount and the latest 50 anonymous comments newest first. No respondent identity is ever returned. A missing or other-center survey answers SURVEY_NOT_FOUND. Requires permission surveys:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "Survey id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The survey NPS summary", body = Envelope<SurveySummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn survey_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(survey_id): Path<String>,
) -> Result<Json<Envelope<SurveySummary>>, ApiError> {
    let caller = authorize(&state, &headers, "surveys:read", &MANAGER_ROLES).await?;
    let survey_id =
        validate_uuid("id must be a survey id.", &survey_id).map_err(|_| survey_not_found())?;
    let survey = fetch_survey(
        &state.pool,
        &caller.center_id,
        caller.authorized.user_id(),
        &survey_id,
    )
    .await?;

    let (response_count, rating_sum, promoters, passives, detractors, comment_count) =
        sqlx::query_as::<_, (i64, i64, i64, i64, i64, i64)>(
            "SELECT count(*), \
               COALESCE(sum(rating), 0)::bigint, \
               count(*) FILTER (WHERE nps_score >= 9), \
               count(*) FILTER (WHERE nps_score BETWEEN 7 AND 8), \
               count(*) FILTER (WHERE nps_score <= 6), \
               count(*) FILTER (WHERE comment IS NOT NULL) \
             FROM survey_responses \
             WHERE survey_id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL",
        )
        .bind(&survey_id)
        .bind(&caller.center_id)
        .fetch_one(&state.pool)
        .await?;
    let by_rating = sqlx::query_as::<_, (i64, i64)>(
        "SELECT rating::bigint, count(*) FROM survey_responses \
         WHERE survey_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         GROUP BY rating",
    )
    .bind(&survey_id)
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?;
    let comments = sqlx::query_scalar::<_, String>(
        "SELECT comment FROM survey_responses \
         WHERE survey_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL AND comment IS NOT NULL \
         ORDER BY created_at DESC LIMIT 50",
    )
    .bind(&survey_id)
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?;
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(summarize(
        survey.id,
        survey.status,
        response_count,
        rating_sum,
        promoters,
        passives,
        detractors,
        &by_rating,
        comment_count,
        comments,
        generated_at,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_request() -> CreateSurveyRequest {
        CreateSurveyRequest {
            title: "Khảo sát cuối khóa".to_string(),
            description: None,
            course_id: None,
            class_id: None,
            opens_at: None,
            closes_at: None,
        }
    }

    #[test]
    fn create_validation_trims_and_accepts_scope_and_window() {
        let mut request = create_request();
        request.title = "  Khảo sát giữa kỳ  ".to_string();
        request.course_id = Some("11111111-1111-4111-8111-111111111111".to_string());
        request.opens_at = Some("2026-12-20T08:00:00+07:00".to_string());
        request.closes_at = Some("2026-12-27T08:00Z".to_string());
        let validated = validate_create(request).expect("valid survey");
        assert_eq!(validated.title, "Khảo sát giữa kỳ");
        assert!(validated.course_id.is_some());
        assert!(validated.opens_at.is_some());
    }

    #[test]
    fn create_validation_rejects_bad_input() {
        let mut empty_title = create_request();
        empty_title.title = "   ".to_string();
        assert!(validate_create(empty_title).is_err());

        let mut long_title = create_request();
        long_title.title = "a".repeat(201);
        assert!(validate_create(long_title).is_err());

        let mut bad_course = create_request();
        bad_course.course_id = Some("not-a-uuid".to_string());
        assert!(validate_create(bad_course).is_err());

        let mut bad_window = create_request();
        bad_window.opens_at = Some("20/12/2026".to_string());
        assert!(validate_create(bad_window).is_err());

        let mut no_offset = create_request();
        no_offset.closes_at = Some("2026-12-27T08:00:00".to_string());
        assert!(validate_create(no_offset).is_err());
    }

    #[test]
    fn response_validation_enforces_score_ranges() {
        let ok = SubmitSurveyResponseRequest {
            nps_score: 10,
            rating: 5,
            comment: Some("  Rất hài lòng  ".to_string()),
        };
        let validated = validate_response(ok).expect("valid response");
        assert_eq!(validated.comment.as_deref(), Some("Rất hài lòng"));

        for (nps_score, rating) in [(-1, 5), (11, 5), (9, 0), (9, 6)] {
            let bad = SubmitSurveyResponseRequest {
                nps_score,
                rating,
                comment: None,
            };
            assert!(validate_response(bad).is_err(), "{nps_score}/{rating}");
        }

        let blank_comment = SubmitSurveyResponseRequest {
            nps_score: 0,
            rating: 1,
            comment: Some("   ".to_string()),
        };
        let validated = validate_response(blank_comment).expect("valid response");
        assert_eq!(validated.comment, None);
    }

    #[test]
    fn lifecycle_only_moves_forward() {
        assert!(transition_allowed("draft", "open"));
        assert!(transition_allowed("open", "closed"));
        assert!(!transition_allowed("draft", "closed"));
        assert!(!transition_allowed("open", "draft"));
        assert!(!transition_allowed("closed", "open"));
        assert!(!transition_allowed("open", "open"));
    }

    #[test]
    fn nps_buckets_follow_the_standard_split() {
        assert_eq!(nps_bucket(10), "promoter");
        assert_eq!(nps_bucket(9), "promoter");
        assert_eq!(nps_bucket(8), "passive");
        assert_eq!(nps_bucket(7), "passive");
        assert_eq!(nps_bucket(6), "detractor");
        assert_eq!(nps_bucket(0), "detractor");
    }

    #[test]
    fn nps_and_average_math() {
        // 6 promoters, 2 passives, 2 detractors of 10.
        assert!((nps_score(6, 2, 10) - 40.0).abs() < f64::EPSILON);
        assert!((percent(6, 10) - 60.0).abs() < f64::EPSILON);
        // All detractors floor at -100, all promoters cap 100.
        assert!((nps_score(0, 5, 5) + 100.0).abs() < f64::EPSILON);
        assert!((nps_score(5, 0, 5) - 100.0).abs() < f64::EPSILON);
        // One decimal: 1 promoter of 3, no detractor.
        assert!((nps_score(1, 0, 3) - 33.3).abs() < f64::EPSILON);
        assert!((nps_score(0, 1, 3) + 33.3).abs() < f64::EPSILON);
        // Empty survey never divides by zero.
        assert!((nps_score(0, 0, 0)).abs() < f64::EPSILON);
        assert!((percent(0, 0)).abs() < f64::EPSILON);
        assert!((average_rating(0, 0)).abs() < f64::EPSILON);
        // Ratings 5+4+4 = 13 over 3 responses.
        assert!((average_rating(13, 3) - 4.33).abs() < f64::EPSILON);
    }

    #[test]
    fn summary_zero_fills_rating_buckets() {
        let summary = summarize(
            "survey-1".to_string(),
            "closed".to_string(),
            3,
            13,
            2,
            1,
            0,
            &[(5, 1), (4, 2)],
            1,
            vec!["Tốt".to_string()],
            "2026-12-19T00:00:00Z".to_string(),
        );
        assert_eq!(summary.by_rating.len(), 5);
        assert_eq!(summary.by_rating[0].count, 0);
        assert_eq!(summary.by_rating[3].count, 2);
        assert_eq!(summary.by_rating[4].count, 1);
        assert!((summary.nps_score - 66.7).abs() < f64::EPSILON);
        assert!((summary.average_rating - 4.33).abs() < f64::EPSILON);
    }
}
