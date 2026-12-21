//! SQL repository for landing pages and self-built
//! forms (phase 9, feature 70): every staff query
//! is scoped by the caller's `center_id`, the public
//! queries resolve the center by slug and only ever
//! return a published page, and writes run inside
//! the service transaction together with their audit
//! rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// One landing page of the caller's center, with
/// its live submission count.
#[derive(Debug)]
pub struct PageRow {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub headline: Option<String>,
    pub body: Option<String>,
    pub call_to_action_label: Option<String>,
    pub status: String,
    pub form_fields: serde_json::Value,
    pub submissions_count: i64,
    pub created_by_name: Option<String>,
    pub published_at: Option<String>,
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// The public view of one published page: only the
/// fields a visitor may see, never internal state.
#[derive(Debug)]
pub struct PublicPageRow {
    pub center_id: String,
    pub page_id: String,
    pub center_name: String,
    pub center_slug: String,
    pub slug: String,
    pub title: String,
    pub headline: Option<String>,
    pub body: Option<String>,
    pub call_to_action_label: Option<String>,
    pub form_fields: serde_json::Value,
    pub published_at: Option<String>,
}

/// One form submission of the caller's center, with
/// the slug and title of its page.
#[derive(Debug)]
pub struct SubmissionRow {
    pub id: String,
    pub landing_page_id: String,
    pub page_slug: String,
    pub page_title: String,
    pub answers: serde_json::Value,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Page and submission counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub pages_total: i64,
    pub pages_draft: i64,
    pub pages_published: i64,
    pub pages_paused: i64,
    pub pages_archived: i64,
    pub submissions_total: i64,
    pub submissions_new: i64,
    pub submissions_contacted: i64,
    pub submissions_converted: i64,
    pub submissions_rejected: i64,
    pub latest_submission_at: Option<String>,
}

/// JSONB columns are read as text and parsed here:
/// the sqlx `json` feature is not enabled in this
/// workspace, matching how other modules read JSON.
fn parse_json(raw: &str, fallback: serde_json::Value) -> serde_json::Value {
    serde_json::from_str(raw).unwrap_or(fallback)
}

const PAGE_COLUMNS: &str = "p.id::text AS id, p.slug, p.title, \
     p.headline, p.body, p.call_to_action_label, \
     p.status, p.form_fields::text AS form_fields, \
     (SELECT count(*) FROM form_submissions s \
      WHERE s.landing_page_id = p.id \
        AND s.deleted_at IS NULL) AS submissions_count, \
     creator.full_name AS created_by_name, \
     p.published_at::text AS published_at, \
     p.archived_at::text AS archived_at, \
     p.created_at::text AS created_at, \
     p.updated_at::text AS updated_at";

const PAGE_FROM: &str = "FROM landing_pages p \
     LEFT JOIN users creator ON creator.id = p.created_by";

fn page_from_row(row: &sqlx::postgres::PgRow) -> Result<PageRow, ApiError> {
    Ok(PageRow {
        id: row.try_get("id")?,
        slug: row.try_get("slug")?,
        title: row.try_get("title")?,
        headline: row.try_get("headline")?,
        body: row.try_get("body")?,
        call_to_action_label: row.try_get("call_to_action_label")?,
        status: row.try_get("status")?,
        form_fields: parse_json(
            row.try_get::<String, _>("form_fields")?.as_str(),
            serde_json::json!([]),
        ),
        submissions_count: row.try_get("submissions_count")?,
        created_by_name: row.try_get("created_by_name")?,
        published_at: row.try_get("published_at")?,
        archived_at: row.try_get("archived_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const SUBMISSION_COLUMNS: &str = "s.id::text AS id, \
     s.landing_page_id::text AS landing_page_id, \
     p.slug AS page_slug, p.title AS page_title, \
     s.answers::text AS answers, s.status, \
     s.created_at::text AS created_at, \
     s.updated_at::text AS updated_at";

const SUBMISSION_FROM: &str = "FROM form_submissions s \
     JOIN landing_pages p ON p.id = s.landing_page_id";

fn submission_from_row(row: &sqlx::postgres::PgRow) -> Result<SubmissionRow, ApiError> {
    Ok(SubmissionRow {
        id: row.try_get("id")?,
        landing_page_id: row.try_get("landing_page_id")?,
        page_slug: row.try_get("page_slug")?,
        page_title: row.try_get("page_title")?,
        answers: parse_json(
            row.try_get::<String, _>("answers")?.as_str(),
            serde_json::json!({}),
        ),
        status: row.try_get("status")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Page list filters, already validated.
pub struct PageFilter<'a> {
    pub status: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_pages(
    pool: &PgPool,
    center_id: &str,
    filter: &PageFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PageRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM landing_pages \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL \
                OR slug ILIKE '%' || $3 || '%' \
                OR title ILIKE '%' || $3 || '%')",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.search)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {PAGE_COLUMNS} {PAGE_FROM} \
         WHERE p.center_id = $1::uuid \
           AND p.deleted_at IS NULL \
           AND ($2::text IS NULL OR p.status = $2) \
           AND ($3::text IS NULL \
                OR p.slug ILIKE '%' || $3 || '%' \
                OR p.title ILIKE '%' || $3 || '%') \
         ORDER BY CASE p.status \
                      WHEN 'published' THEN 0 \
                      WHEN 'paused' THEN 1 \
                      WHEN 'draft' THEN 2 \
                      ELSE 3 END, \
                  p.slug \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.search)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let pages = rows.iter().map(page_from_row).collect::<Result<_, _>>()?;
    Ok((pages, total))
}

pub async fn fetch_page(
    pool: &PgPool,
    center_id: &str,
    page_id: &str,
) -> Result<Option<PageRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {PAGE_COLUMNS} {PAGE_FROM} \
         WHERE p.id = $1::uuid AND p.center_id = $2::uuid \
           AND p.deleted_at IS NULL"
    )))
    .bind(page_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(page_from_row).transpose()
}

pub async fn fetch_page_by_slug(
    pool: &PgPool,
    center_id: &str,
    slug: &str,
) -> Result<Option<PageRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {PAGE_COLUMNS} {PAGE_FROM} \
         WHERE p.slug = $1 AND p.center_id = $2::uuid \
           AND p.deleted_at IS NULL"
    )))
    .bind(slug)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(page_from_row).transpose()
}

