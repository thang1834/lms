//! SQL repository for careers and alumni (phase 9,
//! feature 46): every query is scoped by the caller's
//! `center_id`, a student-scoped read narrows to
//! published postings and own applications, and
//! writes run inside the service transaction together
//! with their audit rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// One alumni profile with its linked names.
#[derive(Debug)]
pub struct AlumniRow {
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
    pub status: String,
    pub contact_consent: bool,
    pub note: Option<String>,
    pub application_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// One job posting with its application count.
#[derive(Debug)]
pub struct JobRow {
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
    pub status: String,
    pub published_at: Option<String>,
    pub closed_at: Option<String>,
    pub application_count: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One application with its posting and alumnus.
#[derive(Debug)]
pub struct ApplicationRow {
    pub id: String,
    pub job_id: String,
    pub job_title: Option<String>,
    pub employer_name: Option<String>,
    pub alumni_id: Option<String>,
    pub applicant_user_id: Option<String>,
    pub applicant_name: String,
    pub applicant_email: Option<String>,
    pub cover_note: Option<String>,
    pub status: String,
    pub status_note: Option<String>,
    pub decided_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Careers counts for the staff summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub alumni_total: i64,
    pub alumni_active: i64,
    pub alumni_employed: i64,
    pub jobs_draft: i64,
    pub jobs_published: i64,
    pub jobs_closed: i64,
    pub jobs_closing_soon: i64,
    pub applications_total: i64,
    pub applications_open: i64,
    pub applications_hired: i64,
}

/// Facts the service needs under a row lock.
pub struct LockedRow {
    pub status: String,
}

/// Escapes LIKE wildcards in a search keyword.
pub fn escape_like(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

fn search_pattern(search: Option<&str>) -> Option<String> {
    search.map(|raw| format!("%{}%", escape_like(raw.trim())))
}

// ---------------------------------------------------------------------
// Alumni
// ---------------------------------------------------------------------

const ALUMNI_COLUMNS: &str = "a.id::text AS id, \
     a.user_id::text AS user_id, \
     learner.full_name AS user_name, \
     a.course_id::text AS course_id, \
     course.name AS course_name, \
     a.full_name, a.email, a.phone, \
     a.graduation_year, a.current_company, \
     a.current_title, a.industry, a.city, \
     a.status, a.contact_consent, a.note, \
     (SELECT count(*) FROM job_applications ja \
      WHERE ja.alumni_id = a.id \
        AND ja.deleted_at IS NULL) AS application_count, \
     a.created_at::text AS created_at, \
     a.updated_at::text AS updated_at";

const ALUMNI_FROM: &str = "FROM alumni_profiles a \
     LEFT JOIN users learner ON learner.id = a.user_id \
     LEFT JOIN courses course ON course.id = a.course_id";

fn alumni_from_row(row: &sqlx::postgres::PgRow) -> Result<AlumniRow, ApiError> {
    Ok(AlumniRow {
        id: row.try_get("id")?,
        user_id: row.try_get("user_id")?,
        user_name: row.try_get("user_name")?,
        course_id: row.try_get("course_id")?,
        course_name: row.try_get("course_name")?,
        full_name: row.try_get("full_name")?,
        email: row.try_get("email")?,
        phone: row.try_get("phone")?,
        graduation_year: row.try_get("graduation_year")?,
        current_company: row.try_get("current_company")?,
        current_title: row.try_get("current_title")?,
        industry: row.try_get("industry")?,
        city: row.try_get("city")?,
        status: row.try_get("status")?,
        contact_consent: row.try_get("contact_consent")?,
        note: row.try_get("note")?,
        application_count: row.try_get("application_count")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Alumni list filters, already validated.
pub struct AlumniFilter<'a> {
    pub status: Option<&'a str>,
    pub graduation_year: Option<i32>,
    pub search: Option<&'a str>,
}

const ALUMNI_WHERE: &str = "a.center_id = $1::uuid \
     AND a.deleted_at IS NULL \
     AND ($2::text IS NULL OR a.status = $2) \
     AND ($3::integer IS NULL OR a.graduation_year = $3) \
     AND ($4::text IS NULL \
          OR a.full_name ILIKE $4 ESCAPE '\\' \
          OR a.email ILIKE $4 ESCAPE '\\' \
          OR a.phone ILIKE $4 ESCAPE '\\' \
          OR a.current_company ILIKE $4 ESCAPE '\\' \
          OR a.current_title ILIKE $4 ESCAPE '\\')";

pub async fn list_alumni(
    pool: &PgPool,
    center_id: &str,
    filter: &AlumniFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<AlumniRow>, i64), ApiError> {
    let pattern = search_pattern(filter.search);
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM alumni_profiles a WHERE {ALUMNI_WHERE}"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.graduation_year)
    .bind(pattern.as_deref())
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ALUMNI_COLUMNS} {ALUMNI_FROM} \
         WHERE {ALUMNI_WHERE} \
         ORDER BY a.graduation_year DESC NULLS LAST, \
                  a.full_name, a.id \
         LIMIT $5 OFFSET $6"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.graduation_year)
    .bind(pattern.as_deref())
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let alumni = rows.iter().map(alumni_from_row).collect::<Result<_, _>>()?;
    Ok((alumni, total))
}

pub async fn fetch_alumni(
    pool: &PgPool,
    center_id: &str,
    alumni_id: &str,
) -> Result<Option<AlumniRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ALUMNI_COLUMNS} {ALUMNI_FROM} \
         WHERE a.id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL"
    )))
    .bind(alumni_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(alumni_from_row).transpose()
}

