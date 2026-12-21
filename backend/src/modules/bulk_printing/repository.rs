//! SQL repository for bulk printing (phase 9,
//! feature 72): every query is scoped by the
//! caller's `center_id`, batch rows carry their
//! item and page counts, and writes run inside
//! the service transaction together with their
//! audit rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// One print batch with its item/page counts.
#[derive(Debug)]
pub struct BatchRow {
    pub id: String,
    pub title: String,
    pub document_type: String,
    pub paper_size: String,
    pub orientation: String,
    pub color_mode: String,
    pub duplex: bool,
    pub copies_per_item: i32,
    pub priority: String,
    pub status: String,
    pub note: Option<String>,
    pub item_count: i64,
    pub printed_count: i64,
    pub failed_count: i64,
    pub skipped_count: i64,
    pub total_pages: i64,
    pub created_by_name: Option<String>,
    pub queued_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One recipient line of a print batch.
#[derive(Debug)]
pub struct ItemRow {
    pub id: String,
    pub sequence: i32,
    pub recipient_name: String,
    pub reference_code: Option<String>,
    pub page_count: i32,
    pub status: String,
    pub note: Option<String>,
    pub printed_at: Option<String>,
}

/// Print counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub batches_total: i64,
    pub batches_draft: i64,
    pub batches_queued: i64,
    pub batches_printing: i64,
    pub batches_completed: i64,
    pub batches_failed: i64,
    pub batches_cancelled: i64,
    pub items_total: i64,
    pub items_printed: i64,
    pub pages_total: i64,
    pub latest_batch_at: Option<String>,
}

const BATCH_COLUMNS: &str = "b.id::text AS id, b.title, \
     b.document_type, b.paper_size, b.orientation, \
     b.color_mode, b.duplex, b.copies_per_item, \
     b.priority, b.status, b.note, \
     (SELECT count(*) FROM print_batch_items i \
      WHERE i.batch_id = b.id \
        AND i.deleted_at IS NULL) AS item_count, \
     (SELECT count(*) FROM print_batch_items i \
      WHERE i.batch_id = b.id AND i.status = 'printed' \
        AND i.deleted_at IS NULL) AS printed_count, \
     (SELECT count(*) FROM print_batch_items i \
      WHERE i.batch_id = b.id AND i.status = 'failed' \
        AND i.deleted_at IS NULL) AS failed_count, \
     (SELECT count(*) FROM print_batch_items i \
      WHERE i.batch_id = b.id AND i.status = 'skipped' \
        AND i.deleted_at IS NULL) AS skipped_count, \
     (SELECT coalesce(sum(i.page_count), 0) \
             * b.copies_per_item \
      FROM print_batch_items i \
      WHERE i.batch_id = b.id \
        AND i.deleted_at IS NULL)::bigint \
         AS total_pages, \
     creator.full_name AS created_by_name, \
     b.queued_at::text AS queued_at, \
     b.started_at::text AS started_at, \
     b.finished_at::text AS finished_at, \
     b.created_at::text AS created_at, \
     b.updated_at::text AS updated_at";

const BATCH_FROM: &str = "FROM print_batches b \
     LEFT JOIN users creator ON creator.id = b.created_by";

