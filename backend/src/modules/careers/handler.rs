//! HTTP handlers for careers and alumni (phase 9,
//! feature 46): staff keep the alumni registry,
//! publish employer job postings and track the
//! application funnel; learners read published
//! postings and apply for themselves. The service
//! layer owns validation, lifecycles and scoping;
//! these handlers authenticate, check the permission
//! plus a matrix role and center scope, and map DTOs.
//!
//! RBAC: `careers:read` for `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER`, `CLASS_COORDINATOR` and
//! `STUDENT` (a student reads published postings and
//! own applications only, never the alumni registry);
//! `careers:manage` for the three staff roles;
//! `careers:apply` for `STUDENT`. Audit rows carry
//! status/type/year only -- never names, contact
//! details, employer, salary or notes.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::careers::repository::{AlumniRow, ApplicationRow, JobRow, SummaryRow};
use crate::modules::careers::service::{
    self, AlumniInput, AlumniListQuery, ApplicationInput, ApplicationListQuery, Caller, JobInput,
    JobListQuery,
};

/// Roles that may read or manage careers; the
/// service narrows a student read to published
/// postings and own applications.
const READER_ROLES: [&str; 4] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "STUDENT",
];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create or replace one alumni profile.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertAlumniRequest {
    /// Optional learner account of the same center.
    pub user_id: Option<String>,
    /// Optional course of the same center.
    pub course_id: Option<String>,
    pub full_name: String,
    /// Email and/or phone: at least one is required.
    pub email: Option<String>,
    pub phone: Option<String>,
    pub graduation_year: Option<i32>,
    pub current_company: Option<String>,
    pub current_title: Option<String>,
    pub industry: Option<String>,
    pub city: Option<String>,
    /// `active`, `inactive` or `opted_out`.
    pub status: Option<String>,
    /// Whether the center may contact the alumnus;
    /// opting out always clears it.
    pub contact_consent: Option<bool>,
    pub note: Option<String>,
}

/// One alumni profile with its linked names.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AlumniProfile {
    pub id: String,
    pub user_id: Option<String>,
    pub user_name: Option<String>,
    pub course_id: Option<String>,
    pub course_name: Option<String>,
    pub full_name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub graduation_year: Option<i32>,
    pub current_company: Option<String>,
    pub current_title: Option<String>,
    pub industry: Option<String>,
    pub city: Option<String>,
    /// `active`, `inactive` or `opted_out`.
    pub status: String,
    pub contact_consent: bool,
    pub note: Option<String>,
    pub application_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

