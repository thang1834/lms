//! HTTP handlers for subjects and courses (phase 2 master data,
//! issue #5).
//!
//! Tenant isolation mirrors campuses/rooms: the caller's `center_id`
//! scopes every read and write, another center's record (or a
//! soft-deleted one) answers the same `SUBJECT_NOT_FOUND` /
//! `COURSE_NOT_FOUND` as a missing record, and platform-level accounts
//! are refused. RBAC matrix section 3.2 adds visibility narrowing on
//! top of the permission grant: EXAMINER/STUDENT/PARENT only see
//! active subjects and published courses, while staff roles see the
//! whole catalog including drafts. Publishing a course needs the
//! separate `courses:publish` permission. Deletes are soft; a subject
//! that still has live courses cannot be deleted
//! (`SUBJECT_HAS_COURSES`).

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

const SUBJECT_STATUSES: [&str; 2] = ["active", "inactive"];
const COURSE_STATUSES: [&str; 3] = ["draft", "published", "archived"];
const TARGET_AUDIENCES: [&str; 4] = ["children", "students", "working_learners", "all"];
/// Roles that see the whole catalog, drafts included. EXAMINER,
/// STUDENT and PARENT are narrowed to active/published rows.
const STAFF_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
];

/// Deserializes a field that may be absent, explicitly `null`, or a
/// value, so partial updates can clear a nullable column.
#[expect(
    clippy::option_option,
    reason = "tri-state PATCH field: absent vs explicit null vs value"
)]
fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListSubjectsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub search: Option<String>,
    /// `active` or `inactive` (staff only; others always see active).
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCoursesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub search: Option<String>,
    /// `draft`, `published` or `archived` (staff only).
    pub status: Option<String>,
    pub subject_id: Option<String>,
    /// `children`, `students`, `working_learners` or `all`.
    pub target_audience: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateSubjectRequest {
    /// Short catalog code, unique among live subjects of the center;
    /// normalized to uppercase. Immutable after creation.
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    /// `active` (default) or `inactive`.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSubjectRequest {
    pub name: Option<String>,
    /// Explicit `null` clears the description.
    #[serde(default, deserialize_with = "double_option")]
    pub description: Option<Option<String>>,
    pub status: Option<String>,
}

#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Subject {
    pub id: String,
    pub center_id: String,
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    pub status: String,
    /// Live courses in this subject; deletion is refused while positive.
    pub course_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

type SubjectRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    String,
    i64,
    String,
    String,
);

const SUBJECT_SELECT: &str = "SELECT s.id::text, s.center_id::text, s.code, s.name, \
    s.description, s.status, \
    (SELECT count(*) FROM courses c \
     WHERE c.subject_id = s.id AND c.deleted_at IS NULL), \
    s.created_at::text, s.updated_at::text \
    FROM subjects s";