/// The live alumni profile linked to a learner account,
/// if the center has registered one.
pub async fn alumni_id_for_user(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
) -> Result<Option<String>, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "SELECT id::text FROM alumni_profiles \
         WHERE center_id = $1::uuid AND user_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(id)
}

/// Validated alumni fields, ready to bind.
pub struct AlumniFields<'a> {
    pub user_id: Option<&'a str>,
    pub course_id: Option<&'a str>,
    pub full_name: &'a str,
    pub email: Option<&'a str>,
    pub phone: Option<&'a str>,
    pub graduation_year: Option<i32>,
    pub current_company: Option<&'a str>,
    pub current_title: Option<&'a str>,
    pub industry: Option<&'a str>,
    pub city: Option<&'a str>,
    pub status: &'a str,
    pub contact_consent: bool,
    pub note: Option<&'a str>,
}

pub async fn insert_alumni(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &AlumniFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO alumni_profiles \
             (center_id, user_id, course_id, full_name, \
              email, phone, graduation_year, \
              current_company, current_title, industry, \
              city, status, contact_consent, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, \
                 $7, $8, $9, $10, $11, $12, $13, $14, \
                 $15::uuid, $15::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.user_id)
    .bind(fields.course_id)
    .bind(fields.full_name)
    .bind(fields.email)
    .bind(fields.phone)
    .bind(fields.graduation_year)
    .bind(fields.current_company)
    .bind(fields.current_title)
    .bind(fields.industry)
    .bind(fields.city)
    .bind(fields.status)
    .bind(fields.contact_consent)
    .bind(fields.note)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_alumni_fields(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    alumni_id: &str,
    user_id: &str,
    fields: &AlumniFields<'_>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE alumni_profiles \
         SET user_id = $3::uuid, course_id = $4::uuid, \
             full_name = $5, email = $6, phone = $7, \
             graduation_year = $8, current_company = $9, \
             current_title = $10, industry = $11, \
             city = $12, status = $13, \
             contact_consent = $14, note = $15, \
             updated_at = now(), updated_by = $16::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(alumni_id)
    .bind(center_id)
    .bind(fields.user_id)
    .bind(fields.course_id)
    .bind(fields.full_name)
    .bind(fields.email)
    .bind(fields.phone)
    .bind(fields.graduation_year)
    .bind(fields.current_company)
    .bind(fields.current_title)
    .bind(fields.industry)
    .bind(fields.city)
    .bind(fields.status)
    .bind(fields.contact_consent)
    .bind(fields.note)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Job postings
// ---------------------------------------------------------------------

const JOB_COLUMNS: &str = "j.id::text AS id, \
     j.employer_name, j.title, j.description, \
     j.location, j.employment_type, \
     j.experience_level, j.salary_min_vnd, \
     j.salary_max_vnd, j.openings, \
     j.application_deadline::text AS application_deadline, \
     j.contact_email, j.application_url, j.status, \
     j.published_at::text AS published_at, \
     j.closed_at::text AS closed_at, \
     (SELECT count(*) FROM job_applications ja \
      WHERE ja.job_id = j.id \
        AND ja.deleted_at IS NULL \
        AND ja.status <> 'withdrawn') AS application_count, \
     creator.full_name AS created_by_name, \
     j.created_at::text AS created_at, \
     j.updated_at::text AS updated_at";

const JOB_FROM: &str = "FROM job_postings j \
     LEFT JOIN users creator ON creator.id = j.created_by";

fn job_from_row(row: &sqlx::postgres::PgRow) -> Result<JobRow, ApiError> {
    Ok(JobRow {
        id: row.try_get("id")?,
        employer_name: row.try_get("employer_name")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        location: row.try_get("location")?,
        employment_type: row.try_get("employment_type")?,
        experience_level: row.try_get("experience_level")?,
        salary_min_vnd: row.try_get("salary_min_vnd")?,
        salary_max_vnd: row.try_get("salary_max_vnd")?,
        openings: row.try_get("openings")?,
        application_deadline: row.try_get("application_deadline")?,
        contact_email: row.try_get("contact_email")?,
        application_url: row.try_get("application_url")?,
        status: row.try_get("status")?,
        published_at: row.try_get("published_at")?,
        closed_at: row.try_get("closed_at")?,
        application_count: row.try_get("application_count")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Job list filters. `published_only` narrows a
/// student-scoped read inside the query.
pub struct JobFilter<'a> {
    pub status: Option<&'a str>,
    pub employment_type: Option<&'a str>,
    pub search: Option<&'a str>,
    pub published_only: bool,
}

const JOB_WHERE: &str = "j.center_id = $1::uuid \
     AND j.deleted_at IS NULL \
     AND ($2::text IS NULL OR j.status = $2) \
     AND ($3::text IS NULL OR j.employment_type = $3) \
     AND (NOT $4 OR j.status = 'published') \
     AND ($5::text IS NULL \
          OR j.title ILIKE $5 ESCAPE '\\' \
          OR j.employer_name ILIKE $5 ESCAPE '\\' \
          OR j.location ILIKE $5 ESCAPE '\\')";

pub async fn list_jobs(
    pool: &PgPool,
    center_id: &str,
    filter: &JobFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<JobRow>, i64), ApiError> {
    let pattern = search_pattern(filter.search);
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM job_postings j WHERE {JOB_WHERE}"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.employment_type)
    .bind(filter.published_only)
    .bind(pattern.as_deref())
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {JOB_COLUMNS} {JOB_FROM} \
         WHERE {JOB_WHERE} \
         ORDER BY CASE j.status WHEN 'published' THEN 0 \
                  WHEN 'draft' THEN 1 ELSE 2 END, \
                  j.application_deadline NULLS LAST, \
                  j.created_at DESC, j.id \
         LIMIT $6 OFFSET $7"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.employment_type)
    .bind(filter.published_only)
    .bind(pattern.as_deref())
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let jobs = rows.iter().map(job_from_row).collect::<Result<_, _>>()?;
    Ok((jobs, total))
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the published-only scope flag is the one boolean read fact"
)]
pub async fn fetch_job(
    pool: &PgPool,
    center_id: &str,
    job_id: &str,
    published_only: bool,
) -> Result<Option<JobRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {JOB_COLUMNS} {JOB_FROM} \
         WHERE j.id = $1::uuid AND j.center_id = $2::uuid \
           AND j.deleted_at IS NULL \
           AND (NOT $3 OR j.status = 'published')"
    )))
    .bind(job_id)
    .bind(center_id)
    .bind(published_only)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(job_from_row).transpose()
}