impl From<AlumniRow> for AlumniProfile {
    fn from(row: AlumniRow) -> Self {
        Self {
            id: row.id,
            user_id: row.user_id,
            user_name: row.user_name,
            course_id: row.course_id,
            course_name: row.course_name,
            full_name: row.full_name,
            email: row.email,
            phone: row.phone,
            graduation_year: row.graduation_year,
            current_company: row.current_company,
            current_title: row.current_title,
            industry: row.industry,
            city: row.city,
            status: row.status,
            contact_consent: row.contact_consent,
            note: row.note,
            application_count: row.application_count,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListAlumniQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub graduation_year: Option<i32>,
    /// Matches name, email, phone, company or title.
    pub search: Option<String>,
}

/// Create or replace one job posting.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertJobRequest {
    pub employer_name: String,
    pub title: String,
    pub description: String,
    pub location: Option<String>,
    /// `full_time`, `part_time`, `internship`,
    /// `freelance` or `contract`.
    pub employment_type: Option<String>,
    /// `entry`, `junior`, `mid`, `senior` or `any`.
    pub experience_level: Option<String>,
    /// Optional monthly salary range in whole VND.
    pub salary_min_vnd: Option<i64>,
    pub salary_max_vnd: Option<i64>,
    pub openings: Option<i32>,
    /// `YYYY-MM-DD`; applications close after it.
    pub application_deadline: Option<String>,
    pub contact_email: Option<String>,
    /// Employer application link, https only.
    pub application_url: Option<String>,
}

/// One job posting with its application count.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobPosting {
    pub id: String,
    pub employer_name: String,
    pub title: String,
    pub description: String,
    pub location: Option<String>,
    pub employment_type: String,
    pub experience_level: String,
    pub salary_min_vnd: Option<i64>,
    pub salary_max_vnd: Option<i64>,
    pub openings: i32,
    pub application_deadline: Option<String>,
    pub contact_email: Option<String>,
    pub application_url: Option<String>,
    /// `draft`, `published` or `closed`.
    pub status: String,
    pub published_at: Option<String>,
    pub closed_at: Option<String>,
    pub application_count: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<JobRow> for JobPosting {
    fn from(row: JobRow) -> Self {
        Self {
            id: row.id,
            employer_name: row.employer_name,
            title: row.title,
            description: row.description,
            location: row.location,
            employment_type: row.employment_type,
            experience_level: row.experience_level,
            salary_min_vnd: row.salary_min_vnd,
            salary_max_vnd: row.salary_max_vnd,
            openings: row.openings,
            application_deadline: row.application_deadline,
            contact_email: row.contact_email,
            application_url: row.application_url,
            status: row.status,
            published_at: row.published_at,
            closed_at: row.closed_at,
            application_count: row.application_count,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListJobsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub employment_type: Option<String>,
    /// Matches title, employer or location.
    pub search: Option<String>,
}

/// Apply to one published posting. Staff record the
/// application for `alumniId`; a student applies for
/// themselves and `alumniId` is ignored.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateApplicationRequest {
    pub job_id: String,
    pub alumni_id: Option<String>,
    pub cover_note: Option<String>,
}

/// Move one application through the funnel.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateApplicationStatusRequest {
    /// `screening`, `interview`, `offer`, `hired`,
    /// `rejected` (staff) or `withdrawn` (own).
    pub status: String,
    pub status_note: Option<String>,
}

/// One application with its posting.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobApplication {
    pub id: String,
    pub job_id: String,
    pub job_title: Option<String>,
    pub employer_name: Option<String>,
    pub alumni_id: Option<String>,
    pub applicant_user_id: Option<String>,
    pub applicant_name: String,
    pub applicant_email: Option<String>,
    pub cover_note: Option<String>,
    /// `applied`, `screening`, `interview`, `offer`,
    /// `hired`, `rejected` or `withdrawn`.
    pub status: String,
    pub status_note: Option<String>,
    pub decided_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<ApplicationRow> for JobApplication {
    fn from(row: ApplicationRow) -> Self {
        Self {
            id: row.id,
            job_id: row.job_id,
            job_title: row.job_title,
            employer_name: row.employer_name,
            alumni_id: row.alumni_id,
            applicant_user_id: row.applicant_user_id,
            applicant_name: row.applicant_name,
            applicant_email: row.applicant_email,
            cover_note: row.cover_note,
            status: row.status,
            status_note: row.status_note,
            decided_at: row.decided_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListApplicationsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub job_id: Option<String>,
    /// Matches applicant name or email.
    pub search: Option<String>,
}

/// Careers counts for the staff summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CareersSummary {
    pub alumni_total: i64,
    pub alumni_active: i64,
    pub alumni_employed: i64,
    pub jobs_draft: i64,
    pub jobs_published: i64,
    pub jobs_closed: i64,
    /// Published postings closing within 7 days.
    pub jobs_closing_soon: i64,
    pub applications_total: i64,
    pub applications_open: i64,
    pub applications_hired: i64,
}

impl From<SummaryRow> for CareersSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            alumni_total: row.alumni_total,
            alumni_active: row.alumni_active,
            alumni_employed: row.alumni_employed,
            jobs_draft: row.jobs_draft,
            jobs_published: row.jobs_published,
            jobs_closed: row.jobs_closed,
            jobs_closing_soon: row.jobs_closing_soon,
            applications_total: row.applications_total,
            applications_open: row.applications_open,
            applications_hired: row.applications_hired,
        }
    }
}