fn to_subject(row: SubjectRow) -> Subject {
    Subject {
        id: row.0,
        center_id: row.1,
        code: row.2,
        name: row.3,
        description: row.4,
        status: row.5,
        course_count: row.6,
        created_at: row.7,
        updated_at: row.8,
    }
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateCourseRequest {
    pub subject_id: String,
    /// Short catalog code, unique among live courses of the center;
    /// normalized to uppercase. Immutable after creation.
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    /// `children`, `students`, `working_learners` or `all` (default).
    pub target_audience: Option<String>,
    /// Inclusive age bounds, 3-100, min not above max.
    pub min_age: Option<i32>,
    pub max_age: Option<i32>,
    /// Planned sessions, 1-500.
    pub total_sessions: Option<i32>,
    /// Minutes per session, 15-480.
    pub session_duration_minutes: Option<i32>,
    /// Reference tuition in integer VND, never a float.
    pub tuition_fee_vnd: Option<i64>,
    /// `draft` (default), `published` (needs courses:publish) or
    /// `archived`.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCourseRequest {
    /// Move the course to another live subject of the same center.
    pub subject_id: Option<String>,
    pub name: Option<String>,
    /// Explicit `null` clears the description.
    #[serde(default, deserialize_with = "double_option")]
    pub description: Option<Option<String>>,
    pub target_audience: Option<String>,
    /// Explicit `null` clears the age bound.
    #[serde(default, deserialize_with = "double_option")]
    pub min_age: Option<Option<i32>>,
    /// Explicit `null` clears the age bound.
    #[serde(default, deserialize_with = "double_option")]
    pub max_age: Option<Option<i32>>,
    pub total_sessions: Option<i32>,
    pub session_duration_minutes: Option<i32>,
    pub tuition_fee_vnd: Option<i64>,
    pub status: Option<String>,
}

#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Course {
    pub id: String,
    pub center_id: String,
    pub subject_id: String,
    pub subject_code: String,
    pub subject_name: String,
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    pub target_audience: String,
    pub min_age: Option<i32>,
    pub max_age: Option<i32>,
    pub total_sessions: i32,
    pub session_duration_minutes: i32,
    pub tuition_fee_vnd: i64,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

const COURSE_SELECT: &str = "SELECT c.id::text AS id, c.center_id::text AS center_id, \
    c.subject_id::text AS subject_id, s.code AS subject_code, \
    s.name AS subject_name, c.code, c.name, c.description, \
    c.target_audience, c.min_age, c.max_age, c.total_sessions, \
    c.session_duration_minutes, c.tuition_fee_vnd, c.status, \
    c.created_at::text AS created_at, c.updated_at::text AS updated_at \
    FROM courses c JOIN subjects s ON s.id = c.subject_id";

/// Maps one database row; manual because sqlx is built without the
/// derive feature and the column count exceeds tuple `FromRow`.
fn course_from_row(row: &sqlx::postgres::PgRow) -> Result<Course, ApiError> {
    Ok(Course {
        id: row.try_get("id")?,
        center_id: row.try_get("center_id")?,
        subject_id: row.try_get("subject_id")?,
        subject_code: row.try_get("subject_code")?,
        subject_name: row.try_get("subject_name")?,
        code: row.try_get("code")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        target_audience: row.try_get("target_audience")?,
        min_age: row.try_get("min_age")?,
        max_age: row.try_get("max_age")?,
        total_sessions: row.try_get("total_sessions")?,
        session_duration_minutes: row.try_get("session_duration_minutes")?,
        tuition_fee_vnd: row.try_get("tuition_fee_vnd")?,
        status: row.try_get("status")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// The caller's tenant scope; platform-level accounts are refused the
/// same way as a missing grant (the catalog is tenant business data).
fn require_center(caller: &Authorized) -> Result<String, ApiError> {
    caller.center_id().map(str::to_string).ok_or_else(|| {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "PERMISSION_DENIED",
            "You do not have permission to perform this action.",
        )
    })
}

fn subject_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SUBJECT_NOT_FOUND",
        "Subject was not found.",
    )
}

fn course_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "COURSE_NOT_FOUND",
        "Course was not found.",
    )
}

/// Whether the caller holds any staff role and therefore sees drafts
/// and inactive subjects. Read fresh from the database like every
/// other RBAC decision.
async fn is_staff(state: &AppState, caller: &Authorized) -> Result<bool, ApiError> {
    let staff = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS( \
             SELECT 1 FROM user_roles ur \
             JOIN roles r ON r.id = ur.role_id \
             WHERE ur.user_id = $1::uuid AND r.code = ANY($2))",
    )
    .bind(caller.user_id())
    .bind(STAFF_ROLES.as_slice())
    .fetch_one(&state.pool)
    .await?;
    Ok(staff)
}

/// Catalog codes: 1-20 chars of letters, digits, hyphen and
/// underscore, normalized to uppercase.
fn validate_code(raw: &str, field: &'static str) -> Result<String, ApiError> {
    let code = raw.trim().to_uppercase();
    let valid = (1..=20).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if !valid {
        return Err(ApiError::validation(field));
    }
    Ok(code)
}

fn validate_name(raw: &str, field: &'static str) -> Result<String, ApiError> {
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if !(2..=160).contains(&name.chars().count()) || name.chars().any(char::is_control) {
        return Err(ApiError::validation(field));
    }
    Ok(name)
}

