//! SQL repository for data migration and
//! reconciliation (phase 2, feature 85): every query
//! is scoped by the caller's `center_id`, batch writes
//! run inside the service transaction together with
//! their minute and audit rows, and reconciliation
//! aggregates are computed from the live lines so the
//! sign-off gate always reads the same numbers the
//! list shows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// One migration batch with its reconciliation totals.
#[derive(Debug)]
pub struct BatchRow {
    pub id: String,
    pub code: String,
    pub name: String,
    pub source_system: String,
    pub status: String,
    pub planned_cutover_date: Option<String>,
    pub note: Option<String>,
    pub started_at: Option<String>,
    pub parallel_run_started_at: Option<String>,
    pub signed_off_by_name: Option<String>,
    pub signed_off_at: Option<String>,
    pub rolled_back_by_name: Option<String>,
    pub rolled_back_at: Option<String>,
    pub rollback_reason: Option<String>,
    pub created_by: Option<String>,
    pub created_by_name: Option<String>,
    pub line_count: i64,
    pub unresolved_discrepancies: i64,
    pub accepted_discrepancies: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// One source-vs-target reconciliation line.
#[derive(Debug)]
pub struct LineRow {
    pub id: String,
    pub batch_id: String,
    pub dataset_code: String,
    pub source_count: i64,
    pub target_count: i64,
    pub accepted_discrepancy: bool,
    pub explanation: Option<String>,
    pub updated_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One immutable minute (parallel run, sign-off,
/// rollback or free note).
#[derive(Debug)]
pub struct MinuteRow {
    pub id: String,
    pub batch_id: String,
    pub kind: String,
    pub title: String,
    pub content: String,
    pub outcome: String,
    pub created_by_name: Option<String>,
    pub created_at: String,
}

/// Batch counts by status plus open discrepancy
/// pressure across the center.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub total: i64,
    pub draft: i64,
    pub in_progress: i64,
    pub parallel_run: i64,
    pub signed_off: i64,
    pub rolled_back: i64,
    pub cancelled: i64,
    pub unresolved_discrepancies: i64,
}

const BATCH_COLUMNS: &str = "b.id::text AS id, b.code, b.name, \
     b.source_system, b.status, \
     b.planned_cutover_date::text AS planned_cutover_date, \
     b.note, b.started_at::text AS started_at, \
     b.parallel_run_started_at::text AS parallel_run_started_at, \
     signer.full_name AS signed_off_by_name, \
     b.signed_off_at::text AS signed_off_at, \
     roller.full_name AS rolled_back_by_name, \
     b.rolled_back_at::text AS rolled_back_at, \
     b.rollback_reason, b.created_by::text AS created_by, \
     creator.full_name AS created_by_name, \
     (SELECT count(*) FROM data_migration_reconciliation_lines l \
      WHERE l.batch_id = b.id AND l.deleted_at IS NULL) \
         AS line_count, \
     (SELECT count(*) FROM data_migration_reconciliation_lines l \
      WHERE l.batch_id = b.id AND l.deleted_at IS NULL \
        AND l.source_count <> l.target_count \
        AND NOT l.accepted_discrepancy) \
         AS unresolved_discrepancies, \
     (SELECT count(*) FROM data_migration_reconciliation_lines l \
      WHERE l.batch_id = b.id AND l.deleted_at IS NULL \
        AND l.accepted_discrepancy) \
         AS accepted_discrepancies, \
     b.created_at::text AS created_at, \
     b.updated_at::text AS updated_at";

const BATCH_FROM: &str = "FROM data_migration_batches b \
     LEFT JOIN users creator ON creator.id = b.created_by \
     LEFT JOIN users signer ON signer.id = b.signed_off_by \
     LEFT JOIN users roller ON roller.id = b.rolled_back_by";

fn batch_from_row(row: &sqlx::postgres::PgRow) -> Result<BatchRow, ApiError> {
    Ok(BatchRow {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        name: row.try_get("name")?,
        source_system: row.try_get("source_system")?,
        status: row.try_get("status")?,
        planned_cutover_date: row.try_get("planned_cutover_date")?,
        note: row.try_get("note")?,
        started_at: row.try_get("started_at")?,
        parallel_run_started_at: row.try_get("parallel_run_started_at")?,
        signed_off_by_name: row.try_get("signed_off_by_name")?,
        signed_off_at: row.try_get("signed_off_at")?,
        rolled_back_by_name: row.try_get("rolled_back_by_name")?,
        rolled_back_at: row.try_get("rolled_back_at")?,
        rollback_reason: row.try_get("rollback_reason")?,
        created_by: row.try_get("created_by")?,
        created_by_name: row.try_get("created_by_name")?,
        line_count: row.try_get("line_count")?,
        unresolved_discrepancies: row.try_get("unresolved_discrepancies")?,
        accepted_discrepancies: row.try_get("accepted_discrepancies")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const LINE_COLUMNS: &str = "l.id::text AS id, \
     l.batch_id::text AS batch_id, l.dataset_code, \
     l.source_count, l.target_count, \
     l.accepted_discrepancy, l.explanation, \
     updater.full_name AS updated_by_name, \
     l.created_at::text AS created_at, \
     l.updated_at::text AS updated_at";

const LINE_FROM: &str = "FROM data_migration_reconciliation_lines l \
     LEFT JOIN users updater ON updater.id = l.updated_by";

fn line_from_row(row: &sqlx::postgres::PgRow) -> Result<LineRow, ApiError> {
    Ok(LineRow {
        id: row.try_get("id")?,
        batch_id: row.try_get("batch_id")?,
        dataset_code: row.try_get("dataset_code")?,
        source_count: row.try_get("source_count")?,
        target_count: row.try_get("target_count")?,
        accepted_discrepancy: row.try_get("accepted_discrepancy")?,
        explanation: row.try_get("explanation")?,
        updated_by_name: row.try_get("updated_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const MINUTE_COLUMNS: &str = "m.id::text AS id, \
     m.batch_id::text AS batch_id, m.kind, m.title, \
     m.content, m.outcome, \
     author.full_name AS created_by_name, \
     m.created_at::text AS created_at";

const MINUTE_FROM: &str = "FROM data_migration_minutes m \
     LEFT JOIN users author ON author.id = m.created_by";

fn minute_from_row(row: &sqlx::postgres::PgRow) -> Result<MinuteRow, ApiError> {
    Ok(MinuteRow {
        id: row.try_get("id")?,
        batch_id: row.try_get("batch_id")?,
        kind: row.try_get("kind")?,
        title: row.try_get("title")?,
        content: row.try_get("content")?,
        outcome: row.try_get("outcome")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
    })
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

/// One page of batches of the center, newest first,
/// optionally filtered by status and searched by code,
/// name or source system. Returns rows plus the total.
pub async fn list_batches(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    search: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<BatchRow>, i64), ApiError> {
    let pattern = search.map(|raw| format!("%{}%", escape_like(raw.trim())));
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM data_migration_batches b \
         WHERE b.center_id = $1::uuid AND b.deleted_at IS NULL \
           AND ($2::text IS NULL OR b.status = $2) \
           AND ($3::text IS NULL \
                OR b.code ILIKE $3 ESCAPE '\\' \
                OR b.name ILIKE $3 ESCAPE '\\' \
                OR b.source_system ILIKE $3 ESCAPE '\\')",
    )
    .bind(center_id)
    .bind(status)
    .bind(pattern.as_deref())
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {BATCH_COLUMNS} {BATCH_FROM} \
         WHERE b.center_id = $1::uuid AND b.deleted_at IS NULL \
           AND ($2::text IS NULL OR b.status = $2) \
           AND ($3::text IS NULL \
                OR b.code ILIKE $3 ESCAPE '\\' \
                OR b.name ILIKE $3 ESCAPE '\\' \
                OR b.source_system ILIKE $3 ESCAPE '\\') \
         ORDER BY b.created_at DESC, b.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(status)
    .bind(pattern.as_deref())
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let batches = rows.iter().map(batch_from_row).collect::<Result<_, _>>()?;
    Ok((batches, total))
}

/// One live batch of the center, if it exists there.
pub async fn fetch_batch(
    pool: &PgPool,
    center_id: &str,
    batch_id: &str,
) -> Result<Option<BatchRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {BATCH_COLUMNS} {BATCH_FROM} \
         WHERE b.id = $1::uuid AND b.center_id = $2::uuid \
           AND b.deleted_at IS NULL"
    )))
    .bind(batch_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(batch_from_row).transpose()
}

/// Locks one live batch row inside a transaction and
/// returns its status and creator, so concurrent
/// transitions serialize on the row.
pub async fn lock_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
) -> Result<Option<(String, Option<String>)>, ApiError> {
    let row = sqlx::query(
        "SELECT status, created_by::text AS created_by \
         FROM data_migration_batches \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(batch_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some((row.try_get("status")?, row.try_get("created_by")?))),
        None => Ok(None),
    }
}

/// Reconciliation totals of one batch, read inside the
/// sign-off transaction after the batch row lock.
pub async fn line_totals(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
) -> Result<(i64, i64), ApiError> {
    let row = sqlx::query(
        "SELECT count(*) AS line_count, \
                count(*) FILTER ( \
                    WHERE source_count <> target_count \
                      AND NOT accepted_discrepancy) \
                    AS unresolved \
         FROM data_migration_reconciliation_lines \
         WHERE batch_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(batch_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok((row.try_get("line_count")?, row.try_get("unresolved")?))
}

/// Validated batch fields, ready to bind.
pub struct BatchFields<'a> {
    pub code: &'a str,
    pub name: &'a str,
    pub source_system: &'a str,
    pub planned_cutover_date: Option<&'a str>,
    pub note: Option<&'a str>,
}

pub async fn insert_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &BatchFields<'_>,
) -> Result<String, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        "INSERT INTO data_migration_batches \
             (center_id, code, name, source_system, \
              planned_cutover_date, note, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5::date, $6, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.code)
    .bind(fields.name)
    .bind(fields.source_system)
    .bind(fields.planned_cutover_date)
    .bind(fields.note)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await
}

pub async fn update_batch_fields(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
    user_id: &str,
    fields: &BatchFields<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE data_migration_batches \
         SET code = $3, name = $4, source_system = $5, \
             planned_cutover_date = $6::date, note = $7, \
             updated_at = now(), updated_by = $8::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(batch_id)
    .bind(center_id)
    .bind(fields.code)
    .bind(fields.name)
    .bind(fields.source_system)
    .bind(fields.planned_cutover_date)
    .bind(fields.note)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn soft_delete_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE data_migration_batches \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(batch_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Applies one lifecycle transition. `stamp` selects
/// the extra column the transition closes: `started`,
/// `parallel_run`, `signed_off`, `rolled_back` or
/// `none` (cancel). The caller has already locked the
/// row and validated the transition.
pub async fn apply_transition(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
    user_id: &str,
    status: &str,
    stamp: &str,
    rollback_reason: Option<&str>,
) -> Result<(), ApiError> {
    let stamp_sql = match stamp {
        "started" => ", started_at = COALESCE(started_at, now())",
        "parallel_run" => {
            ", parallel_run_started_at = \
              COALESCE(parallel_run_started_at, now())"
        }
        "signed_off" => ", signed_off_by = $4::uuid, signed_off_at = now()",
        "rolled_back" => {
            ", rolled_back_by = $4::uuid, rolled_back_at = now(), \
              rollback_reason = $5"
        }
        _ => "",
    };
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE data_migration_batches \
         SET status = $3, updated_at = now(), \
             updated_by = $4::uuid{stamp_sql} \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL"
    )))
    .bind(batch_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .bind(rollback_reason)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// All live reconciliation lines of one batch, ordered
/// by dataset code.
pub async fn list_lines(
    pool: &PgPool,
    center_id: &str,
    batch_id: &str,
) -> Result<Vec<LineRow>, ApiError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {LINE_COLUMNS} {LINE_FROM} \
         WHERE l.batch_id = $1::uuid AND l.center_id = $2::uuid \
           AND l.deleted_at IS NULL \
         ORDER BY l.dataset_code"
    )))
    .bind(batch_id)
    .bind(center_id)
    .fetch_all(pool)
    .await?;
    rows.iter().map(line_from_row).collect()
}