/// Editable page fields, already validated. The
/// slug is set at creation and never changes, so a
/// published link stays stable.
pub struct PageFields<'a> {
    pub title: &'a str,
    pub headline: Option<&'a str>,
    pub body: Option<&'a str>,
    pub call_to_action_label: Option<&'a str>,
    pub form_fields: &'a serde_json::Value,
}

/// Inserts a draft page. Returns the raw database
/// error so the service can map the live-slug
/// unique-index race to the same conflict the
/// pre-check returns.
pub async fn insert_page(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    slug: &str,
    fields: &PageFields<'_>,
) -> Result<String, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        "INSERT INTO landing_pages \
             (center_id, slug, title, headline, body, \
              call_to_action_label, form_fields, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, \
                 $7::jsonb, $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(slug)
    .bind(fields.title)
    .bind(fields.headline)
    .bind(fields.body)
    .bind(fields.call_to_action_label)
    .bind(fields.form_fields.to_string())
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await
}

pub async fn update_page(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    page_id: &str,
    user_id: &str,
    fields: &PageFields<'_>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE landing_pages \
         SET title = $3, headline = $4, body = $5, \
             call_to_action_label = $6, \
             form_fields = $7::jsonb, \
             updated_at = now(), updated_by = $8::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(page_id)
    .bind(center_id)
    .bind(fields.title)
    .bind(fields.headline)
    .bind(fields.body)
    .bind(fields.call_to_action_label)
    .bind(fields.form_fields.to_string())
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The lifecycle fields a manager write checks
/// under a row lock.
pub struct LockedPage {
    pub slug: String,
    pub status: String,
    pub form_field_count: i64,
}

pub async fn lock_page(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    page_id: &str,
) -> Result<Option<LockedPage>, ApiError> {
    let row = sqlx::query(
        "SELECT slug, status, \
                jsonb_array_length(form_fields)::bigint \
                    AS form_field_count \
         FROM landing_pages \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(page_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedPage {
            slug: row.try_get("slug")?,
            status: row.try_get("status")?,
            form_field_count: row.try_get("form_field_count")?,
        })),
        None => Ok(None),
    }
}

