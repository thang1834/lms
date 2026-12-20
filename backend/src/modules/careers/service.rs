//! Service layer for careers and alumni (phase 9,
//! feature 46): alumni registry validation, the job
//! posting lifecycle, the application funnel and the
//! transactions that keep each write together with
//! its audit row. Handlers authenticate and check the
//! permission; this layer re-checks the matrix role
//! from the caller's roles, so a custom role holding
//! a permission alone reaches nothing. A student
//! reads published postings and only their own
//! applications, and never the alumni registry.
//!
//! Assumptions pending the owner's word: alumni
//! statuses `active`/`inactive`/`opted_out`, posting
//! lifecycle `draft` -> `published` -> `closed` (no
//! re-publish, edit only while draft/published,
//! soft-delete only a draft; alumni soft-delete only
//! when inactive/opted out), application funnel
//! `applied` -> `screening` -> `interview` -> `offer`
//! -> `hired` with `rejected`/`withdrawn` exits (no
//! skipping backwards, a withdrawn application may be
//! re-applied), one live application per learner or
//! alumnus per posting, applications only to a
//! published posting before its deadline, and the
//! roles in the migration. This slice connects to no
//! job board, sends nothing and stores no CV file.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::careers::repository::{
    self, AlumniFields, AlumniFilter, AlumniRow, ApplicationFields, ApplicationFilter,
    ApplicationRow, JobFields, JobFilter, JobRow, SummaryRow,
};

pub const ALUMNI_STATUSES: [&str; 3] = ["active", "inactive", "opted_out"];
pub const JOB_STATUSES: [&str; 3] = ["draft", "published", "closed"];
pub const EMPLOYMENT_TYPES: [&str; 5] = [
    "full_time",
    "part_time",
    "internship",
    "freelance",
    "contract",
];
pub const EXPERIENCE_LEVELS: [&str; 5] = ["entry", "junior", "mid", "senior", "any"];
pub const APPLICATION_STATUSES: [&str; 7] = [
    "applied",
    "screening",
    "interview",
    "offer",
    "hired",
    "rejected",
    "withdrawn",
];

/// Roles that manage careers for the whole center.
const STAFF_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

/// Authenticated caller with matrix roles, built by
/// the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn is_staff(&self) -> bool {
        self.roles
            .iter()
            .any(|role| STAFF_ROLES.contains(&role.as_str()))
    }

    fn is_student(&self) -> bool {
        self.roles.iter().any(|role| role == "STUDENT")
    }
}

// ---------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn not_found(code: &'static str, message: &'static str) -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, code, message)
}

fn alumni_not_found() -> ApiError {
    not_found(
        "ALUMNI_NOT_FOUND",
        "The requested alumni profile does not exist.",
    )
}

fn job_not_found() -> ApiError {
    not_found(
        "JOB_POSTING_NOT_FOUND",
        "The requested job posting does not exist.",
    )
}

fn application_not_found() -> ApiError {
    not_found(
        "JOB_APPLICATION_NOT_FOUND",
        "The requested job application does not exist.",
    )
}

fn invalid_transition(code: &'static str, message: &'static str, status: &str) -> ApiError {
    let mut error = ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, code, message);
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn alumni_invalid_transition(status: &str) -> ApiError {
    invalid_transition(
        "ALUMNI_INVALID_TRANSITION",
        "Only an inactive or opted-out alumni profile can be removed.",
        status,
    )
}

fn job_invalid_transition(status: &str) -> ApiError {
    invalid_transition(
        "JOB_POSTING_INVALID_TRANSITION",
        "The job posting is not in a status that allows this action.",
        status,
    )
}

fn job_locked(status: &str) -> ApiError {
    invalid_transition(
        "JOB_POSTING_LOCKED",
        "A closed job posting can no longer be edited.",
        status,
    )
}

fn application_invalid_transition(status: &str) -> ApiError {
    invalid_transition(
        "JOB_APPLICATION_INVALID_TRANSITION",
        "The application cannot move to that status from its current status.",
        status,
    )
}

// ---------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------

/// Canonical UUID text form, so a malformed id
/// answers the same not-found as a foreign one.
pub fn valid_uuid(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.chars().all(|ch| ch.is_ascii_hexdigit()))
}

/// Whether a `YYYY-MM-DD` date is a real calendar
/// date, so a malformed deadline is a validation
/// error instead of a database error.
pub fn valid_date(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let number = |start: usize, len: usize| -> Option<i64> {
        let slice = raw.get(start..start + len)?;
        if slice.chars().all(|ch| ch.is_ascii_digit()) {
            slice.parse().ok()
        } else {
            None
        }
    };
    let (Some(year), Some(month), Some(day)) = (number(0, 4), number(5, 2), number(8, 2)) else {
        return false;
    };
    if !(1900..=2200).contains(&year) || !(1..=12).contains(&month) || day < 1 {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        _ => 28,
    };
    day <= days_in_month
}

/// Position in the hiring funnel; exits sit outside
/// the forward chain.
fn funnel_step(status: &str) -> Option<usize> {
    ["applied", "screening", "interview", "offer", "hired"]
        .iter()
        .position(|step| *step == status)
}

/// Staff may move an open application forward (never
/// backwards) or reject it; `hired`, `rejected` and
/// `withdrawn` are final.
fn staff_transition_allowed(from: &str, to: &str) -> bool {
    match (funnel_step(from), funnel_step(to)) {
        (Some(current), Some(next)) => current < 4 && next > current,
        (Some(current), None) => current < 4 && to == "rejected",
        _ => false,
    }
}