/// Validated posting fields, ready to bind.
pub struct JobFields<'a> {
    pub employer_name: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub location: Option<&'a str>,
    pub employment_type: &'a str,
    pub experience_level: &'a str,
    pub salary_min_vnd: Option<i64>,
    pub salary_max_vnd: Option<i64>,
    pub openings: i32,
    pub application_deadline: Option<&'a str>,
    pub contact_email: Option<&'a str>,
    pub application_url: Option<&'a str>,
}

pub async fn insert_job(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &JobFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO job_postings \
             (center_id, employer_name, title, description, \
              location, employment_type, experience_level, \
              salary_min_vnd, salary_max_vnd, openings, \
              application_deadline, contact_email, \
              application_url, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, $9, \
                 $10, $11::date, $12, $13, \
                 $14::uuid, $14::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.employer_name)
    .bind(fields.title)
    .bind(fields.description)
    .bind(fields.location)
    .bind(fields.employment_type)
    .bind(fields.experience_level)
    .bind(fields.salary_min_vnd)
    .bind(fields.salary_max_vnd)
    .bind(fields.openings)
    .bind(fields.application_deadline)
    .bind(fields.contact_email)
    .bind(fields.application_url)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_job_fields(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    job_id: &str,
    user_id: &str,
    fields: &JobFields<'_>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE job_postings \
         SET employer_name = $3, title = $4, \
             description = $5, location = $6, \
             employment_type = $7, experience_level = $8, \
             salary_min_vnd = $9, salary_max_vnd = $10, \
             openings = $11, \
             application_deadline = $12::date, \
             contact_email = $13, application_url = $14, \
             updated_at = now(), updated_by = $15::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(job_id)
    .bind(center_id)
    .bind(fields.employer_name)
    .bind(fields.title)
    .bind(fields.description)
    .bind(fields.location)
    .bind(fields.employment_type)
    .bind(fields.experience_level)
    .bind(fields.salary_min_vnd)
    .bind(fields.salary_max_vnd)
    .bind(fields.openings)
    .bind(fields.application_deadline)
    .bind(fields.contact_email)
    .bind(fields.application_url)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn publish_job(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    job_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE job_postings \
         SET status = 'published', published_at = now(), \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(job_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn close_job(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    job_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE job_postings \
         SET status = 'closed', closed_by = $3::uuid, \
             closed_at = now(), updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(job_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Applications
// ---------------------------------------------------------------------

const APPLICATION_COLUMNS: &str = "ja.id::text AS id, \
     ja.job_id::text AS job_id, \
     job.title AS job_title, \
     job.employer_name AS employer_name, \
     ja.alumni_id::text AS alumni_id, \
     ja.applicant_user_id::text AS applicant_user_id, \
     ja.applicant_name, ja.applicant_email, \
     ja.cover_note, ja.status, ja.status_note, \
     ja.decided_at::text AS decided_at, \
     ja.created_at::text AS created_at, \
     ja.updated_at::text AS updated_at";

const APPLICATION_FROM: &str = "FROM job_applications ja \
     LEFT JOIN job_postings job ON job.id = ja.job_id";

fn application_from_row(row: &sqlx::postgres::PgRow) -> Result<ApplicationRow, ApiError> {
    Ok(ApplicationRow {
        id: row.try_get("id")?,
        job_id: row.try_get("job_id")?,
        job_title: row.try_get("job_title")?,
        employer_name: row.try_get("employer_name")?,
        alumni_id: row.try_get("alumni_id")?,
        applicant_user_id: row.try_get("applicant_user_id")?,
        applicant_name: row.try_get("applicant_name")?,
        applicant_email: row.try_get("applicant_email")?,
        cover_note: row.try_get("cover_note")?,
        status: row.try_get("status")?,
        status_note: row.try_get("status_note")?,
        decided_at: row.try_get("decided_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Application list filters. `own_user_id` narrows a
/// student-scoped read to their own applications.
pub struct ApplicationFilter<'a> {
    pub status: Option<&'a str>,
    pub job_id: Option<&'a str>,
    pub own_user_id: Option<&'a str>,
    pub search: Option<&'a str>,
}

const APPLICATION_WHERE: &str = "ja.center_id = $1::uuid \
     AND ja.deleted_at IS NULL \
     AND ($2::text IS NULL OR ja.status = $2) \
     AND ($3::uuid IS NULL OR ja.job_id = $3::uuid) \
     AND ($4::uuid IS NULL \
          OR ja.applicant_user_id = $4::uuid) \
     AND ($5::text IS NULL \
          OR ja.applicant_name ILIKE $5 ESCAPE '\\' \
          OR ja.applicant_email ILIKE $5 ESCAPE '\\')";

pub async fn list_applications(
    pool: &PgPool,
    center_id: &str,
    filter: &ApplicationFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ApplicationRow>, i64), ApiError> {
    let pattern = search_pattern(filter.search);
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM job_applications ja \
         WHERE {APPLICATION_WHERE}"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.job_id)
    .bind(filter.own_user_id)
    .bind(pattern.as_deref())
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {APPLICATION_COLUMNS} {APPLICATION_FROM} \
         WHERE {APPLICATION_WHERE} \
         ORDER BY CASE ja.status \
                  WHEN 'applied' THEN 0 \
                  WHEN 'screening' THEN 1 \
                  WHEN 'interview' THEN 2 \
                  WHEN 'offer' THEN 3 \
                  WHEN 'hired' THEN 4 ELSE 5 END, \
                  ja.created_at DESC, ja.id \
         LIMIT $6 OFFSET $7"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.job_id)
    .bind(filter.own_user_id)
    .bind(pattern.as_deref())
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let applications = rows
        .iter()
        .map(application_from_row)
        .collect::<Result<_, _>>()?;
    Ok((applications, total))
}

pub async fn fetch_application(
    pool: &PgPool,
    center_id: &str,
    application_id: &str,
    own_user_id: Option<&str>,
) -> Result<Option<ApplicationRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {APPLICATION_COLUMNS} {APPLICATION_FROM} \
         WHERE ja.id = $1::uuid AND ja.center_id = $2::uuid \
           AND ja.deleted_at IS NULL \
           AND ($3::uuid IS NULL \
                OR ja.applicant_user_id = $3::uuid)"
    )))
    .bind(application_id)
    .bind(center_id)
    .bind(own_user_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(application_from_row).transpose()
}

/// Validated application fields, ready to bind.
pub struct ApplicationFields<'a> {
    pub job_id: &'a str,
    pub alumni_id: Option<&'a str>,
    pub applicant_user_id: Option<&'a str>,
    pub applicant_name: &'a str,
    pub applicant_email: Option<&'a str>,
    pub cover_note: Option<&'a str>,
}

pub async fn insert_application(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &ApplicationFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO job_applications \
             (center_id, job_id, alumni_id, \
              applicant_user_id, applicant_name, \
              applicant_email, cover_note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, \
                 $5, $6, $7, $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.job_id)
    .bind(fields.alumni_id)
    .bind(fields.applicant_user_id)
    .bind(fields.applicant_name)
    .bind(fields.applicant_email)
    .bind(fields.cover_note)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the decided flag is the one boolean transition fact"
)]
pub async fn update_application_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    application_id: &str,
    user_id: &str,
    status: &str,
    status_note: Option<&str>,
    decided: bool,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE job_applications \
         SET status = $3, status_note = $4, \
             decided_by = CASE WHEN $5 THEN $6::uuid \
                               ELSE decided_by END, \
             decided_at = CASE WHEN $5 THEN now() \
                               ELSE decided_at END, \
             updated_at = now(), updated_by = $6::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(application_id)
    .bind(center_id)
    .bind(status)
    .bind(status_note)
    .bind(decided)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Shared lookups, locks, summary, audit
// ---------------------------------------------------------------------

/// Locks one live row of a careers table. The table
/// name is a closed internal set, never client input.
pub async fn lock_row(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    table: &str,
    center_id: &str,
    row_id: &str,
) -> Result<Option<LockedRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT status FROM {table} \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE"
    )))
    .bind(row_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedRow {
            status: row.try_get("status")?,
        })),
        None => Ok(None),
    }
}