// ---------------------------------------------------------------------
// Authorization
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

/// Permission plus matrix role plus center scope:
/// the permission alone (custom role) reaches
/// nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<Caller, ApiError> {
    let authorized: Authorized = rbac::require_permission(state, headers, permission).await?;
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
        .any(|role| READER_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        user_id: authorized.user_id().to_string(),
        center_id,
        roles,
    })
}

fn alumni_input(request: UpsertAlumniRequest) -> AlumniInput {
    AlumniInput {
        user_id: request.user_id,
        course_id: request.course_id,
        full_name: request.full_name,
        email: request.email,
        phone: request.phone,
        graduation_year: request.graduation_year,
        current_company: request.current_company,
        current_title: request.current_title,
        industry: request.industry,
        city: request.city,
        status: request.status,
        contact_consent: request.contact_consent,
        note: request.note,
    }
}

fn job_input(request: UpsertJobRequest) -> JobInput {
    JobInput {
        employer_name: request.employer_name,
        title: request.title,
        description: request.description,
        location: request.location,
        employment_type: request.employment_type,
        experience_level: request.experience_level,
        salary_min_vnd: request.salary_min_vnd,
        salary_max_vnd: request.salary_max_vnd,
        openings: request.openings,
        application_deadline: request.application_deadline,
        contact_email: request.contact_email,
        application_url: request.application_url,
    }
}