/// A learner may withdraw their own application while
/// it is still open.
fn withdraw_allowed(from: &str) -> bool {
    matches!(funnel_step(from), Some(step) if step < 4)
}

fn clean_required(
    value: &str,
    max_chars: usize,
    message: &'static str,
) -> Result<String, ApiError> {
    let trimmed = value.trim().to_string();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        Err(ApiError::validation(message))
    } else {
        Ok(trimmed)
    }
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

fn clean_optional_uuid(
    value: Option<String>,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    let cleaned = clean_optional(value, 36, message)?;
    match cleaned {
        Some(raw) if valid_uuid(&raw) => Ok(Some(raw)),
        Some(_) => Err(ApiError::validation(message)),
        None => Ok(None),
    }
}

fn clean_email(value: Option<String>, message: &'static str) -> Result<Option<String>, ApiError> {
    let email = clean_optional(value, 254, message)?;
    if email
        .as_deref()
        .is_some_and(|raw| !raw.contains('@') || raw.len() < 3)
    {
        return Err(ApiError::validation(message));
    }
    Ok(email)
}

fn require_staff(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_staff() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

fn require_reader(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_staff() || caller.is_student() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

// ---------------------------------------------------------------------
// Alumni
// ---------------------------------------------------------------------

/// Validated alumni input from the handler DTO.
pub struct AlumniInput {
    pub user_id: Option<String>,
    pub course_id: Option<String>,
    pub full_name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub graduation_year: Option<i32>,
    pub current_company: Option<String>,
    pub current_title: Option<String>,
    pub industry: Option<String>,
    pub city: Option<String>,
    pub status: Option<String>,
    pub contact_consent: Option<bool>,
    pub note: Option<String>,
}

struct CleanedAlumni {
    user_id: Option<String>,
    course_id: Option<String>,
    full_name: String,
    email: Option<String>,
    phone: Option<String>,
    graduation_year: Option<i32>,
    current_company: Option<String>,
    current_title: Option<String>,
    industry: Option<String>,
    city: Option<String>,
    status: String,
    contact_consent: bool,
    note: Option<String>,
}

fn clean_alumni(input: AlumniInput) -> Result<CleanedAlumni, ApiError> {
    let status = input
        .status
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or("active")
        .to_string();
    if !ALUMNI_STATUSES.contains(&status.as_str()) {
        return Err(ApiError::validation(
            "status must be active, inactive or opted_out.",
        ));
    }
    if input
        .graduation_year
        .is_some_and(|year| !(1950..=2100).contains(&year))
    {
        return Err(ApiError::validation(
            "graduationYear must be between 1950 and 2100.",
        ));
    }
    let phone = clean_optional(input.phone, 20, "phone must be at most 20 characters.")?;
    if phone
        .as_deref()
        .is_some_and(|raw| raw.chars().filter(char::is_ascii_digit).count() < 8)
    {
        return Err(ApiError::validation(
            "phone must contain at least 8 digits.",
        ));
    }
    let email = clean_email(input.email, "email is invalid.")?;
    if email.is_none() && phone.is_none() {
        return Err(ApiError::validation(
            "email or phone is required so the center can reach the alumnus.",
        ));
    }
    // Opting out always withdraws contact consent.
    let contact_consent = status != "opted_out" && input.contact_consent.unwrap_or(false);
    Ok(CleanedAlumni {
        user_id: clean_optional_uuid(
            input.user_id,
            "userId must be a learner account of this center.",
        )?,
        course_id: clean_optional_uuid(
            input.course_id,
            "courseId must be a course of this center.",
        )?,
        full_name: clean_required(&input.full_name, 200, "fullName must be 1-200 characters.")?,
        email,
        phone,
        graduation_year: input.graduation_year,
        current_company: clean_optional(
            input.current_company,
            200,
            "currentCompany must be at most 200 characters.",
        )?,
        current_title: clean_optional(
            input.current_title,
            200,
            "currentTitle must be at most 200 characters.",
        )?,
        industry: clean_optional(
            input.industry,
            200,
            "industry must be at most 200 characters.",
        )?,
        city: clean_optional(input.city, 200, "city must be at most 200 characters.")?,
        status,
        contact_consent,
        note: clean_optional(input.note, 2000, "note must be at most 2000 characters.")?,
    })
}

impl CleanedAlumni {
    fn fields(&self) -> AlumniFields<'_> {
        AlumniFields {
            user_id: self.user_id.as_deref(),
            course_id: self.course_id.as_deref(),
            full_name: &self.full_name,
            email: self.email.as_deref(),
            phone: self.phone.as_deref(),
            graduation_year: self.graduation_year,
            current_company: self.current_company.as_deref(),
            current_title: self.current_title.as_deref(),
            industry: self.industry.as_deref(),
            city: self.city.as_deref(),
            status: &self.status,
            contact_consent: self.contact_consent,
            note: self.note.as_deref(),
        }
    }
}

/// Linked course/learner must live in this center,
/// and no other live profile may reuse the email or
/// learner account.
async fn require_alumni_links(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    cleaned: &CleanedAlumni,
    exclude_id: Option<&str>,
) -> Result<(), ApiError> {
    if let Some(course_id) = &cleaned.course_id {
        if !repository::course_exists(tx, &caller.center_id, course_id).await? {
            return Err(ApiError::validation(
                "courseId must be a course of this center.",
            ));
        }
    }
    if let Some(user_id) = &cleaned.user_id {
        if !repository::student_exists(tx, &caller.center_id, user_id).await? {
            return Err(ApiError::validation(
                "userId must be an active learner account of this center.",
            ));
        }
    }
    let duplicate = repository::alumni_duplicate(
        tx,
        &caller.center_id,
        cleaned.email.as_deref(),
        cleaned.user_id.as_deref(),
        exclude_id,
    )
    .await?;
    if duplicate {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "ALUMNI_ALREADY_EXISTS",
            "An alumni profile with this email or learner account already exists.",
        ));
    }
    Ok(())
}