pub async fn soft_delete_row(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    table: &str,
    center_id: &str,
    row_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE {table} \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL"
    )))
    .bind(row_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Whether a live course exists in the center.
pub async fn course_exists(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    course_id: &str,
) -> Result<bool, ApiError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM courses \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL)",
    )
    .bind(course_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(exists)
}

/// Whether an active learner account exists in the
/// center (the alumni link target).
pub async fn student_exists(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
) -> Result<bool, ApiError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id \
             WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
               AND u.status = 'active' \
               AND r.code = 'STUDENT')",
    )
    .bind(user_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(exists)
}

/// Name and email of an account in the center, for
/// the application snapshot.
pub async fn user_contact(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
) -> Result<Option<(String, Option<String>)>, ApiError> {
    let row = sqlx::query(
        "SELECT full_name, email FROM users \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(user_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some((row.try_get("full_name")?, row.try_get("email")?))),
        None => Ok(None),
    }
}

/// Whether another live alumni profile already uses
/// this email or learner account in the center.
pub async fn alumni_duplicate(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    email: Option<&str>,
    user_id: Option<&str>,
    exclude_id: Option<&str>,
) -> Result<bool, ApiError> {
    let duplicate: bool = sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM alumni_profiles \
             WHERE center_id = $1::uuid \
               AND deleted_at IS NULL \
               AND ($4::uuid IS NULL OR id <> $4::uuid) \
               AND (($2::text IS NOT NULL \
                     AND lower(email) = lower($2)) \
                    OR ($3::uuid IS NOT NULL \
                        AND user_id = $3::uuid)))",
    )
    .bind(center_id)
    .bind(email)
    .bind(user_id)
    .bind(exclude_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(duplicate)
}