fn batch_from_row(row: &sqlx::postgres::PgRow) -> Result<BatchRow, ApiError> {
    Ok(BatchRow {
        id: row.try_get("id")?,
        title: row.try_get("title")?,
        document_type: row.try_get("document_type")?,
        paper_size: row.try_get("paper_size")?,
        orientation: row.try_get("orientation")?,
        color_mode: row.try_get("color_mode")?,
        duplex: row.try_get("duplex")?,
        copies_per_item: row.try_get("copies_per_item")?,
        priority: row.try_get("priority")?,
        status: row.try_get("status")?,
        note: row.try_get("note")?,
        item_count: row.try_get("item_count")?,
        printed_count: row.try_get("printed_count")?,
        failed_count: row.try_get("failed_count")?,
        skipped_count: row.try_get("skipped_count")?,
        total_pages: row.try_get("total_pages")?,
        created_by_name: row.try_get("created_by_name")?,
        queued_at: row.try_get("queued_at")?,
        started_at: row.try_get("started_at")?,
        finished_at: row.try_get("finished_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn item_from_row(row: &sqlx::postgres::PgRow) -> Result<ItemRow, ApiError> {
    Ok(ItemRow {
        id: row.try_get("id")?,
        sequence: row.try_get("sequence")?,
        recipient_name: row.try_get("recipient_name")?,
        reference_code: row.try_get("reference_code")?,
        page_count: row.try_get("page_count")?,
        status: row.try_get("status")?,
        note: row.try_get("note")?,
        printed_at: row.try_get("printed_at")?,
    })
}

/// Batch list filters, already validated.
pub struct BatchFilter<'a> {
    pub status: Option<&'a str>,
    pub document_type: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_batches(
    pool: &PgPool,
    center_id: &str,
    filter: &BatchFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<BatchRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM print_batches \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR document_type = $3) \
           AND ($4::text IS NULL \
                OR title ILIKE '%' || $4 || '%')",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.document_type)
    .bind(filter.search)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {BATCH_COLUMNS} {BATCH_FROM} \
         WHERE b.center_id = $1::uuid \
           AND b.deleted_at IS NULL \
           AND ($2::text IS NULL OR b.status = $2) \
           AND ($3::text IS NULL \
                OR b.document_type = $3) \
           AND ($4::text IS NULL \
                OR b.title ILIKE '%' || $4 || '%') \
         ORDER BY CASE b.status \
                  WHEN 'printing' THEN 0 \
                  WHEN 'queued' THEN 1 \
                  WHEN 'draft' THEN 2 ELSE 3 END, \
                  CASE b.priority \
                  WHEN 'urgent' THEN 0 \
                  WHEN 'high' THEN 1 ELSE 2 END, \
                  b.created_at DESC, b.id \
         LIMIT $5 OFFSET $6"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.document_type)
    .bind(filter.search)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let batches = rows.iter().map(batch_from_row).collect::<Result<_, _>>()?;
    Ok((batches, total))
}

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

pub async fn list_items(
    pool: &PgPool,
    center_id: &str,
    batch_id: &str,
) -> Result<Vec<ItemRow>, ApiError> {
    let rows = sqlx::query(
        "SELECT id::text AS id, sequence, \
                recipient_name, reference_code, \
                page_count, status, note, \
                printed_at::text AS printed_at \
         FROM print_batch_items \
         WHERE center_id = $1::uuid \
           AND batch_id = $2::uuid \
           AND deleted_at IS NULL \
         ORDER BY sequence",
    )
    .bind(center_id)
    .bind(batch_id)
    .fetch_all(pool)
    .await?;
    rows.iter().map(item_from_row).collect()
}

/// Validated batch fields, ready to bind.
pub struct BatchFields<'a> {
    pub title: &'a str,
    pub document_type: &'a str,
    pub paper_size: &'a str,
    pub orientation: &'a str,
    pub color_mode: &'a str,
    pub duplex: bool,
    pub copies_per_item: i32,
    pub priority: &'a str,
    pub note: Option<&'a str>,
}

pub async fn insert_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &BatchFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO print_batches \
             (center_id, title, document_type, \
              paper_size, orientation, color_mode, \
              duplex, copies_per_item, priority, \
              note, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, \
                 $8, $9, $10, $11::uuid, $11::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.title)
    .bind(fields.document_type)
    .bind(fields.paper_size)
    .bind(fields.orientation)
    .bind(fields.color_mode)
    .bind(fields.duplex)
    .bind(fields.copies_per_item)
    .bind(fields.priority)
    .bind(fields.note)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// One item to store with its batch.
pub struct ItemFields<'a> {
    pub sequence: i32,
    pub recipient_name: &'a str,
    pub reference_code: Option<&'a str>,
    pub page_count: i32,
    pub note: Option<&'a str>,
}

pub async fn insert_item(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
    user_id: &str,
    fields: &ItemFields<'_>,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO print_batch_items \
             (center_id, batch_id, sequence, \
              recipient_name, reference_code, \
              page_count, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7, $8::uuid, $8::uuid)",
    )
    .bind(center_id)
    .bind(batch_id)
    .bind(fields.sequence)
    .bind(fields.recipient_name)
    .bind(fields.reference_code)
    .bind(fields.page_count)
    .bind(fields.note)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Batch facts the service needs under the row lock.
pub struct LockedBatch {
    pub status: String,
    pub document_type: String,
}

pub async fn lock_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
) -> Result<Option<LockedBatch>, ApiError> {
    let row = sqlx::query(
        "SELECT status, document_type \
         FROM print_batches \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(batch_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedBatch {
            status: row.try_get("status")?,
            document_type: row.try_get("document_type")?,
        })),
        None => Ok(None),
    }
}