async fn fetch_alumni_or_404(
    pool: &PgPool,
    caller: &Caller,
    alumni_id: &str,
) -> Result<AlumniRow, ApiError> {
    if !valid_uuid(alumni_id) {
        return Err(alumni_not_found());
    }
    repository::fetch_alumni(pool, &caller.center_id, alumni_id)
        .await?
        .ok_or_else(alumni_not_found)
}

/// Alumni list query, already split by the handler.
pub struct AlumniListQuery<'a> {
    pub status: Option<&'a str>,
    pub graduation_year: Option<i32>,
    pub search: Option<&'a str>,
}

pub async fn list_alumni(
    pool: &PgPool,
    caller: &Caller,
    query: AlumniListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<AlumniRow>, i64), ApiError> {
    require_staff(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if ALUMNI_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be active, inactive or opted_out.",
            ));
        }
    };
    let search = query.search.map(str::trim).filter(|raw| !raw.is_empty());
    repository::list_alumni(
        pool,
        &caller.center_id,
        &AlumniFilter {
            status,
            graduation_year: query.graduation_year,
            search,
        },
        limit,
        offset,
    )
    .await
}

pub async fn get_alumni(
    pool: &PgPool,
    caller: &Caller,
    alumni_id: &str,
) -> Result<AlumniRow, ApiError> {
    require_staff(caller)?;
    fetch_alumni_or_404(pool, caller, alumni_id).await
}