/// Moves a page to `status`, stamping the publish
/// or archive time when the target status carries
/// one. Re-publishing a paused page refreshes
/// `published_at` to the latest publish.
pub async fn set_page_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    page_id: &str,
    user_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE landing_pages \
         SET status = $3, \
             published_at = CASE WHEN $3 = 'published' \
                                 THEN now() \
                                 ELSE published_at END, \
             archived_at = CASE WHEN $3 = 'archived' \
                                THEN now() \
                                ELSE archived_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(page_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn soft_delete_page(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    page_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE landing_pages \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(page_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Resolves the public page by center slug and page
/// slug. Only a published, live page of a live
/// center resolves; an unknown center, an unknown
/// slug and an unpublished page all answer the same
/// missing row, so the public surface never reveals
/// which centers or draft pages exist.
pub async fn fetch_public_page(
    pool: &PgPool,
    center_slug: &str,
    page_slug: &str,
) -> Result<Option<PublicPageRow>, ApiError> {
    let row = sqlx::query(
        "SELECT c.id::text AS center_id, \
                p.id::text AS page_id, \
                c.name AS center_name, \
                c.slug AS center_slug, \
                p.slug, p.title, p.headline, p.body, \
                p.call_to_action_label, \
                p.form_fields::text AS form_fields, \
                p.published_at::text AS published_at \
         FROM landing_pages p \
         JOIN centers c ON c.id = p.center_id \
         WHERE c.slug = $1 AND p.slug = $2 \
           AND p.status = 'published' \
           AND p.deleted_at IS NULL",
    )
    .bind(center_slug)
    .bind(page_slug)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => Ok(Some(PublicPageRow {
            center_id: row.try_get("center_id")?,
            page_id: row.try_get("page_id")?,
            center_name: row.try_get("center_name")?,
            center_slug: row.try_get("center_slug")?,
            slug: row.try_get("slug")?,
            title: row.try_get("title")?,
            headline: row.try_get("headline")?,
            body: row.try_get("body")?,
            call_to_action_label: row.try_get("call_to_action_label")?,
            form_fields: parse_json(
                row.try_get::<String, _>("form_fields")?.as_str(),
                serde_json::json!([]),
            ),
            published_at: row.try_get("published_at")?,
        })),
        None => Ok(None),
    }
}

/// Inserts one public submission. The page row is
/// re-checked as still published inside the same
/// statement, so a page paused between the public
/// read and this insert accepts nothing; `None`
/// means the page stopped being published.
pub async fn insert_submission(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    page_id: &str,
    answers: &serde_json::Value,
) -> Result<Option<String>, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO form_submissions \
             (center_id, landing_page_id, answers) \
         SELECT $1::uuid, p.id, $3::jsonb \
         FROM landing_pages p \
         WHERE p.id = $2::uuid \
           AND p.center_id = $1::uuid \
           AND p.status = 'published' \
           AND p.deleted_at IS NULL \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(page_id)
    .bind(answers.to_string())
    .fetch_optional(&mut **tx)
    .await?;
    Ok(id)
}

/// Submission list filters, already validated.
pub struct SubmissionFilter<'a> {
    pub status: Option<&'a str>,
    pub landing_page_id: Option<&'a str>,
}