/// Whether a live application already exists for this
/// learner account or alumnus on the posting.
pub async fn application_duplicate(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    job_id: &str,
    applicant_user_id: Option<&str>,
    alumni_id: Option<&str>,
) -> Result<bool, ApiError> {
    let duplicate: bool = sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM job_applications \
             WHERE center_id = $1::uuid \
               AND job_id = $2::uuid \
               AND deleted_at IS NULL \
               AND status <> 'withdrawn' \
               AND (($3::uuid IS NOT NULL \
                     AND applicant_user_id = $3::uuid) \
                    OR ($4::uuid IS NOT NULL \
                        AND alumni_id = $4::uuid)))",
    )
    .bind(center_id)
    .bind(job_id)
    .bind(applicant_user_id)
    .bind(alumni_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(duplicate)
}

/// Posting facts the application flow needs under the
/// row lock: status and deadline.
pub struct LockedJob {
    pub status: String,
    pub application_deadline: Option<String>,
    pub deadline_passed: bool,
}

pub async fn lock_job(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    job_id: &str,
) -> Result<Option<LockedJob>, ApiError> {
    let row = sqlx::query(
        "SELECT status, \
                application_deadline::text \
                    AS application_deadline, \
                (application_deadline IS NOT NULL \
                 AND application_deadline \
                     < (now() AT TIME ZONE \
                        'Asia/Ho_Chi_Minh')::date) \
                    AS deadline_passed \
         FROM job_postings \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(job_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedJob {
            status: row.try_get("status")?,
            application_deadline: row.try_get("application_deadline")?,
            deadline_passed: row.try_get("deadline_passed")?,
        })),
        None => Ok(None),
    }
}