/// Free-text description: trimmed, inner line breaks kept, bounded.
fn validate_description(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > 2000
        || value
            .chars()
            .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
    {
        return Err(ApiError::validation(
            "description must be at most 2000 characters.",
        ));
    }
    Ok(Some(value.to_string()))
}

fn validate_choice(
    raw: Option<&str>,
    allowed: &[&str],
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.trim().to_lowercase();
    if value.is_empty() {
        return Ok(None);
    }
    if !allowed.contains(&value.as_str()) {
        return Err(ApiError::validation(field));
    }
    Ok(Some(value))
}

fn validate_age_range(
    min_age: Option<i32>,
    max_age: Option<i32>,
) -> Result<(Option<i32>, Option<i32>), ApiError> {
    for age in [min_age, max_age].into_iter().flatten() {
        if !(3..=100).contains(&age) {
            return Err(ApiError::validation(
                "age bounds must be between 3 and 100.",
            ));
        }
    }
    if let (Some(min), Some(max)) = (min_age, max_age) {
        if min > max {
            return Err(ApiError::validation("minAge must not exceed maxAge."));
        }
    }
    Ok((min_age, max_age))
}

fn validate_course_numbers(
    total_sessions: i32,
    session_duration_minutes: i32,
    tuition_fee_vnd: i64,
) -> Result<(), ApiError> {
    if !(1..=500).contains(&total_sessions) {
        return Err(ApiError::validation(
            "totalSessions must be between 1 and 500.",
        ));
    }
    if !(15..=480).contains(&session_duration_minutes) {
        return Err(ApiError::validation(
            "sessionDurationMinutes must be between 15 and 480.",
        ));
    }
    if !(0..=1_000_000_000_000).contains(&tuition_fee_vnd) {
        return Err(ApiError::validation(
            "tuitionFeeVnd must be a non-negative integer VND amount.",
        ));
    }
    Ok(())
}

fn search_pattern(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("%{}%", value.replace('%', "\\%").replace('_', "\\_")))
}

/// Audit row inside the caller's transaction.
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

async fn load_subject(
    pool: &sqlx::PgPool,
    center_id: &str,
    subject_id: &str,
) -> Result<Subject, ApiError> {
    if uuid::Uuid::parse_str(subject_id).is_err() {
        return Err(subject_not_found());
    }
    let row = sqlx::query_as::<_, SubjectRow>(sqlx::AssertSqlSafe(format!(
        "{SUBJECT_SELECT} WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
         AND s.deleted_at IS NULL"
    )))
    .bind(subject_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.map(to_subject).ok_or_else(subject_not_found)
}

async fn load_course(
    pool: &sqlx::PgPool,
    center_id: &str,
    course_id: &str,
) -> Result<Course, ApiError> {
    if uuid::Uuid::parse_str(course_id).is_err() {
        return Err(course_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{COURSE_SELECT} WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
         AND c.deleted_at IS NULL AND s.deleted_at IS NULL"
    )))
    .bind(course_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => course_from_row(&row),
        None => Err(course_not_found()),
    }
}

/// `GET /api/v1/subjects` — live subjects of the caller's center;
/// non-staff roles only see active ones.
#[utoipa::path(
    get,
    path = "/api/v1/subjects",
    tag = "catalog",
    description = "List subjects of the caller's center, paginated; non-staff roles only see active subjects. Requires permission subjects:read.",
    params(ListSubjectsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of subjects with meta", body = Envelope<Vec<Subject>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_subjects(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListSubjectsQuery>,
) -> Result<Json<Envelope<Vec<Subject>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "subjects:read").await?;
    let center_id = require_center(&caller)?;
    let staff = is_staff(&state, &caller).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let search = search_pattern(query.search.as_deref());
    let status = if staff {
        validate_choice(
            query.status.as_deref(),
            &SUBJECT_STATUSES,
            "status must be active or inactive.",
        )?
    } else {
        Some("active".to_string())
    };
    let filter = "WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
         AND ($2::text IS NULL OR s.code ILIKE $2 OR s.name ILIKE $2) \
         AND ($3::text IS NULL OR s.status = $3)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM subjects s {filter}"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(status.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query_as::<_, SubjectRow>(sqlx::AssertSqlSafe(format!(
        "{SUBJECT_SELECT} {filter} ORDER BY s.code LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(status.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.into_iter().map(to_subject).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/subjects` — creates a subject in the caller's center.