pub async fn list_submissions(
    pool: &PgPool,
    center_id: &str,
    filter: &SubmissionFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SubmissionRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM form_submissions \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL \
                OR landing_page_id = $3::uuid)",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.landing_page_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SUBMISSION_COLUMNS} {SUBMISSION_FROM} \
         WHERE s.center_id = $1::uuid \
           AND s.deleted_at IS NULL \
           AND ($2::text IS NULL OR s.status = $2) \
           AND ($3::text IS NULL \
                OR s.landing_page_id = $3::uuid) \
         ORDER BY CASE s.status \
                      WHEN 'new' THEN 0 \
                      WHEN 'contacted' THEN 1 \
                      ELSE 2 END, \
                  s.created_at DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.landing_page_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let submissions = rows
        .iter()
        .map(submission_from_row)
        .collect::<Result<_, _>>()?;
    Ok((submissions, total))
}

pub async fn fetch_submission(
    pool: &PgPool,
    center_id: &str,
    submission_id: &str,
) -> Result<Option<SubmissionRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SUBMISSION_COLUMNS} {SUBMISSION_FROM} \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL"
    )))
    .bind(submission_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(submission_from_row).transpose()
}

/// The funnel fields a manager write checks under
/// a row lock. Answers are never read here: the
/// audit row carries slug and status only.
pub struct LockedSubmission {
    pub page_slug: String,
    pub status: String,
}

pub async fn lock_submission(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    submission_id: &str,
) -> Result<Option<LockedSubmission>, ApiError> {
    let row = sqlx::query(
        "SELECT p.slug AS page_slug, s.status \
         FROM form_submissions s \
         JOIN landing_pages p ON p.id = s.landing_page_id \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL \
         FOR UPDATE OF s",
    )
    .bind(submission_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedSubmission {
            page_slug: row.try_get("page_slug")?,
            status: row.try_get("status")?,
        })),
        None => Ok(None),
    }
}

pub async fn set_submission_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    submission_id: &str,
    user_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE form_submissions \
         SET status = $3, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(submission_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM landing_pages \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS pages_total, \
           (SELECT count(*) FROM landing_pages \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'draft') AS pages_draft, \
           (SELECT count(*) FROM landing_pages \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'published') \
              AS pages_published, \
           (SELECT count(*) FROM landing_pages \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'paused') AS pages_paused, \
           (SELECT count(*) FROM landing_pages \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'archived') \
              AS pages_archived, \
           (SELECT count(*) FROM form_submissions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) \
              AS submissions_total, \
           (SELECT count(*) FROM form_submissions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'new') AS submissions_new, \
           (SELECT count(*) FROM form_submissions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'contacted') \
              AS submissions_contacted, \
           (SELECT count(*) FROM form_submissions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'converted') \
              AS submissions_converted, \
           (SELECT count(*) FROM form_submissions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'rejected') \
              AS submissions_rejected, \
           (SELECT max(created_at)::text \
            FROM form_submissions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) \
              AS latest_submission_at",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        pages_total: row.try_get("pages_total")?,
        pages_draft: row.try_get("pages_draft")?,
        pages_published: row.try_get("pages_published")?,
        pages_paused: row.try_get("pages_paused")?,
        pages_archived: row.try_get("pages_archived")?,
        submissions_total: row.try_get("submissions_total")?,
        submissions_new: row.try_get("submissions_new")?,
        submissions_contacted: row.try_get("submissions_contacted")?,
        submissions_converted: row.try_get("submissions_converted")?,
        submissions_rejected: row.try_get("submissions_rejected")?,
        latest_submission_at: row.try_get("latest_submission_at")?,
    })
}

/// Audit row in the write transaction. The actor
/// is `None` for a public submission, which has no
/// authenticated user.
pub async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: Option<&str>,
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