/// Moves a batch to `status`, stamping the
/// lifecycle timestamp that belongs to it.
pub async fn set_batch_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
    user_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE print_batches \
         SET status = $4, \
             queued_at = CASE WHEN $4 = 'queued' \
                              THEN now() \
                              ELSE queued_at END, \
             started_at = CASE WHEN $4 = 'printing' \
                               THEN now() \
                               ELSE started_at END, \
             finished_at = CASE \
                 WHEN $4 IN ('completed', 'failed', \
                             'cancelled') \
                 THEN now() ELSE finished_at END, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(batch_id)
    .bind(center_id)
    .bind(user_id)
    .bind(status)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Marks every still-pending item printed and
/// returns how many items failed, which decides
/// whether the batch completes or fails.
pub async fn finish_items(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
    user_id: &str,
) -> Result<i64, ApiError> {
    sqlx::query(
        "UPDATE print_batch_items \
         SET status = 'printed', printed_at = now(), \
             updated_at = now(), updated_by = $3::uuid \
         WHERE batch_id = $1::uuid \
           AND center_id = $2::uuid \
           AND status = 'pending' \
           AND deleted_at IS NULL",
    )
    .bind(batch_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    let failed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM print_batch_items \
         WHERE batch_id = $1::uuid \
           AND center_id = $2::uuid \
           AND status = 'failed' \
           AND deleted_at IS NULL",
    )
    .bind(batch_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(failed)
}

/// Records one item outcome inside its batch;
/// returns whether the item exists there.
pub async fn set_item_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
    item_id: &str,
    user_id: &str,
    status: &str,
) -> Result<bool, ApiError> {
    let result = sqlx::query(
        "UPDATE print_batch_items \
         SET status = $5, \
             printed_at = CASE WHEN $5 = 'printed' \
                               THEN now() \
                               ELSE NULL END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $3::uuid AND batch_id = $1::uuid \
           AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(batch_id)
    .bind(center_id)
    .bind(item_id)
    .bind(user_id)
    .bind(status)
    .execute(&mut **tx)
    .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn soft_delete_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE print_batch_items \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE batch_id = $1::uuid \
           AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(batch_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE print_batches \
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

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           count(*) AS batches_total, \
           count(*) FILTER (WHERE status = 'draft') \
               AS batches_draft, \
           count(*) FILTER (WHERE status = 'queued') \
               AS batches_queued, \
           count(*) FILTER (WHERE status = 'printing') \
               AS batches_printing, \
           count(*) FILTER (WHERE status = 'completed') \
               AS batches_completed, \
           count(*) FILTER (WHERE status = 'failed') \
               AS batches_failed, \
           count(*) FILTER (WHERE status = 'cancelled') \
               AS batches_cancelled, \
           (SELECT count(*) FROM print_batch_items i \
            WHERE i.center_id = $1::uuid \
              AND i.deleted_at IS NULL) AS items_total, \
           (SELECT count(*) FROM print_batch_items i \
            WHERE i.center_id = $1::uuid \
              AND i.status = 'printed' \
              AND i.deleted_at IS NULL) \
               AS items_printed, \
           (SELECT coalesce( \
                sum(i.page_count * b.copies_per_item), 0) \
            FROM print_batch_items i \
            JOIN print_batches b ON b.id = i.batch_id \
            WHERE i.center_id = $1::uuid \
              AND i.deleted_at IS NULL \
              AND b.deleted_at IS NULL)::bigint \
               AS pages_total, \
           max(created_at)::text AS latest_batch_at \
         FROM print_batches \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        batches_total: row.try_get("batches_total")?,
        batches_draft: row.try_get("batches_draft")?,
        batches_queued: row.try_get("batches_queued")?,
        batches_printing: row.try_get("batches_printing")?,
        batches_completed: row.try_get("batches_completed")?,
        batches_failed: row.try_get("batches_failed")?,
        batches_cancelled: row.try_get("batches_cancelled")?,
        items_total: row.try_get("items_total")?,
        items_printed: row.try_get("items_printed")?,
        pages_total: row.try_get("pages_total")?,
        latest_batch_at: row.try_get("latest_batch_at")?,
    })
}

/// Audit one write inside its transaction. Metadata
/// is document type/status/counts only -- never
/// recipient names and never the batch note.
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