/// Inserts or replaces the live line of one dataset in
/// the batch (the partial unique index is the conflict
/// target), returning the line id.
#[expect(
    clippy::too_many_arguments,
    reason = "one bind per line column plus the transaction scope"
)]
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the accepted flag is the one boolean line column"
)]
pub async fn upsert_line(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
    user_id: &str,
    dataset_code: &str,
    source_count: i64,
    target_count: i64,
    accepted_discrepancy: bool,
    explanation: Option<&str>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO data_migration_reconciliation_lines \
             (center_id, batch_id, dataset_code, source_count, \
              target_count, accepted_discrepancy, explanation, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, \
                 $8::uuid, $8::uuid) \
         ON CONFLICT (batch_id, dataset_code) \
             WHERE deleted_at IS NULL \
         DO UPDATE SET source_count = EXCLUDED.source_count, \
             target_count = EXCLUDED.target_count, \
             accepted_discrepancy = EXCLUDED.accepted_discrepancy, \
             explanation = EXCLUDED.explanation, \
             updated_at = now(), updated_by = EXCLUDED.updated_by \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(batch_id)
    .bind(dataset_code)
    .bind(source_count)
    .bind(target_count)
    .bind(accepted_discrepancy)
    .bind(explanation)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn soft_delete_line(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
    line_id: &str,
    user_id: &str,
) -> Result<bool, ApiError> {
    let result = sqlx::query(
        "UPDATE data_migration_reconciliation_lines \
         SET deleted_at = now(), deleted_by = $4::uuid, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND batch_id = $2::uuid \
           AND center_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(line_id)
    .bind(batch_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// One page of minutes of one batch, newest first.
pub async fn list_minutes(
    pool: &PgPool,
    center_id: &str,
    batch_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MinuteRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM data_migration_minutes \
         WHERE batch_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(batch_id)
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {MINUTE_COLUMNS} {MINUTE_FROM} \
         WHERE m.batch_id = $1::uuid AND m.center_id = $2::uuid \
           AND m.deleted_at IS NULL \
         ORDER BY m.created_at DESC, m.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(batch_id)
    .bind(center_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let minutes = rows.iter().map(minute_from_row).collect::<Result<_, _>>()?;
    Ok((minutes, total))
}

#[expect(
    clippy::too_many_arguments,
    reason = "one bind per minute column plus the transaction scope"
)]
pub async fn insert_minute(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
    user_id: &str,
    kind: &str,
    title: &str,
    content: &str,
    outcome: &str,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO data_migration_minutes \
             (center_id, batch_id, kind, title, content, \
              outcome, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(batch_id)
    .bind(kind)
    .bind(title)
    .bind(content)
    .bind(outcome)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Center summary: batches by status and unresolved
/// discrepancies on batches that are still open.
pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT count(*) AS total, \
                count(*) FILTER (WHERE status = 'draft') AS draft, \
                count(*) FILTER (WHERE status = 'in_progress') \
                    AS in_progress, \
                count(*) FILTER (WHERE status = 'parallel_run') \
                    AS parallel_run, \
                count(*) FILTER (WHERE status = 'signed_off') \
                    AS signed_off, \
                count(*) FILTER (WHERE status = 'rolled_back') \
                    AS rolled_back, \
                count(*) FILTER (WHERE status = 'cancelled') \
                    AS cancelled, \
                (SELECT count(*) \
                 FROM data_migration_reconciliation_lines l \
                 JOIN data_migration_batches open_batch \
                   ON open_batch.id = l.batch_id \
                 WHERE l.center_id = $1::uuid \
                   AND l.deleted_at IS NULL \
                   AND open_batch.deleted_at IS NULL \
                   AND open_batch.status IN \
                       ('draft', 'in_progress', 'parallel_run') \
                   AND l.source_count <> l.target_count \
                   AND NOT l.accepted_discrepancy) \
                    AS unresolved_discrepancies \
         FROM data_migration_batches \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        total: row.try_get("total")?,
        draft: row.try_get("draft")?,
        in_progress: row.try_get("in_progress")?,
        parallel_run: row.try_get("parallel_run")?,
        signed_off: row.try_get("signed_off")?,
        rolled_back: row.try_get("rolled_back")?,
        cancelled: row.try_get("cancelled")?,
        unresolved_discrepancies: row.try_get("unresolved_discrepancies")?,
    })
}

/// Audit one write inside its transaction. Metadata is
/// code/status/counts only -- never the batch name,
/// note, explanation or minute content.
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