pub async fn create_alumni(
    pool: &PgPool,
    caller: &Caller,
    input: AlumniInput,
) -> Result<AlumniRow, ApiError> {
    require_staff(caller)?;
    let cleaned = clean_alumni(input)?;
    let mut tx = pool.begin().await?;
    require_alumni_links(&mut tx, caller, &cleaned, None).await?;
    let alumni_id = repository::insert_alumni(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &cleaned.fields(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "careers.alumni_created",
        "alumni_profile",
        &alumni_id,
        serde_json::json!({
            "status": cleaned.status,
            "graduationYear": cleaned.graduation_year,
            "contactConsent": cleaned.contact_consent,
            "hasUser": cleaned.user_id.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_alumni_or_404(pool, caller, &alumni_id).await
}

pub async fn update_alumni(
    pool: &PgPool,
    caller: &Caller,
    alumni_id: &str,
    input: AlumniInput,
) -> Result<AlumniRow, ApiError> {
    require_staff(caller)?;
    let cleaned = clean_alumni(input)?;
    if !valid_uuid(alumni_id) {
        return Err(alumni_not_found());
    }
    let mut tx = pool.begin().await?;
    repository::lock_row(&mut tx, "alumni_profiles", &caller.center_id, alumni_id)
        .await?
        .ok_or_else(alumni_not_found)?;
    require_alumni_links(&mut tx, caller, &cleaned, Some(alumni_id)).await?;
    repository::update_alumni_fields(
        &mut tx,
        &caller.center_id,
        alumni_id,
        &caller.user_id,
        &cleaned.fields(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "careers.alumni_updated",
        "alumni_profile",
        alumni_id,
        serde_json::json!({
            "status": cleaned.status,
            "graduationYear": cleaned.graduation_year,
            "contactConsent": cleaned.contact_consent,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_alumni_or_404(pool, caller, alumni_id).await
}

/// Only an inactive or opted-out profile may be
/// removed; an active alumnus stays in the registry.
pub async fn delete_alumni(
    pool: &PgPool,
    caller: &Caller,
    alumni_id: &str,
) -> Result<(), ApiError> {
    require_staff(caller)?;
    if !valid_uuid(alumni_id) {
        return Err(alumni_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_row(&mut tx, "alumni_profiles", &caller.center_id, alumni_id)
        .await?
        .ok_or_else(alumni_not_found)?;
    if locked.status == "active" {
        return Err(alumni_invalid_transition(&locked.status));
    }
    repository::soft_delete_row(
        &mut tx,
        "alumni_profiles",
        &caller.center_id,
        alumni_id,
        &caller.user_id,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "careers.alumni_deleted",
        "alumni_profile",
        alumni_id,
        serde_json::json!({ "status": locked.status }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Job postings
// ---------------------------------------------------------------------

/// Validated posting input from the handler DTO.
pub struct JobInput {
    pub employer_name: String,
    pub title: String,
    pub description: String,
    pub location: Option<String>,
    pub employment_type: Option<String>,
    pub experience_level: Option<String>,
    pub salary_min_vnd: Option<i64>,
    pub salary_max_vnd: Option<i64>,
    pub openings: Option<i32>,
    pub application_deadline: Option<String>,
    pub contact_email: Option<String>,
    pub application_url: Option<String>,
}

struct CleanedJob {
    employer_name: String,
    title: String,
    description: String,
    location: Option<String>,
    employment_type: String,
    experience_level: String,
    salary_min_vnd: Option<i64>,
    salary_max_vnd: Option<i64>,
    openings: i32,
    application_deadline: Option<String>,
    contact_email: Option<String>,
    application_url: Option<String>,
}

fn clean_job(input: JobInput) -> Result<CleanedJob, ApiError> {
    let employment_type = input
        .employment_type
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or("full_time")
        .to_string();
    if !EMPLOYMENT_TYPES.contains(&employment_type.as_str()) {
        return Err(ApiError::validation(
            "employmentType must be full_time, part_time, internship, freelance or contract.",
        ));
    }
    let experience_level = input
        .experience_level
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or("any")
        .to_string();
    if !EXPERIENCE_LEVELS.contains(&experience_level.as_str()) {
        return Err(ApiError::validation(
            "experienceLevel must be entry, junior, mid, senior or any.",
        ));
    }
    if input.salary_min_vnd.is_some_and(|value| value < 0)
        || input.salary_max_vnd.is_some_and(|value| value < 0)
    {
        return Err(ApiError::validation(
            "salaryMinVnd and salaryMaxVnd must not be negative.",
        ));
    }
    if let (Some(min), Some(max)) = (input.salary_min_vnd, input.salary_max_vnd) {
        if max < min {
            return Err(ApiError::validation(
                "salaryMaxVnd must not be below salaryMinVnd.",
            ));
        }
    }
    let openings = input.openings.unwrap_or(1);
    if !(1..=1000).contains(&openings) {
        return Err(ApiError::validation("openings must be 1-1000."));
    }
    let application_deadline = clean_optional(
        input.application_deadline,
        10,
        "applicationDeadline must be a YYYY-MM-DD date.",
    )?;
    if application_deadline
        .as_deref()
        .is_some_and(|raw| !valid_date(raw))
    {
        return Err(ApiError::validation(
            "applicationDeadline must be a YYYY-MM-DD date.",
        ));
    }
    let application_url = clean_optional(
        input.application_url,
        1000,
        "applicationUrl must be at most 1000 characters.",
    )?;
    if application_url
        .as_deref()
        .is_some_and(|raw| !raw.starts_with("https://"))
    {
        return Err(ApiError::validation(
            "applicationUrl must start with https://.",
        ));
    }
    Ok(CleanedJob {
        employer_name: clean_required(
            &input.employer_name,
            200,
            "employerName must be 1-200 characters.",
        )?,
        title: clean_required(&input.title, 200, "title must be 1-200 characters.")?,
        description: clean_required(
            &input.description,
            10000,
            "description must be 1-10000 characters.",
        )?,
        location: clean_optional(
            input.location,
            200,
            "location must be at most 200 characters.",
        )?,
        employment_type,
        experience_level,
        salary_min_vnd: input.salary_min_vnd,
        salary_max_vnd: input.salary_max_vnd,
        openings,
        application_deadline,
        contact_email: clean_email(input.contact_email, "contactEmail is invalid.")?,
        application_url,
    })
}

impl CleanedJob {
    fn fields(&self) -> JobFields<'_> {
        JobFields {
            employer_name: &self.employer_name,
            title: &self.title,
            description: &self.description,
            location: self.location.as_deref(),
            employment_type: &self.employment_type,
            experience_level: &self.experience_level,
            salary_min_vnd: self.salary_min_vnd,
            salary_max_vnd: self.salary_max_vnd,
            openings: self.openings,
            application_deadline: self.application_deadline.as_deref(),
            contact_email: self.contact_email.as_deref(),
            application_url: self.application_url.as_deref(),
        }
    }
}

async fn fetch_job_or_404(
    pool: &PgPool,
    caller: &Caller,
    job_id: &str,
) -> Result<JobRow, ApiError> {
    if !valid_uuid(job_id) {
        return Err(job_not_found());
    }
    // A student who is not also staff sees published
    // postings only; a draft reads as missing.
    let published_only = !caller.is_staff();
    repository::fetch_job(pool, &caller.center_id, job_id, published_only)
        .await?
        .ok_or_else(job_not_found)
}

/// Job list query, already split by the handler.
pub struct JobListQuery<'a> {
    pub status: Option<&'a str>,
    pub employment_type: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_jobs(
    pool: &PgPool,
    caller: &Caller,
    query: JobListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<JobRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if JOB_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be draft, published or closed.",
            ));
        }
    };
    let employment_type = match query.employment_type {
        None => None,
        Some(raw) if EMPLOYMENT_TYPES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "employmentType must be full_time, part_time, internship, freelance or contract.",
            ));
        }
    };
    let search = query.search.map(str::trim).filter(|raw| !raw.is_empty());
    repository::list_jobs(
        pool,
        &caller.center_id,
        &JobFilter {
            status,
            employment_type,
            search,
            published_only: !caller.is_staff(),
        },
        limit,
        offset,
    )
    .await
}

pub async fn get_job(pool: &PgPool, caller: &Caller, job_id: &str) -> Result<JobRow, ApiError> {
    require_reader(caller)?;
    fetch_job_or_404(pool, caller, job_id).await
}

pub async fn create_job(
    pool: &PgPool,
    caller: &Caller,
    input: JobInput,
) -> Result<JobRow, ApiError> {
    require_staff(caller)?;
    let cleaned = clean_job(input)?;
    let mut tx = pool.begin().await?;
    let job_id = repository::insert_job(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &cleaned.fields(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "careers.job_created",
        "job_posting",
        &job_id,
        serde_json::json!({
            "status": "draft",
            "employmentType": cleaned.employment_type,
            "experienceLevel": cleaned.experience_level,
            "openings": cleaned.openings,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_job_or_404(pool, caller, &job_id).await
}

pub async fn update_job(
    pool: &PgPool,
    caller: &Caller,
    job_id: &str,
    input: JobInput,
) -> Result<JobRow, ApiError> {
    require_staff(caller)?;
    let cleaned = clean_job(input)?;
    if !valid_uuid(job_id) {
        return Err(job_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_row(&mut tx, "job_postings", &caller.center_id, job_id)
        .await?
        .ok_or_else(job_not_found)?;
    if locked.status == "closed" {
        return Err(job_locked(&locked.status));
    }
    repository::update_job_fields(
        &mut tx,
        &caller.center_id,
        job_id,
        &caller.user_id,
        &cleaned.fields(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "careers.job_updated",
        "job_posting",
        job_id,
        serde_json::json!({
            "status": locked.status,
            "employmentType": cleaned.employment_type,
            "experienceLevel": cleaned.experience_level,
            "openings": cleaned.openings,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_job_or_404(pool, caller, job_id).await
}

/// Publish a draft, or close a published posting.
/// A closed posting is final.
pub async fn transition_job(
    pool: &PgPool,
    caller: &Caller,
    job_id: &str,
    action: &str,
) -> Result<JobRow, ApiError> {
    require_staff(caller)?;
    if !valid_uuid(job_id) {
        return Err(job_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_row(&mut tx, "job_postings", &caller.center_id, job_id)
        .await?
        .ok_or_else(job_not_found)?;
    let allowed = match action {
        "publish" => locked.status == "draft",
        "close" => locked.status == "published",
        _ => false,
    };
    if !allowed {
        return Err(job_invalid_transition(&locked.status));
    }
    if action == "publish" {
        repository::publish_job(&mut tx, &caller.center_id, job_id, &caller.user_id).await?;
    } else {
        repository::close_job(&mut tx, &caller.center_id, job_id, &caller.user_id).await?;
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        if action == "publish" {
            "careers.job_published"
        } else {
            "careers.job_closed"
        },
        "job_posting",
        job_id,
        serde_json::json!({
            "fromStatus": locked.status,
            "status": if action == "publish" { "published" } else { "closed" },
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_job_or_404(pool, caller, job_id).await
}

/// Only a draft posting may be removed; published and
/// closed postings stay in the record.
pub async fn delete_job(pool: &PgPool, caller: &Caller, job_id: &str) -> Result<(), ApiError> {
    require_staff(caller)?;
    if !valid_uuid(job_id) {
        return Err(job_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_row(&mut tx, "job_postings", &caller.center_id, job_id)
        .await?
        .ok_or_else(job_not_found)?;
    if locked.status != "draft" {
        return Err(job_invalid_transition(&locked.status));
    }
    repository::soft_delete_row(
        &mut tx,
        "job_postings",
        &caller.center_id,
        job_id,
        &caller.user_id,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "careers.job_deleted",
        "job_posting",
        job_id,
        serde_json::json!({ "status": locked.status }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Applications
// ---------------------------------------------------------------------

/// Validated application input from the handler DTO.
/// Staff record an application for a named alumnus; a
/// student applies for themselves and `alumni_id` is
/// ignored (their linked profile is found by account).
pub struct ApplicationInput {
    pub job_id: String,
    pub alumni_id: Option<String>,
    pub cover_note: Option<String>,
}

async fn fetch_application_or_404(
    pool: &PgPool,
    caller: &Caller,
    application_id: &str,
) -> Result<ApplicationRow, ApiError> {
    if !valid_uuid(application_id) {
        return Err(application_not_found());
    }
    let own_user_id = if caller.is_staff() {
        None
    } else {
        Some(caller.user_id.as_str())
    };
    repository::fetch_application(pool, &caller.center_id, application_id, own_user_id)
        .await?
        .ok_or_else(application_not_found)
}

/// Application list query, already split by the handler.
pub struct ApplicationListQuery<'a> {
    pub status: Option<&'a str>,
    pub job_id: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_applications(
    pool: &PgPool,
    caller: &Caller,
    query: ApplicationListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ApplicationRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if APPLICATION_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be applied, screening, interview, offer, hired, rejected or withdrawn.",
            ));
        }
    };
    let job_id = match query.job_id {
        None => None,
        Some(raw) if valid_uuid(raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "jobId must be a job posting of this center.",
            ));
        }
    };
    let search = query.search.map(str::trim).filter(|raw| !raw.is_empty());
    repository::list_applications(
        pool,
        &caller.center_id,
        &ApplicationFilter {
            status,
            job_id,
            own_user_id: if caller.is_staff() {
                None
            } else {
                Some(caller.user_id.as_str())
            },
            search,
        },
        limit,
        offset,
    )
    .await
}

pub async fn create_application(
    pool: &PgPool,
    caller: &Caller,
    input: ApplicationInput,
) -> Result<ApplicationRow, ApiError> {
    require_reader(caller)?;
    let job_id = input.job_id.trim().to_string();
    if !valid_uuid(&job_id) {
        return Err(job_not_found());
    }
    let cover_note = clean_optional(
        input.cover_note,
        2000,
        "coverNote must be at most 2000 characters.",
    )?;
    let mut tx = pool.begin().await?;
    let job = repository::lock_job(&mut tx, &caller.center_id, &job_id)
        .await?
        .ok_or_else(job_not_found)?;
    if job.status != "published" {
        // A draft is invisible to a student, so it
        // reads as missing; staff get the transition.
        if caller.is_staff() {
            return Err(job_invalid_transition(&job.status));
        }
        return Err(job_not_found());
    }
    if job.deadline_passed {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "JOB_APPLICATION_DEADLINE_PASSED",
            "The application deadline for this job posting has passed.",
        ));
    }

    let (alumni_id, applicant_user_id, applicant_name, applicant_email) = if caller.is_staff() {
        // Staff record the application for a named
        // alumnus of this center.
        let alumni_id = clean_optional_uuid(
            input.alumni_id,
            "alumniId must be an alumni profile of this center.",
        )?
        .ok_or_else(|| {
            ApiError::validation("alumniId is required when staff record an application.")
        })?;
        let contact = repository::alumni_contact(&mut tx, &caller.center_id, &alumni_id)
            .await?
            .ok_or_else(alumni_not_found)?;
        let name = contact.full_name;
        let email = contact.email;
        let linked_user = contact.user_id;
        (Some(alumni_id), linked_user, name, email)
    } else {
        // A student applies for themselves; their
        // linked alumni profile, when registered, is
        // attached automatically.
        let (name, email) = repository::user_contact(&mut tx, &caller.center_id, &caller.user_id)
            .await?
            .ok_or_else(permission_denied)?;
        let alumni_id =
            repository::alumni_id_for_user(&mut tx, &caller.center_id, &caller.user_id).await?;
        (alumni_id, Some(caller.user_id.clone()), name, email)
    };

    let duplicate = repository::application_duplicate(
        &mut tx,
        &caller.center_id,
        &job_id,
        applicant_user_id.as_deref(),
        alumni_id.as_deref(),
    )
    .await?;
    if duplicate {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "JOB_APPLICATION_ALREADY_EXISTS",
            "An application for this job posting already exists.",
        ));
    }

    let application_id = repository::insert_application(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &ApplicationFields {
            job_id: &job_id,
            alumni_id: alumni_id.as_deref(),
            applicant_user_id: applicant_user_id.as_deref(),
            applicant_name: &applicant_name,
            applicant_email: applicant_email.as_deref(),
            cover_note: cover_note.as_deref(),
        },
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "careers.application_created",
        "job_application",
        &application_id,
        serde_json::json!({
            "jobId": job_id,
            "status": "applied",
            "recordedByStaff": caller.is_staff(),
            "hasAlumni": alumni_id.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_application_or_404(pool, caller, &application_id).await
}

/// Move one application through the funnel. Staff
/// advance or reject; a student may only withdraw
/// their own open application.
pub async fn update_application_status(
    pool: &PgPool,
    caller: &Caller,
    application_id: &str,
    status: &str,
    status_note: Option<String>,
) -> Result<ApplicationRow, ApiError> {
    require_reader(caller)?;
    if !APPLICATION_STATUSES.contains(&status) {
        return Err(ApiError::validation(
            "status must be applied, screening, interview, offer, hired, rejected or withdrawn.",
        ));
    }
    let status_note = clean_optional(
        status_note,
        2000,
        "statusNote must be at most 2000 characters.",
    )?;
    if !valid_uuid(application_id) {
        return Err(application_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_application(&mut tx, &caller.center_id, application_id)
        .await?
        .ok_or_else(application_not_found)?;
    let decided = if caller.is_staff() {
        if !staff_transition_allowed(&locked.status, status) {
            return Err(application_invalid_transition(&locked.status));
        }
        matches!(status, "hired" | "rejected")
    } else {
        // A student sees only their own application;
        // anyone else's reads as missing.
        if locked.applicant_user_id.as_deref() != Some(caller.user_id.as_str()) {
            return Err(application_not_found());
        }
        if status != "withdrawn" || !withdraw_allowed(&locked.status) {
            return Err(application_invalid_transition(&locked.status));
        }
        false
    };
    repository::update_application_status(
        &mut tx,
        &caller.center_id,
        application_id,
        &caller.user_id,
        status,
        status_note.as_deref(),
        decided,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "careers.application_status_changed",
        "job_application",
        application_id,
        serde_json::json!({
            "fromStatus": locked.status,
            "status": status,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_application_or_404(pool, caller, application_id).await
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_staff(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn funnel_moves_forward_only() {
        assert!(staff_transition_allowed("applied", "screening"));
        assert!(staff_transition_allowed("applied", "interview"));
        assert!(staff_transition_allowed("offer", "hired"));
        assert!(staff_transition_allowed("interview", "rejected"));
        assert!(!staff_transition_allowed("interview", "applied"));
        assert!(!staff_transition_allowed("hired", "rejected"));
        assert!(!staff_transition_allowed("rejected", "screening"));
        assert!(!staff_transition_allowed("withdrawn", "applied"));
        assert!(!staff_transition_allowed("applied", "withdrawn"));
        assert!(withdraw_allowed("offer"));
        assert!(!withdraw_allowed("hired"));
    }

    #[test]
    fn dates_and_salary_rules_hold() {
        assert!(valid_date("2027-02-28"));
        assert!(valid_date("2028-02-29"));
        assert!(!valid_date("2027-02-29"));
        assert!(!valid_date("2027-13-01"));
        assert!(!valid_date("15/01/2027"));
        let job = |min: Option<i64>, max: Option<i64>| JobInput {
            employer_name: "Example Company".to_string(),
            title: "Junior Developer".to_string(),
            description: "Build web applications.".to_string(),
            location: None,
            employment_type: None,
            experience_level: None,
            salary_min_vnd: min,
            salary_max_vnd: max,
            openings: None,
            application_deadline: Some("2027-03-01".to_string()),
            contact_email: None,
            application_url: None,
        };
        clean_job(job(Some(10_000_000), Some(15_000_000))).expect("salary range is valid");
        assert!(clean_job(job(Some(15_000_000), Some(10_000_000))).is_err());
        assert!(clean_job(job(Some(-1), None)).is_err());
    }

    #[test]
    fn alumni_contact_and_opt_out_rules_hold() {
        let alumni = |email: Option<&str>, status: Option<&str>| AlumniInput {
            user_id: None,
            course_id: None,
            full_name: "Alumnus Example".to_string(),
            email: email.map(str::to_string),
            phone: None,
            graduation_year: Some(2025),
            current_company: None,
            current_title: None,
            industry: None,
            city: None,
            status: status.map(str::to_string),
            contact_consent: Some(true),
            note: None,
        };
        let active = clean_alumni(alumni(Some("a@example.com"), None)).expect("active alumnus");
        assert!(active.contact_consent);
        let opted_out = clean_alumni(alumni(Some("a@example.com"), Some("opted_out")))
            .expect("opted out alumnus");
        assert!(!opted_out.contact_consent);
        assert!(clean_alumni(alumni(None, None)).is_err());
    }
}

/// Database-backed scenario tests. They are ignored
/// in the plain unit run and executed by the CI
/// `Integration (real PostgreSQL)` job against its
/// ephemeral database (`DATABASE_URL`), where startup
/// has already applied every migration. Each test
/// seeds its own center so tests stay parallel-safe.
#[cfg(test)]
mod integration_tests {
    use super::*;

    #[expect(
        clippy::struct_field_names,
        reason = "every fixture field is the id of the seeded row it names"
    )]
    struct Fixture {
        center_id: String,
        staff_id: String,
        student_id: String,
        other_student_id: String,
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

    async fn seed(pool: &PgPool) -> Fixture {
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("careers-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Careers Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [
            ("staff", "CLASS_COORDINATOR"),
            ("student", "STUDENT"),
            ("other", "STUDENT"),
        ] {
            let email = format!("{name}-{suffix}@example.com");
            let user_id = insert_id(
                pool,
                "INSERT INTO users \
                     (center_id, email, password_hash, full_name) \
                 VALUES ($1::uuid, $2, 'test-only', $3) \
                 RETURNING id::text",
                &[&center_id, &email, name],
            )
            .await;
            sqlx::query(
                "INSERT INTO user_roles (user_id, role_id) \
                 SELECT $1::uuid, id FROM roles WHERE code = $2",
            )
            .bind(&user_id)
            .bind(role)
            .execute(pool)
            .await
            .expect("seed role");
            user_ids.push(user_id);
        }
        Fixture {
            center_id,
            staff_id: user_ids[0].clone(),
            student_id: user_ids[1].clone(),
            other_student_id: user_ids[2].clone(),
        }
    }

    fn staff(fixture: &Fixture) -> Caller {
        Caller {
            user_id: fixture.staff_id.clone(),
            center_id: fixture.center_id.clone(),
            roles: vec!["CLASS_COORDINATOR".to_string()],
        }
    }

    fn student(fixture: &Fixture) -> Caller {
        Caller {
            user_id: fixture.student_id.clone(),
            center_id: fixture.center_id.clone(),
            roles: vec!["STUDENT".to_string()],
        }
    }

    fn alumni_input(fixture: &Fixture) -> AlumniInput {
        AlumniInput {
            user_id: Some(fixture.student_id.clone()),
            course_id: None,
            full_name: "Alumnus Example".to_string(),
            email: Some("alumnus@example.com".to_string()),
            phone: None,
            graduation_year: Some(2025),
            current_company: Some("Example Company".to_string()),
            current_title: Some("Developer".to_string()),
            industry: None,
            city: None,
            status: None,
            contact_consent: Some(true),
            note: None,
        }
    }

    fn job_input() -> JobInput {
        JobInput {
            employer_name: "Example Company".to_string(),
            title: "Junior Developer".to_string(),
            description: "Build web applications.".to_string(),
            location: Some("Ho Chi Minh City".to_string()),
            employment_type: Some("full_time".to_string()),
            experience_level: Some("junior".to_string()),
            salary_min_vnd: Some(10_000_000),
            salary_max_vnd: Some(15_000_000),
            openings: Some(2),
            application_deadline: None,
            contact_email: None,
            application_url: None,
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn alumni_job_and_application_funnel() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let staff = staff(&fixture);
        let student = student(&fixture);

        let alumnus = create_alumni(&pool, &staff, alumni_input(&fixture))
            .await
            .expect("create alumnus");
        assert_eq!(alumnus.status, "active");
        assert!(alumnus.contact_consent);

        // The same learner account cannot be registered
        // twice in the center.
        let duplicate = create_alumni(&pool, &staff, alumni_input(&fixture))
            .await
            .expect_err("duplicate alumnus must be refused");
        assert_eq!(duplicate.code, "ALUMNI_ALREADY_EXISTS");

        // A student never reads the alumni registry.
        let denied = list_alumni(
            &pool,
            &student,
            AlumniListQuery {
                status: None,
                graduation_year: None,
                search: None,
            },
            20,
            0,
        )
        .await
        .expect_err("student cannot read alumni");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let job = create_job(&pool, &staff, job_input())
            .await
            .expect("create draft job");
        assert_eq!(job.status, "draft");

        // A draft is invisible to the student and
        // cannot take applications.
        let hidden = get_job(&pool, &student, &job.id)
            .await
            .expect_err("draft hidden from student");
        assert_eq!(hidden.code, "JOB_POSTING_NOT_FOUND");

        let published = transition_job(&pool, &staff, &job.id, "publish")
            .await
            .expect("publish job");
        assert_eq!(published.status, "published");
        assert!(published.published_at.is_some());

        let application = create_application(
            &pool,
            &student,
            ApplicationInput {
                job_id: job.id.clone(),
                alumni_id: None,
                cover_note: Some("I finished the web course.".to_string()),
            },
        )
        .await
        .expect("student applies");
        assert_eq!(application.status, "applied");
        // The linked alumni profile was attached.
        assert_eq!(application.alumni_id.as_deref(), Some(alumnus.id.as_str()));

        let again = create_application(
            &pool,
            &student,
            ApplicationInput {
                job_id: job.id.clone(),
                alumni_id: None,
                cover_note: None,
            },
        )
        .await
        .expect_err("second application must be refused");
        assert_eq!(again.code, "JOB_APPLICATION_ALREADY_EXISTS");

        // The funnel moves forward, never backwards.
        let screening =
            update_application_status(&pool, &staff, &application.id, "screening", None)
                .await
                .expect("move to screening");
        assert_eq!(screening.status, "screening");
        let backwards = update_application_status(&pool, &staff, &application.id, "applied", None)
            .await
            .expect_err("backwards move must be refused");
        assert_eq!(backwards.code, "JOB_APPLICATION_INVALID_TRANSITION");

        // Another student cannot withdraw it; the owner
        // can, then may apply again.
        let other = Caller {
            user_id: fixture.other_student_id.clone(),
            center_id: fixture.center_id.clone(),
            roles: vec!["STUDENT".to_string()],
        };
        let foreign = update_application_status(&pool, &other, &application.id, "withdrawn", None)
            .await
            .expect_err("foreign application hidden");
        assert_eq!(foreign.code, "JOB_APPLICATION_NOT_FOUND");
        let withdrawn =
            update_application_status(&pool, &student, &application.id, "withdrawn", None)
                .await
                .expect("owner withdraws");
        assert_eq!(withdrawn.status, "withdrawn");
        let reapplied = create_application(
            &pool,
            &student,
            ApplicationInput {
                job_id: job.id.clone(),
                alumni_id: None,
                cover_note: None,
            },
        )
        .await
        .expect("re-apply after withdraw");
        let hired = update_application_status(
            &pool,
            &staff,
            &reapplied.id,
            "hired",
            Some("Employer confirmed the offer.".to_string()),
        )
        .await
        .expect("mark hired");
        assert_eq!(hired.status, "hired");
        assert!(hired.decided_at.is_some());

        let closed = transition_job(&pool, &staff, &job.id, "close")
            .await
            .expect("close job");
        assert_eq!(closed.status, "closed");
        let locked = update_job(&pool, &staff, &job.id, job_input())
            .await
            .expect_err("closed job is locked");
        assert_eq!(locked.code, "JOB_POSTING_LOCKED");

        let summary = summary(&pool, &staff).await.expect("summary");
        assert_eq!(summary.alumni_total, 1);
        assert_eq!(summary.jobs_closed, 1);
        assert_eq!(summary.applications_hired, 1);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn foreign_center_is_hidden_and_staff_records_for_alumnus() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let staff = staff(&fixture);

        let alumnus = create_alumni(&pool, &staff, alumni_input(&fixture))
            .await
            .expect("create alumnus");
        let job = create_job(&pool, &staff, job_input())
            .await
            .expect("create job");
        transition_job(&pool, &staff, &job.id, "publish")
            .await
            .expect("publish job");

        // Staff record an application for the alumnus.
        let application = create_application(
            &pool,
            &staff,
            ApplicationInput {
                job_id: job.id.clone(),
                alumni_id: Some(alumnus.id.clone()),
                cover_note: None,
            },
        )
        .await
        .expect("staff records application");
        assert_eq!(application.applicant_name, "Alumnus Example");

        let foreign = Caller {
            user_id: other.staff_id.clone(),
            center_id: other.center_id.clone(),
            roles: vec!["CLASS_COORDINATOR".to_string()],
        };
        let hidden = get_job(&pool, &foreign, &job.id)
            .await
            .expect_err("foreign job must read as missing");
        assert_eq!(hidden.code, "JOB_POSTING_NOT_FOUND");
        let hidden_alumnus = get_alumni(&pool, &foreign, &alumnus.id)
            .await
            .expect_err("foreign alumnus must read as missing");
        assert_eq!(hidden_alumnus.code, "ALUMNI_NOT_FOUND");
    }
}