/// Application facts under the row lock, including
/// who the applicant is for the withdraw scope.
pub struct LockedApplication {
    pub status: String,
    pub applicant_user_id: Option<String>,
}

pub async fn lock_application(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    application_id: &str,
) -> Result<Option<LockedApplication>, ApiError> {
    let row = sqlx::query(
        "SELECT status, \
                applicant_user_id::text AS applicant_user_id \
         FROM job_applications \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(application_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedApplication {
            status: row.try_get("status")?,
            applicant_user_id: row.try_get("applicant_user_id")?,
        })),
        None => Ok(None),
    }
}

/// Staff summary across the three careers tables.
pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM alumni_profiles \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS alumni_total, \
           (SELECT count(*) FROM alumni_profiles \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'active') AS alumni_active, \
           (SELECT count(*) FROM alumni_profiles \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND current_company IS NOT NULL) \
               AS alumni_employed, \
           (SELECT count(*) FROM job_postings \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'draft') AS jobs_draft, \
           (SELECT count(*) FROM job_postings \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'published') AS jobs_published, \
           (SELECT count(*) FROM job_postings \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'closed') AS jobs_closed, \
           (SELECT count(*) FROM job_postings \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'published' \
              AND application_deadline IS NOT NULL \
              AND application_deadline \
                  BETWEEN (now() AT TIME ZONE \
                           'Asia/Ho_Chi_Minh')::date \
                      AND (now() AT TIME ZONE \
                           'Asia/Ho_Chi_Minh')::date + 7) \
               AS jobs_closing_soon, \
           (SELECT count(*) FROM job_applications \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) \
               AS applications_total, \
           (SELECT count(*) FROM job_applications \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status IN ('applied', 'screening', \
                             'interview', 'offer')) \
               AS applications_open, \
           (SELECT count(*) FROM job_applications \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'hired') AS applications_hired",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        alumni_total: row.try_get("alumni_total")?,
        alumni_active: row.try_get("alumni_active")?,
        alumni_employed: row.try_get("alumni_employed")?,
        jobs_draft: row.try_get("jobs_draft")?,
        jobs_published: row.try_get("jobs_published")?,
        jobs_closed: row.try_get("jobs_closed")?,
        jobs_closing_soon: row.try_get("jobs_closing_soon")?,
        applications_total: row.try_get("applications_total")?,
        applications_open: row.try_get("applications_open")?,
        applications_hired: row.try_get("applications_hired")?,
    })
}

/// Audit one write inside its transaction. Metadata
/// is status/type/year only -- never names, contact
/// details, employer, salary, notes or cover text.
pub async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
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
    .bind(center_id)
    .bind(user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Name, email and linked learner account of one
/// alumnus, for the staff-recorded application
/// snapshot.
pub struct AlumniContact {
    pub full_name: String,
    pub email: Option<String>,
    pub user_id: Option<String>,
}

pub async fn alumni_contact(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    alumni_id: &str,
) -> Result<Option<AlumniContact>, ApiError> {
    let row = sqlx::query(
        "SELECT full_name, email, user_id::text AS user_id \
         FROM alumni_profiles \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(alumni_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(AlumniContact {
            full_name: row.try_get("full_name")?,
            email: row.try_get("email")?,
            user_id: row.try_get("user_id")?,
        })),
        None => Ok(None),
    }
}