#[utoipa::path(
    post,
    path = "/api/v1/subjects",
    tag = "catalog",
    description = "Create a subject in the caller's center. Requires permission subjects:create.",
    request_body = CreateSubjectRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created", body = Envelope<Subject>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_subject(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateSubjectRequest>,
) -> Result<(StatusCode, Json<Envelope<Subject>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "subjects:create").await?;
    let center_id = require_center(&caller)?;
    let code = validate_code(
        &request.code,
        "code must be 1-20 letters, digits, '-' or '_'.",
    )?;
    let name = validate_name(&request.name, "name must be 2-160 characters.")?;
    let description = validate_description(request.description.as_deref())?;
    let status = validate_choice(
        request.status.as_deref(),
        &SUBJECT_STATUSES,
        "status must be active or inactive.",
    )?
    .unwrap_or_else(|| "active".to_string());

    let mut tx = state.pool.begin().await?;
    let subject_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO subjects (center_id, code, name, description, status) \
         VALUES ($1::uuid, $2, $3, $4, $5) RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&code)
    .bind(&name)
    .bind(description.as_deref())
    .bind(&status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "SUBJECT_CODE_ALREADY_EXISTS",
            "Subject code is already in use in this center.",
        ),
        _ => ApiError::from(error),
    })?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "subject.created",
        "subject",
        &subject_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_subject(&state.pool, &center_id, &subject_id).await?),
    ))
}

/// `GET /api/v1/subjects/{id}` — one live subject; inactive subjects
/// answer `SUBJECT_NOT_FOUND` to non-staff roles.
#[utoipa::path(
    get,
    path = "/api/v1/subjects/{id}",
    tag = "catalog",
    description = "Get one subject of the caller's center; another center's subject answers SUBJECT_NOT_FOUND. Requires permission subjects:read.",
    params(("id" = String, Path, description = "Subject id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<Subject>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_subject(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(subject_id): Path<String>,
) -> Result<Json<Envelope<Subject>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "subjects:read").await?;
    let center_id = require_center(&caller)?;
    let subject = load_subject(&state.pool, &center_id, &subject_id).await?;
    if subject.status != "active" && !is_staff(&state, &caller).await? {
        return Err(subject_not_found());
    }
    Ok(Envelope::ok(subject))
}

/// `PUT /api/v1/subjects/{id}` — partial update; code is immutable.
#[utoipa::path(
    put,
    path = "/api/v1/subjects/{id}",
    tag = "catalog",
    description = "Update a subject (partial; null clears description; code is immutable). Requires permission subjects:update.",
    params(("id" = String, Path, description = "Subject id (UUID)")),
    request_body = UpdateSubjectRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<Subject>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_subject(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(subject_id): Path<String>,
    Json(request): Json<UpdateSubjectRequest>,
) -> Result<Json<Envelope<Subject>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "subjects:update").await?;
    let center_id = require_center(&caller)?;
    let current = load_subject(&state.pool, &center_id, &subject_id).await?;
    let name = match &request.name {
        Some(raw) => validate_name(raw, "name must be 2-160 characters.")?,
        None => current.name.clone(),
    };
    let description = match &request.description {
        Some(value) => validate_description(value.as_deref())?,
        None => current.description.clone(),
    };
    let status = validate_choice(
        request.status.as_deref(),
        &SUBJECT_STATUSES,
        "status must be active or inactive.",
    )?
    .unwrap_or_else(|| current.status.clone());

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE subjects SET name = $3, description = $4, status = $5, \
             updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&subject_id)
    .bind(&center_id)
    .bind(&name)
    .bind(description.as_deref())
    .bind(&status)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "subject.updated",
        "subject",
        &subject_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_subject(&state.pool, &center_id, &subject_id).await?,
    ))
}