// ---------------------------------------------------------------------
// Alumni handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/careers/alumni` — alumni registry.
#[utoipa::path(
    get,
    path = "/api/v1/careers/alumni",
    tag = "careers",
    description = "List alumni profiles of the caller's center (feature 46), newest graduation year first, optionally filtered by status and graduation year and searched by name, email, phone, company or title. Staff only; a student never reads the registry. Requires permission careers:read.",
    params(ListAlumniQuery),
    responses((status = 200, description = "Alumni page", body = Envelope<Vec<AlumniProfile>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_alumni(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListAlumniQuery>,
) -> Result<Json<Envelope<Vec<AlumniProfile>>>, ApiError> {
    let caller = authorize(&state, &headers, "careers:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (alumni, total) = service::list_alumni(
        &state.pool,
        &caller,
        AlumniListQuery {
            status: query.status.as_deref(),
            graduation_year: query.graduation_year,
            search: query.search.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        alumni.into_iter().map(AlumniProfile::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/careers/alumni` — register alumnus.
#[utoipa::path(
    post,
    path = "/api/v1/careers/alumni",
    tag = "careers",
    description = "Register an alumnus of the center, optionally linked to a learner account and course, with contact consent; a live profile reusing the email or learner account answers 409 ALUMNI_ALREADY_EXISTS. Requires permission careers:manage.",
    request_body = UpsertAlumniRequest,
    responses((status = 201, description = "Created alumni profile", body = Envelope<AlumniProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_alumni(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpsertAlumniRequest>,
) -> Result<(StatusCode, Json<Envelope<AlumniProfile>>), ApiError> {
    let caller = authorize(&state, &headers, "careers:manage").await?;
    let alumnus = service::create_alumni(&state.pool, &caller, alumni_input(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(AlumniProfile::from(alumnus)),
    ))
}

/// `GET /api/v1/careers/alumni/{id}` — one alumnus.
#[utoipa::path(
    get,
    path = "/api/v1/careers/alumni/{id}",
    tag = "careers",
    description = "Get one alumni profile of the caller's center; another center's profile answers ALUMNI_NOT_FOUND. Staff only. Requires permission careers:read.",
    params(("id" = String, Path, description = "Alumni profile id")),
    responses((status = 200, description = "Alumni profile", body = Envelope<AlumniProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_alumni(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(alumni_id): Path<String>,
) -> Result<Json<Envelope<AlumniProfile>>, ApiError> {
    let caller = authorize(&state, &headers, "careers:read").await?;
    let alumnus = service::get_alumni(&state.pool, &caller, &alumni_id).await?;
    Ok(Envelope::ok(AlumniProfile::from(alumnus)))
}

/// `PUT /api/v1/careers/alumni/{id}` — edit alumnus.
#[utoipa::path(
    put,
    path = "/api/v1/careers/alumni/{id}",
    tag = "careers",
    description = "Replace the fields of an alumni profile; opting out clears contact consent. Requires permission careers:manage.",
    params(("id" = String, Path, description = "Alumni profile id")),
    request_body = UpsertAlumniRequest,
    responses((status = 200, description = "Updated alumni profile", body = Envelope<AlumniProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_alumni(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(alumni_id): Path<String>,
    Json(request): Json<UpsertAlumniRequest>,
) -> Result<Json<Envelope<AlumniProfile>>, ApiError> {
    let caller = authorize(&state, &headers, "careers:manage").await?;
    let alumnus =
        service::update_alumni(&state.pool, &caller, &alumni_id, alumni_input(request)).await?;
    Ok(Envelope::ok(AlumniProfile::from(alumnus)))
}

/// `DELETE /api/v1/careers/alumni/{id}` — remove.
#[utoipa::path(
    delete,
    path = "/api/v1/careers/alumni/{id}",
    tag = "careers",
    description = "Soft-delete an inactive or opted-out alumni profile; an active profile answers 422 ALUMNI_INVALID_TRANSITION so the registry keeps it. Requires permission careers:manage.",
    params(("id" = String, Path, description = "Alumni profile id")),
    responses((status = 200, description = "Deleted alumni profile", body = Envelope<AlumniProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_alumni(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(alumni_id): Path<String>,
) -> Result<Json<Envelope<AlumniProfile>>, ApiError> {
    let caller = authorize(&state, &headers, "careers:manage").await?;
    let alumnus = service::get_alumni(&state.pool, &caller, &alumni_id).await?;
    service::delete_alumni(&state.pool, &caller, &alumni_id).await?;
    Ok(Envelope::ok(AlumniProfile::from(alumnus)))
}

// ---------------------------------------------------------------------
// Job handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/careers/jobs` — job postings.
#[utoipa::path(
    get,
    path = "/api/v1/careers/jobs",
    tag = "careers",
    description = "List job postings of the caller's center (feature 46), published first then by deadline, optionally filtered by status and employment type and searched by title, employer or location. A student reads published postings only. Requires permission careers:read.",
    params(ListJobsQuery),
    responses((status = 200, description = "Job posting page", body = Envelope<Vec<JobPosting>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_jobs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListJobsQuery>,
) -> Result<Json<Envelope<Vec<JobPosting>>>, ApiError> {
    let caller = authorize(&state, &headers, "careers:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (jobs, total) = service::list_jobs(
        &state.pool,
        &caller,
        JobListQuery {
            status: query.status.as_deref(),
            employment_type: query.employment_type.as_deref(),
            search: query.search.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        jobs.into_iter().map(JobPosting::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/careers/jobs` — draft one posting.
#[utoipa::path(
    post,
    path = "/api/v1/careers/jobs",
    tag = "careers",
    description = "Draft an employer job posting for the center; it stays invisible to learners until published. Requires permission careers:manage.",
    request_body = UpsertJobRequest,
    responses((status = 201, description = "Created job posting", body = Envelope<JobPosting>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpsertJobRequest>,
) -> Result<(StatusCode, Json<Envelope<JobPosting>>), ApiError> {
    let caller = authorize(&state, &headers, "careers:manage").await?;
    let job = service::create_job(&state.pool, &caller, job_input(request)).await?;
    Ok((StatusCode::CREATED, Envelope::ok(JobPosting::from(job))))
}

/// `GET /api/v1/careers/jobs/{id}` — one posting.
#[utoipa::path(
    get,
    path = "/api/v1/careers/jobs/{id}",
    tag = "careers",
    description = "Get one job posting of the caller's center; another center's posting, or a draft read by a student, answers JOB_POSTING_NOT_FOUND. Requires permission careers:read.",
    params(("id" = String, Path, description = "Job posting id")),
    responses((status = 200, description = "Job posting", body = Envelope<JobPosting>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id): Path<String>,
) -> Result<Json<Envelope<JobPosting>>, ApiError> {
    let caller = authorize(&state, &headers, "careers:read").await?;
    let job = service::get_job(&state.pool, &caller, &job_id).await?;
    Ok(Envelope::ok(JobPosting::from(job)))
}

/// `PUT /api/v1/careers/jobs/{id}` — edit posting.
#[utoipa::path(
    put,
    path = "/api/v1/careers/jobs/{id}",
    tag = "careers",
    description = "Replace the fields of a draft or published job posting; a closed posting answers 422 JOB_POSTING_LOCKED. Requires permission careers:manage.",
    params(("id" = String, Path, description = "Job posting id")),
    request_body = UpsertJobRequest,
    responses((status = 200, description = "Updated job posting", body = Envelope<JobPosting>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id): Path<String>,
    Json(request): Json<UpsertJobRequest>,
) -> Result<Json<Envelope<JobPosting>>, ApiError> {
    let caller = authorize(&state, &headers, "careers:manage").await?;
    let job = service::update_job(&state.pool, &caller, &job_id, job_input(request)).await?;
    Ok(Envelope::ok(JobPosting::from(job)))
}

/// `DELETE /api/v1/careers/jobs/{id}` — remove draft.
#[utoipa::path(
    delete,
    path = "/api/v1/careers/jobs/{id}",
    tag = "careers",
    description = "Soft-delete a draft job posting; a published or closed posting answers 422 JOB_POSTING_INVALID_TRANSITION so the record keeps it. Requires permission careers:manage.",
    params(("id" = String, Path, description = "Job posting id")),
    responses((status = 200, description = "Deleted job posting", body = Envelope<JobPosting>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id): Path<String>,
) -> Result<Json<Envelope<JobPosting>>, ApiError> {
    let caller = authorize(&state, &headers, "careers:manage").await?;
    let job = service::get_job(&state.pool, &caller, &job_id).await?;
    service::delete_job(&state.pool, &caller, &job_id).await?;
    Ok(Envelope::ok(JobPosting::from(job)))
}

/// `POST /api/v1/careers/jobs/{id}/publish`.
#[utoipa::path(
    post,
    path = "/api/v1/careers/jobs/{id}/publish",
    tag = "careers",
    description = "Publish a draft job posting to learners of the center. Requires permission careers:manage.",
    params(("id" = String, Path, description = "Job posting id")),
    responses((status = 200, description = "Published job posting", body = Envelope<JobPosting>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn publish_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id): Path<String>,
) -> Result<Json<Envelope<JobPosting>>, ApiError> {
    let caller = authorize(&state, &headers, "careers:manage").await?;
    let job = service::transition_job(&state.pool, &caller, &job_id, "publish").await?;
    Ok(Envelope::ok(JobPosting::from(job)))
}

/// `POST /api/v1/careers/jobs/{id}/close`.
#[utoipa::path(
    post,
    path = "/api/v1/careers/jobs/{id}/close",
    tag = "careers",
    description = "Close a published job posting; a closed posting is final and takes no new applications. Requires permission careers:manage.",
    params(("id" = String, Path, description = "Job posting id")),
    responses((status = 200, description = "Closed job posting", body = Envelope<JobPosting>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn close_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id): Path<String>,
) -> Result<Json<Envelope<JobPosting>>, ApiError> {
    let caller = authorize(&state, &headers, "careers:manage").await?;
    let job = service::transition_job(&state.pool, &caller, &job_id, "close").await?;
    Ok(Envelope::ok(JobPosting::from(job)))
}

// ---------------------------------------------------------------------
// Application handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/careers/applications` — funnel.
#[utoipa::path(
    get,
    path = "/api/v1/careers/applications",
    tag = "careers",
    description = "List job applications of the caller's center (feature 46), open funnel stages first, optionally filtered by status and posting and searched by applicant name or email. A student reads only their own applications. Requires permission careers:read.",
    params(ListApplicationsQuery),
    responses((status = 200, description = "Application page", body = Envelope<Vec<JobApplication>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_applications(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListApplicationsQuery>,
) -> Result<Json<Envelope<Vec<JobApplication>>>, ApiError> {
    let caller = authorize(&state, &headers, "careers:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (applications, total) = service::list_applications(
        &state.pool,
        &caller,
        ApplicationListQuery {
            status: query.status.as_deref(),
            job_id: query.job_id.as_deref(),
            search: query.search.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        applications.into_iter().map(JobApplication::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/careers/applications` — apply.
#[utoipa::path(
    post,
    path = "/api/v1/careers/applications",
    tag = "careers",
    description = "Apply to a published job posting before its deadline. A student applies for themselves (their linked alumni profile is attached automatically); staff record an application for a named alumnus. A second live application answers 409 JOB_APPLICATION_ALREADY_EXISTS and a passed deadline 422 JOB_APPLICATION_DEADLINE_PASSED. Requires permission careers:apply for students or careers:manage for staff.",
    request_body = CreateApplicationRequest,
    responses((status = 201, description = "Created application", body = Envelope<JobApplication>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_application(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateApplicationRequest>,
) -> Result<(StatusCode, Json<Envelope<JobApplication>>), ApiError> {
    // Students hold careers:apply, staff hold
    // careers:manage; either permission may open the
    // door and the service decides whose application
    // it is from the matrix role.
    let caller = match authorize(&state, &headers, "careers:apply").await {
        Ok(caller) => caller,
        Err(_) => authorize(&state, &headers, "careers:manage").await?,
    };
    let application = service::create_application(
        &state.pool,
        &caller,
        ApplicationInput {
            job_id: request.job_id,
            alumni_id: request.alumni_id,
            cover_note: request.cover_note,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(JobApplication::from(application)),
    ))
}

/// `PUT /api/v1/careers/applications/{id}/status`.
#[utoipa::path(
    put,
    path = "/api/v1/careers/applications/{id}/status",
    tag = "careers",
    description = "Move one application through the funnel: staff advance it forward (screening, interview, offer, hired) or reject it, never backwards; a student may only withdraw their own open application. Requires permission careers:manage for staff or careers:apply for students.",
    params(("id" = String, Path, description = "Application id")),
    request_body = UpdateApplicationStatusRequest,
    responses((status = 200, description = "Updated application", body = Envelope<JobApplication>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_application_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(application_id): Path<String>,
    Json(request): Json<UpdateApplicationStatusRequest>,
) -> Result<Json<Envelope<JobApplication>>, ApiError> {
    let caller = match authorize(&state, &headers, "careers:manage").await {
        Ok(caller) => caller,
        Err(_) => authorize(&state, &headers, "careers:apply").await?,
    };
    let application = service::update_application_status(
        &state.pool,
        &caller,
        &application_id,
        &request.status,
        request.status_note,
    )
    .await?;
    Ok(Envelope::ok(JobApplication::from(application)))
}

/// `GET /api/v1/careers/summary` — staff counts.
#[utoipa::path(
    get,
    path = "/api/v1/careers/summary",
    tag = "careers",
    description = "Count alumni, job postings by status, postings closing within 7 days and applications (total, open, hired) for the caller's center. Staff only. Requires permission careers:read.",
    responses((status = 200, description = "Careers summary", body = Envelope<CareersSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn careers_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<CareersSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "careers:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(CareersSummary::from(summary)))
}
