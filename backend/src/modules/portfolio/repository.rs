//! SQL repository for the digital competency
//! portfolio (phase 7, feature 71): every query is
//! scoped by the caller's `center_id`, the read
//! scope narrows inside the query (own entries,
//! published entries, or center oversight), and
//! writes run inside the service transaction
//! together with their audit rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// Read scope the service resolved from the caller's
/// matrix roles; the repository narrows every entry
/// read to it inside the query.
#[derive(Clone, Copy)]
pub enum ReadScope<'a> {
    /// `SUPER_ADMIN` / `ACADEMIC_MANAGER` /
    /// `CLASS_COORDINATOR` oversight: every live entry
    /// of the center.
    Center,
    /// `TEACHER`: published entries of the center.
    Published,
    /// `STUDENT`: own entries in every status plus
    /// published entries of the center.
    OwnOrPublished(&'a str),
}

/// One portfolio entry with its linked names.
#[derive(Debug)]
pub struct EntryRow {
    pub id: String,
    pub student_id: String,
    pub student_name: Option<String>,
    pub course_id: Option<String>,
    pub course_name: Option<String>,
    pub category: String,
    pub title: String,
    pub description: Option<String>,
    pub proficiency_level: Option<String>,
    pub evidence_url: Option<String>,
    pub occurred_on: Option<String>,
    pub status: String,
    pub published_at: Option<String>,
    pub archived_at: Option<String>,
    pub endorsement_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// One endorsement with its endorser name.
#[derive(Debug)]
pub struct EndorsementRow {
    pub id: String,
    pub entry_id: String,
    pub endorser_id: String,
    pub endorser_name: Option<String>,
    pub note: Option<String>,
    pub created_at: String,
}

/// Portfolio counts for the summary cards, computed
/// over the caller's read scope.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub entries_total: i64,
    pub entries_draft: i64,
    pub entries_published: i64,
    pub entries_archived: i64,
    pub endorsements_total: i64,
    pub students_with_published: i64,
    pub skill_count: i64,
    pub project_count: i64,
    pub achievement_count: i64,
    pub language_count: i64,
    pub other_count: i64,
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

/// Scope predicate over alias `e`, bound with the
/// scope kind and the optional own user id so one
/// static query serves every reader.
const SCOPE_WHERE: &str = "($scope_kind = 'center' \
     OR ($scope_kind = 'published' \
         AND e.status = 'published') \
     OR ($scope_kind = 'own_or_published' \
         AND (e.student_id = $own_user_id::uuid \
              OR e.status = 'published')))";

fn scope_params(scope: ReadScope<'_>) -> (&'static str, Option<&str>) {
    match scope {
        ReadScope::Center => ("center", None),
        ReadScope::Published => ("published", None),
        ReadScope::OwnOrPublished(user_id) => ("own_or_published", Some(user_id)),
    }
}

const ENTRY_COLUMNS: &str = "e.id::text AS id, \
     e.student_id::text AS student_id, \
     learner.full_name AS student_name, \
     e.course_id::text AS course_id, \
     course.name AS course_name, \
     e.category, e.title, e.description, \
     e.proficiency_level, e.evidence_url, \
     e.occurred_on::text AS occurred_on, e.status, \
     e.published_at::text AS published_at, \
     e.archived_at::text AS archived_at, \
     (SELECT count(*) FROM portfolio_endorsements pe \
      WHERE pe.entry_id = e.id \
        AND pe.deleted_at IS NULL) AS endorsement_count, \
     e.created_at::text AS created_at, \
     e.updated_at::text AS updated_at";

const ENTRY_FROM: &str = "FROM portfolio_entries e \
     LEFT JOIN users learner ON learner.id = e.student_id \
     LEFT JOIN courses course ON course.id = e.course_id";

fn entry_from_row(row: &sqlx::postgres::PgRow) -> Result<EntryRow, ApiError> {
    Ok(EntryRow {
        id: row.try_get("id")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        course_id: row.try_get("course_id")?,
        course_name: row.try_get("course_name")?,
        category: row.try_get("category")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        proficiency_level: row.try_get("proficiency_level")?,
        evidence_url: row.try_get("evidence_url")?,
        occurred_on: row.try_get("occurred_on")?,
        status: row.try_get("status")?,
        published_at: row.try_get("published_at")?,
        archived_at: row.try_get("archived_at")?,
        endorsement_count: row.try_get("endorsement_count")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Entry list filters, already validated. `mine`
/// narrows a student read to their own entries.
pub struct EntryFilter<'a> {
    pub status: Option<&'a str>,
    pub category: Option<&'a str>,
    pub student_id: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_entries(
    pool: &PgPool,
    center_id: &str,
    scope: ReadScope<'_>,
    filter: &EntryFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<EntryRow>, i64), ApiError> {
    let (scope_kind, own_user_id) = scope_params(scope);
    let pattern = search_pattern(filter.search);
    let where_clause = SCOPE_WHERE
        .replace("$scope_kind", "$6")
        .replace("$own_user_id", "$7");
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM portfolio_entries e \
         LEFT JOIN users learner ON learner.id = e.student_id \
         WHERE e.center_id = $1::uuid \
           AND e.deleted_at IS NULL \
           AND ($2::text IS NULL OR e.status = $2) \
           AND ($3::text IS NULL OR e.category = $3) \
           AND ($4::uuid IS NULL OR e.student_id = $4::uuid) \
           AND ($5::text IS NULL \
                OR e.title ILIKE $5 ESCAPE '\\' \
                OR e.description ILIKE $5 ESCAPE '\\' \
                OR learner.full_name ILIKE $5 ESCAPE '\\') \
           AND {where_clause}"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.category)
    .bind(filter.student_id)
    .bind(pattern.as_deref())
    .bind(scope_kind)
    .bind(own_user_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ENTRY_COLUMNS} {ENTRY_FROM} \
         WHERE e.center_id = $1::uuid \
           AND e.deleted_at IS NULL \
           AND ($2::text IS NULL OR e.status = $2) \
           AND ($3::text IS NULL OR e.category = $3) \
           AND ($4::uuid IS NULL OR e.student_id = $4::uuid) \
           AND ($5::text IS NULL \
                OR e.title ILIKE $5 ESCAPE '\\' \
                OR e.description ILIKE $5 ESCAPE '\\' \
                OR learner.full_name ILIKE $5 ESCAPE '\\') \
           AND {where_clause} \
         ORDER BY CASE e.status WHEN 'published' THEN 0 \
                  WHEN 'draft' THEN 1 ELSE 2 END, \
                  e.occurred_on DESC NULLS LAST, \
                  e.created_at DESC, e.id \
         LIMIT $8 OFFSET $9"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.category)
    .bind(filter.student_id)
    .bind(pattern.as_deref())
    .bind(scope_kind)
    .bind(own_user_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let entries = rows.iter().map(entry_from_row).collect::<Result<_, _>>()?;
    Ok((entries, total))
}

pub async fn fetch_entry(
    pool: &PgPool,
    center_id: &str,
    scope: ReadScope<'_>,
    entry_id: &str,
) -> Result<Option<EntryRow>, ApiError> {
    let (scope_kind, own_user_id) = scope_params(scope);
    let where_clause = SCOPE_WHERE
        .replace("$scope_kind", "$3")
        .replace("$own_user_id", "$4");
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ENTRY_COLUMNS} {ENTRY_FROM} \
         WHERE e.id = $1::uuid AND e.center_id = $2::uuid \
           AND e.deleted_at IS NULL \
           AND {where_clause}"
    )))
    .bind(entry_id)
    .bind(center_id)
    .bind(scope_kind)
    .bind(own_user_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(entry_from_row).transpose()
}

/// Validated entry fields, ready to bind.
pub struct EntryFields<'a> {
    pub course_id: Option<&'a str>,
    pub category: &'a str,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub proficiency_level: Option<&'a str>,
    pub evidence_url: Option<&'a str>,
    pub occurred_on: Option<&'a str>,
}

pub async fn insert_entry(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    student_id: &str,
    fields: &EntryFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO portfolio_entries \
             (center_id, student_id, course_id, category, \
              title, description, proficiency_level, \
              evidence_url, occurred_on, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, \
                 $7, $8, $9::date, $2::uuid, $2::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(student_id)
    .bind(fields.course_id)
    .bind(fields.category)
    .bind(fields.title)
    .bind(fields.description)
    .bind(fields.proficiency_level)
    .bind(fields.evidence_url)
    .bind(fields.occurred_on)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_entry_fields(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    entry_id: &str,
    user_id: &str,
    fields: &EntryFields<'_>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE portfolio_entries \
         SET course_id = $3::uuid, category = $4, \
             title = $5, description = $6, \
             proficiency_level = $7, evidence_url = $8, \
             occurred_on = $9::date, \
             updated_at = now(), updated_by = $10::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(entry_id)
    .bind(center_id)
    .bind(fields.course_id)
    .bind(fields.category)
    .bind(fields.title)
    .bind(fields.description)
    .bind(fields.proficiency_level)
    .bind(fields.evidence_url)
    .bind(fields.occurred_on)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn publish_entry(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    entry_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE portfolio_entries \
         SET status = 'published', published_at = now(), \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(entry_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn archive_entry(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    entry_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE portfolio_entries \
         SET status = 'archived', archived_at = now(), \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(entry_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn soft_delete_entry(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    entry_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE portfolio_entries \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(entry_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Entry facts the service needs under the row lock:
/// status and owner, for lifecycle and ownership.
pub struct LockedEntry {
    pub status: String,
    pub student_id: String,
    pub category: String,
}

pub async fn lock_entry(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    entry_id: &str,
) -> Result<Option<LockedEntry>, ApiError> {
    let row = sqlx::query(
        "SELECT status, student_id::text AS student_id, category \
         FROM portfolio_entries \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(entry_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedEntry {
            status: row.try_get("status")?,
            student_id: row.try_get("student_id")?,
            category: row.try_get("category")?,
        })),
        None => Ok(None),
    }
}

// ---------------------------------------------------------------------
// Endorsements
// ---------------------------------------------------------------------

const ENDORSEMENT_COLUMNS: &str = "pe.id::text AS id, \
     pe.entry_id::text AS entry_id, \
     pe.endorser_id::text AS endorser_id, \
     endorser.full_name AS endorser_name, \
     pe.note, pe.created_at::text AS created_at";

fn endorsement_from_row(row: &sqlx::postgres::PgRow) -> Result<EndorsementRow, ApiError> {
    Ok(EndorsementRow {
        id: row.try_get("id")?,
        entry_id: row.try_get("entry_id")?,
        endorser_id: row.try_get("endorser_id")?,
        endorser_name: row.try_get("endorser_name")?,
        note: row.try_get("note")?,
        created_at: row.try_get("created_at")?,
    })
}

pub async fn list_endorsements(
    pool: &PgPool,
    center_id: &str,
    entry_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<EndorsementRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM portfolio_endorsements \
         WHERE center_id = $1::uuid AND entry_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(entry_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ENDORSEMENT_COLUMNS} \
         FROM portfolio_endorsements pe \
         LEFT JOIN users endorser ON endorser.id = pe.endorser_id \
         WHERE pe.center_id = $1::uuid \
           AND pe.entry_id = $2::uuid \
           AND pe.deleted_at IS NULL \
         ORDER BY pe.created_at DESC, pe.id \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(entry_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let endorsements = rows
        .iter()
        .map(endorsement_from_row)
        .collect::<Result<_, _>>()?;
    Ok((endorsements, total))
}

pub async fn fetch_endorsement(
    pool: &PgPool,
    center_id: &str,
    endorsement_id: &str,
) -> Result<Option<EndorsementRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ENDORSEMENT_COLUMNS} \
         FROM portfolio_endorsements pe \
         LEFT JOIN users endorser ON endorser.id = pe.endorser_id \
         WHERE pe.id = $1::uuid AND pe.center_id = $2::uuid \
           AND pe.deleted_at IS NULL"
    )))
    .bind(endorsement_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(endorsement_from_row).transpose()
}

/// Whether a live endorsement by this endorser
/// already exists on the entry.
pub async fn endorsement_duplicate(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    entry_id: &str,
    endorser_id: &str,
) -> Result<bool, ApiError> {
    let duplicate: bool = sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM portfolio_endorsements \
             WHERE center_id = $1::uuid \
               AND entry_id = $2::uuid \
               AND endorser_id = $3::uuid \
               AND deleted_at IS NULL)",
    )
    .bind(center_id)
    .bind(entry_id)
    .bind(endorser_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(duplicate)
}

pub async fn insert_endorsement(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    entry_id: &str,
    endorser_id: &str,
    note: Option<&str>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO portfolio_endorsements \
             (center_id, entry_id, endorser_id, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, \
                 $3::uuid, $3::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(entry_id)
    .bind(endorser_id)
    .bind(note)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Endorsement facts under the row lock, including
/// who endorsed, for the withdraw scope.
pub struct LockedEndorsement {
    pub entry_id: String,
    pub endorser_id: String,
}

pub async fn lock_endorsement(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    endorsement_id: &str,
) -> Result<Option<LockedEndorsement>, ApiError> {
    let row = sqlx::query(
        "SELECT entry_id::text AS entry_id, \
                endorser_id::text AS endorser_id \
         FROM portfolio_endorsements \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(endorsement_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedEndorsement {
            entry_id: row.try_get("entry_id")?,
            endorser_id: row.try_get("endorser_id")?,
        })),
        None => Ok(None),
    }
}

pub async fn soft_delete_endorsement(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    endorsement_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE portfolio_endorsements \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(endorsement_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Shared lookups, summary, audit
// ---------------------------------------------------------------------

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

/// Portfolio counts over the caller's read scope.
/// Category counts cover published entries in scope
/// so the cards describe the visible portfolio.
pub async fn summary(
    pool: &PgPool,
    center_id: &str,
    scope: ReadScope<'_>,
) -> Result<SummaryRow, ApiError> {
    let (scope_kind, own_user_id) = scope_params(scope);
    let where_clause = SCOPE_WHERE
        .replace("$scope_kind", "$2")
        .replace("$own_user_id", "$3");
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT \
           count(*) AS entries_total, \
           count(*) FILTER (WHERE e.status = 'draft') \
               AS entries_draft, \
           count(*) FILTER (WHERE e.status = 'published') \
               AS entries_published, \
           count(*) FILTER (WHERE e.status = 'archived') \
               AS entries_archived, \
           (SELECT count(*) FROM portfolio_endorsements pe \
            JOIN portfolio_entries entry \
              ON entry.id = pe.entry_id \
            WHERE pe.center_id = $1::uuid \
              AND pe.deleted_at IS NULL \
              AND entry.deleted_at IS NULL \
              AND ($2 = 'center' \
                   OR entry.status = 'published' \
                   OR ($2 = 'own_or_published' \
                       AND entry.student_id = $3::uuid))) \
               AS endorsements_total, \
           count(DISTINCT e.student_id) \
               FILTER (WHERE e.status = 'published') \
               AS students_with_published, \
           count(*) FILTER (WHERE e.status = 'published' \
               AND e.category = 'skill') AS skill_count, \
           count(*) FILTER (WHERE e.status = 'published' \
               AND e.category = 'project') AS project_count, \
           count(*) FILTER (WHERE e.status = 'published' \
               AND e.category = 'achievement') \
               AS achievement_count, \
           count(*) FILTER (WHERE e.status = 'published' \
               AND e.category = 'language') AS language_count, \
           count(*) FILTER (WHERE e.status = 'published' \
               AND e.category = 'other') AS other_count \
         FROM portfolio_entries e \
         WHERE e.center_id = $1::uuid \
           AND e.deleted_at IS NULL \
           AND {where_clause}"
    )))
    .bind(center_id)
    .bind(scope_kind)
    .bind(own_user_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        entries_total: row.try_get("entries_total")?,
        entries_draft: row.try_get("entries_draft")?,
        entries_published: row.try_get("entries_published")?,
        entries_archived: row.try_get("entries_archived")?,
        endorsements_total: row.try_get("endorsements_total")?,
        students_with_published: row.try_get("students_with_published")?,
        skill_count: row.try_get("skill_count")?,
        project_count: row.try_get("project_count")?,
        achievement_count: row.try_get("achievement_count")?,
        language_count: row.try_get("language_count")?,
        other_count: row.try_get("other_count")?,
    })
}

/// Audit one write inside its transaction. Metadata
/// is category/status/level only -- never titles,
/// descriptions, evidence links or notes.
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