/// `DELETE /api/v1/subjects/{id}` — soft delete, refused while live
/// courses remain.
#[utoipa::path(
    delete,
    path = "/api/v1/subjects/{id}",
    tag = "catalog",
    description = "Soft-delete a subject; refused with SUBJECT_HAS_COURSES while live courses remain. Requires permission subjects:delete.",
    params(("id" = String, Path, description = "Subject id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_subject(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(subject_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "subjects:delete").await?;
    let center_id = require_center(&caller)?;
    let current = load_subject(&state.pool, &center_id, &subject_id).await?;
    if current.course_count > 0 {
        let mut error = ApiError::new(
            StatusCode::CONFLICT,
            "SUBJECT_HAS_COURSES",
            "Subject still has courses; delete or move them first.",
        );
        error.details = Some(serde_json::json!({ "courseCount": current.course_count }));
        return Err(error);
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE subjects SET deleted_at = now(), updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&subject_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "subject.deleted",
        "subject",
        &subject_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/courses` — live courses; non-staff only published.
#[utoipa::path(
    get,
    path = "/api/v1/courses",
    tag = "catalog",
    description = "List courses of the caller's center, paginated, filterable by subject/status/audience; non-staff roles only see published courses. Requires permission courses:read.",
    params(ListCoursesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of courses with meta", body = Envelope<Vec<Course>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_courses(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListCoursesQuery>,
) -> Result<Json<Envelope<Vec<Course>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "courses:read").await?;
    let center_id = require_center(&caller)?;
    let staff = is_staff(&state, &caller).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let search = search_pattern(query.search.as_deref());
    let status = if staff {
        validate_choice(
            query.status.as_deref(),
            &COURSE_STATUSES,
            "status must be draft, published or archived.",
        )?
    } else {
        Some("published".to_string())
    };
    let audience = validate_choice(
        query.target_audience.as_deref(),
        &TARGET_AUDIENCES,
        "targetAudience is not a supported audience.",
    )?;
    // Unknown/foreign subject filter matches nothing, never reveals.
    let subject_id = query
        .subject_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && uuid::Uuid::parse_str(value).is_ok())
        .map(str::to_string);
    let subject_filter_invalid = query
        .subject_id
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty() && subject_id.is_none());
    if subject_filter_invalid {
        return Ok(Envelope::paged(Vec::new(), page_meta(page, per_page, 0)));
    }
    let filter = "WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
         AND s.deleted_at IS NULL \
         AND ($2::text IS NULL OR c.code ILIKE $2 OR c.name ILIKE $2) \
         AND ($3::text IS NULL OR c.status = $3) \
         AND ($4::uuid IS NULL OR c.subject_id = $4::uuid) \
         AND ($5::text IS NULL OR c.target_audience = $5)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM courses c JOIN subjects s ON s.id = c.subject_id {filter}"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(status.as_deref())
    .bind(subject_id.as_deref())
    .bind(audience.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{COURSE_SELECT} {filter} ORDER BY s.code, c.code LIMIT $6 OFFSET $7"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(status.as_deref())
    .bind(subject_id.as_deref())
    .bind(audience.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let courses = rows
        .iter()
        .map(course_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(courses, page_meta(page, per_page, total)))
}

/// `POST /api/v1/courses` — creates a course (draft by default;
/// publishing at creation also needs `courses:publish`).
#[utoipa::path(
    post,
    path = "/api/v1/courses",
    tag = "catalog",
    description = "Create a course in a subject of the caller's center; status published also requires courses:publish. Requires permission courses:create.",
    request_body = CreateCourseRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created", body = Envelope<Course>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_course(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateCourseRequest>,
) -> Result<(StatusCode, Json<Envelope<Course>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "courses:create").await?;
    let center_id = require_center(&caller)?;
    let subject = load_subject(&state.pool, &center_id, &request.subject_id).await?;
    let code = validate_code(
        &request.code,
        "code must be 1-20 letters, digits, '-' or '_'.",
    )?;
    let name = validate_name(&request.name, "name must be 2-160 characters.")?;
    let description = validate_description(request.description.as_deref())?;
    let audience = validate_choice(
        request.target_audience.as_deref(),
        &TARGET_AUDIENCES,
        "targetAudience is not a supported audience.",
    )?
    .unwrap_or_else(|| "all".to_string());
    let (min_age, max_age) = validate_age_range(request.min_age, request.max_age)?;
    let total_sessions = request.total_sessions.unwrap_or(1);
    let session_duration_minutes = request.session_duration_minutes.unwrap_or(90);
    let tuition_fee_vnd = request.tuition_fee_vnd.unwrap_or(0);
    validate_course_numbers(total_sessions, session_duration_minutes, tuition_fee_vnd)?;
    let status = validate_choice(
        request.status.as_deref(),
        &COURSE_STATUSES,
        "status must be draft, published or archived.",
    )?
    .unwrap_or_else(|| "draft".to_string());
    if status == "published" {
        rbac::require_permission(&state, &headers, "courses:publish").await?;
    }

    let mut tx = state.pool.begin().await?;
    let course_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO courses (center_id, subject_id, code, name, description, \
             target_audience, min_age, max_age, total_sessions, \
             session_duration_minutes, tuition_fee_vnd, status) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&subject.id)
    .bind(&code)
    .bind(&name)
    .bind(description.as_deref())
    .bind(&audience)
    .bind(min_age)
    .bind(max_age)
    .bind(total_sessions)
    .bind(session_duration_minutes)
    .bind(tuition_fee_vnd)
    .bind(&status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "COURSE_CODE_ALREADY_EXISTS",
            "Course code is already in use in this center.",
        ),
        _ => ApiError::from(error),
    })?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "course.created",
        "course",
        &course_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_course(&state.pool, &center_id, &course_id).await?),
    ))
}

/// `GET /api/v1/courses/{id}` — one live course; drafts/archived
/// answer `COURSE_NOT_FOUND` to non-staff roles.
#[utoipa::path(
    get,
    path = "/api/v1/courses/{id}",
    tag = "catalog",
    description = "Get one course of the caller's center; another center's course answers COURSE_NOT_FOUND. Requires permission courses:read.",
    params(("id" = String, Path, description = "Course id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<Course>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_course(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(course_id): Path<String>,
) -> Result<Json<Envelope<Course>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "courses:read").await?;
    let center_id = require_center(&caller)?;
    let course = load_course(&state.pool, &center_id, &course_id).await?;
    if course.status != "published" && !is_staff(&state, &caller).await? {
        return Err(course_not_found());
    }
    Ok(Envelope::ok(course))
}

/// `PUT /api/v1/courses/{id}` — partial update; moving to published
/// also needs `courses:publish`.
#[utoipa::path(
    put,
    path = "/api/v1/courses/{id}",
    tag = "catalog",
    description = "Update a course (partial; may move subject; code is immutable; publishing also requires courses:publish). Requires permission courses:update.",
    params(("id" = String, Path, description = "Course id (UUID)")),
    request_body = UpdateCourseRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<Course>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_course(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(course_id): Path<String>,
    Json(request): Json<UpdateCourseRequest>,
) -> Result<Json<Envelope<Course>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "courses:update").await?;
    let center_id = require_center(&caller)?;
    let current = load_course(&state.pool, &center_id, &course_id).await?;
    let subject_id = match &request.subject_id {
        Some(raw) => load_subject(&state.pool, &center_id, raw).await?.id,
        None => current.subject_id.clone(),
    };
    let name = match &request.name {
        Some(raw) => validate_name(raw, "name must be 2-160 characters.")?,
        None => current.name.clone(),
    };
    let description = match &request.description {
        Some(value) => validate_description(value.as_deref())?,
        None => current.description.clone(),
    };
    let audience = validate_choice(
        request.target_audience.as_deref(),
        &TARGET_AUDIENCES,
        "targetAudience is not a supported audience.",
    )?
    .unwrap_or_else(|| current.target_audience.clone());
    let min_age = match &request.min_age {
        Some(value) => *value,
        None => current.min_age,
    };
    let max_age = match &request.max_age {
        Some(value) => *value,
        None => current.max_age,
    };
    let (min_age, max_age) = validate_age_range(min_age, max_age)?;
    let total_sessions = request.total_sessions.unwrap_or(current.total_sessions);
    let session_duration_minutes = request
        .session_duration_minutes
        .unwrap_or(current.session_duration_minutes);
    let tuition_fee_vnd = request.tuition_fee_vnd.unwrap_or(current.tuition_fee_vnd);
    validate_course_numbers(total_sessions, session_duration_minutes, tuition_fee_vnd)?;
    let status = validate_choice(
        request.status.as_deref(),
        &COURSE_STATUSES,
        "status must be draft, published or archived.",
    )?
    .unwrap_or_else(|| current.status.clone());
    if status == "published" && current.status != "published" {
        rbac::require_permission(&state, &headers, "courses:publish").await?;
    }

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE courses SET subject_id = $3::uuid, name = $4, \
             description = $5, target_audience = $6, min_age = $7, \
             max_age = $8, total_sessions = $9, \
             session_duration_minutes = $10, tuition_fee_vnd = $11, \
             status = $12, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&course_id)
    .bind(&center_id)
    .bind(&subject_id)
    .bind(&name)
    .bind(description.as_deref())
    .bind(&audience)
    .bind(min_age)
    .bind(max_age)
    .bind(total_sessions)
    .bind(session_duration_minutes)
    .bind(tuition_fee_vnd)
    .bind(&status)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "course.updated",
        "course",
        &course_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_course(&state.pool, &center_id, &course_id).await?,
    ))
}

/// `DELETE /api/v1/courses/{id}` — soft delete.
#[utoipa::path(
    delete,
    path = "/api/v1/courses/{id}",
    tag = "catalog",
    description = "Soft-delete a course. Requires permission courses:delete.",
    params(("id" = String, Path, description = "Course id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_course(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(course_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "courses:delete").await?;
    let center_id = require_center(&caller)?;
    load_course(&state.pool, &center_id, &course_id).await?;
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE courses SET deleted_at = now(), updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&course_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "course.deleted",
        "course",
        &course_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_choices_are_allowlisted() {
        assert_eq!(validate_code(" robo-101 ", "code").unwrap(), "ROBO-101");
        assert!(validate_code("môn 1", "code").is_err());
        assert_eq!(
            validate_choice(Some(" Published "), &COURSE_STATUSES, "status")
                .unwrap()
                .as_deref(),
            Some("published")
        );
        assert!(validate_choice(Some("open"), &COURSE_STATUSES, "status").is_err());
        assert!(validate_choice(Some("adults"), &TARGET_AUDIENCES, "audience").is_err());
    }

    #[test]
    fn age_range_and_course_numbers_are_bounded() {
        assert_eq!(
            validate_age_range(Some(6), Some(12)).unwrap(),
            (Some(6), Some(12))
        );
        assert_eq!(validate_age_range(None, None).unwrap(), (None, None));
        assert!(validate_age_range(Some(12), Some(6)).is_err());
        assert!(validate_age_range(Some(2), None).is_err());
        assert!(validate_course_numbers(24, 90, 7_200_000).is_ok());
        assert!(validate_course_numbers(0, 90, 0).is_err());
        assert!(validate_course_numbers(24, 10, 0).is_err());
        assert!(validate_course_numbers(24, 90, -1).is_err());
    }

    #[test]
    fn descriptions_trim_and_bound() {
        assert_eq!(validate_description(Some("  ")).unwrap(), None);
        assert_eq!(
            validate_description(Some(" Dòng một\nDòng hai "))
                .unwrap()
                .as_deref(),
            Some("Dòng một\nDòng hai")
        );
        assert!(validate_description(Some(&"a".repeat(2001))).is_err());
    }
}
