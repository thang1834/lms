//! SQL repository for the document OCR
//! registry (feature 75): every query is
//! scoped by the caller's `center_id`, and
//! writes run inside the service transaction
//! together with their audit rows. Extracted
//! values leave this layer only on the field
//! rows themselves; audit metadata is built in
//! the service without them.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

/// One scanned document of a center, with run
/// and field rollups. Only the file reference
/// and its SHA-256 hash are stored, never the
/// file.
#[derive(Debug, Clone)]
pub struct DocumentRow {
    pub id: String,
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    pub document_kind: String,
    pub status: String,
    pub file_reference: String,
    pub file_hash_sha256: String,
    pub runs_total: i64,
    pub runs_active: i64,
    pub runs_reviewed: i64,
    pub fields_pending: i64,
    pub archived_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One OCR run of a document. `engine_label`
/// is a manually stated label; no engine runs
/// in this slice.
#[derive(Debug, Clone)]
pub struct RunRow {
    pub id: String,
    pub document_id: String,
    pub document_code: Option<String>,
    pub document_title: Option<String>,
    pub document_kind: Option<String>,
    pub document_status: Option<String>,
    pub engine_label: String,
    pub status: String,
    pub failure_reason: Option<String>,
    pub fields_total: i64,
    pub fields_pending: i64,
    pub fields_approved: i64,
    pub fields_corrected: i64,
    pub fields_rejected: i64,
    /// Mean stated confidence, integer percent;
    /// `None` when no field stated one.
    pub average_confidence_percent: Option<i64>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub reviewed_at: Option<String>,
    pub reviewed_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One extracted field awaiting or holding a
/// review decision. The service masks
/// sensitive values on list reads.
#[derive(Debug, Clone)]
pub struct FieldRow {
    pub id: String,
    pub run_id: String,
    pub document_id: Option<String>,
    pub document_code: Option<String>,
    pub document_title: Option<String>,
    pub run_status: Option<String>,
    pub engine_label: Option<String>,
    pub field_name: String,
    pub extracted_value: String,
    pub corrected_value: Option<String>,
    pub confidence_percent: Option<i32>,
    pub is_sensitive: bool,
    pub status: String,
    pub review_note: Option<String>,
    pub reviewed_at: Option<String>,
    pub reviewed_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Registry counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub documents_total: i64,
    pub documents_registered: i64,
    pub documents_archived: i64,
    pub runs_total: i64,
    pub runs_queued: i64,
    pub runs_processing: i64,
    pub runs_completed: i64,
    pub runs_failed: i64,
    pub runs_reviewed: i64,
    pub fields_total: i64,
    pub fields_pending: i64,
    pub fields_approved: i64,
    pub fields_corrected: i64,
    pub fields_rejected: i64,
    pub fields_sensitive_pending: i64,
    pub average_confidence_percent: Option<i64>,
}

const DOCUMENT_COLUMNS: &str = "d.id::text AS id, d.code, d.title, \
    d.description, d.document_kind, d.status, \
    d.file_reference, d.file_hash_sha256, \
    (SELECT count(*) FROM ocr_runs r \
     WHERE r.document_id = d.id \
       AND r.deleted_at IS NULL) AS runs_total, \
    (SELECT count(*) FROM ocr_runs r \
     WHERE r.document_id = d.id \
       AND r.deleted_at IS NULL \
       AND r.status IN ('queued', 'processing')) \
        AS runs_active, \
    (SELECT count(*) FROM ocr_runs r \
     WHERE r.document_id = d.id \
       AND r.deleted_at IS NULL \
       AND r.status = 'reviewed') AS runs_reviewed, \
    (SELECT count(*) FROM ocr_extracted_fields f \
     JOIN ocr_runs r ON r.id = f.run_id \
     WHERE r.document_id = d.id \
       AND f.deleted_at IS NULL \
       AND r.deleted_at IS NULL \
       AND f.status = 'pending') AS fields_pending, \
    d.archived_at::text AS archived_at, \
    u.full_name AS created_by_name, \
    d.created_at::text AS created_at, \
    d.updated_at::text AS updated_at";

const DOCUMENT_FROM: &str = "FROM ocr_documents d \
    LEFT JOIN users u ON u.id = d.created_by";

const RUN_COLUMNS: &str = "r.id::text AS id, \
    r.document_id::text AS document_id, \
    d.code AS document_code, d.title AS document_title, \
    d.document_kind AS document_kind, \
    d.status AS document_status, \
    r.engine_label, r.status, r.failure_reason, \
    (SELECT count(*) FROM ocr_extracted_fields f \
     WHERE f.run_id = r.id \
       AND f.deleted_at IS NULL) AS fields_total, \
    (SELECT count(*) FROM ocr_extracted_fields f \
     WHERE f.run_id = r.id \
       AND f.deleted_at IS NULL \
       AND f.status = 'pending') AS fields_pending, \
    (SELECT count(*) FROM ocr_extracted_fields f \
     WHERE f.run_id = r.id \
       AND f.deleted_at IS NULL \
       AND f.status = 'approved') AS fields_approved, \
    (SELECT count(*) FROM ocr_extracted_fields f \
     WHERE f.run_id = r.id \
       AND f.deleted_at IS NULL \
       AND f.status = 'corrected') AS fields_corrected, \
    (SELECT count(*) FROM ocr_extracted_fields f \
     WHERE f.run_id = r.id \
       AND f.deleted_at IS NULL \
       AND f.status = 'rejected') AS fields_rejected, \
    (SELECT CASE WHEN count(f.confidence_percent) = 0 \
                 THEN NULL \
                 ELSE sum(f.confidence_percent)::bigint \
                      / count(f.confidence_percent) END \
     FROM ocr_extracted_fields f \
     WHERE f.run_id = r.id \
       AND f.deleted_at IS NULL) \
        AS average_confidence_percent, \
    r.started_at::text AS started_at, \
    r.completed_at::text AS completed_at, \
    r.reviewed_at::text AS reviewed_at, \
    u.full_name AS reviewed_by_name, \
    r.created_at::text AS created_at, \
    r.updated_at::text AS updated_at";

const RUN_FROM: &str = "FROM ocr_runs r \
    LEFT JOIN ocr_documents d ON d.id = r.document_id \
    LEFT JOIN users u ON u.id = r.reviewed_by";

const FIELD_COLUMNS: &str = "f.id::text AS id, \
    f.run_id::text AS run_id, \
    d.id::text AS document_id, \
    d.code AS document_code, d.title AS document_title, \
    r.status AS run_status, r.engine_label, \
    f.field_name, f.extracted_value, f.corrected_value, \
    f.confidence_percent, f.is_sensitive, f.status, \
    f.review_note, f.reviewed_at::text AS reviewed_at, \
    u.full_name AS reviewed_by_name, \
    f.created_at::text AS created_at, \
    f.updated_at::text AS updated_at";

const FIELD_FROM: &str = "FROM ocr_extracted_fields f \
    LEFT JOIN ocr_runs r ON r.id = f.run_id \
    LEFT JOIN ocr_documents d ON d.id = r.document_id \
    LEFT JOIN users u ON u.id = f.reviewed_by";

fn document_from_row(row: &sqlx::postgres::PgRow) -> Result<DocumentRow, ApiError> {
    Ok(DocumentRow {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        document_kind: row.try_get("document_kind")?,
        status: row.try_get("status")?,
        file_reference: row.try_get("file_reference")?,
        file_hash_sha256: row.try_get("file_hash_sha256")?,
        runs_total: row.try_get("runs_total")?,
        runs_active: row.try_get("runs_active")?,
        runs_reviewed: row.try_get("runs_reviewed")?,
        fields_pending: row.try_get("fields_pending")?,
        archived_at: row.try_get("archived_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn run_from_row(row: &sqlx::postgres::PgRow) -> Result<RunRow, ApiError> {
    Ok(RunRow {
        id: row.try_get("id")?,
        document_id: row.try_get("document_id")?,
        document_code: row.try_get("document_code")?,
        document_title: row.try_get("document_title")?,
        document_kind: row.try_get("document_kind")?,
        document_status: row.try_get("document_status")?,
        engine_label: row.try_get("engine_label")?,
        status: row.try_get("status")?,
        failure_reason: row.try_get("failure_reason")?,
        fields_total: row.try_get("fields_total")?,
        fields_pending: row.try_get("fields_pending")?,
        fields_approved: row.try_get("fields_approved")?,
        fields_corrected: row.try_get("fields_corrected")?,
        fields_rejected: row.try_get("fields_rejected")?,
        average_confidence_percent: row.try_get("average_confidence_percent")?,
        started_at: row.try_get("started_at")?,
        completed_at: row.try_get("completed_at")?,
        reviewed_at: row.try_get("reviewed_at")?,
        reviewed_by_name: row.try_get("reviewed_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn field_from_row(row: &sqlx::postgres::PgRow) -> Result<FieldRow, ApiError> {
    Ok(FieldRow {
        id: row.try_get("id")?,
        run_id: row.try_get("run_id")?,
        document_id: row.try_get("document_id")?,
        document_code: row.try_get("document_code")?,
        document_title: row.try_get("document_title")?,
        run_status: row.try_get("run_status")?,
        engine_label: row.try_get("engine_label")?,
        field_name: row.try_get("field_name")?,
        extracted_value: row.try_get("extracted_value")?,
        corrected_value: row.try_get("corrected_value")?,
        confidence_percent: row.try_get("confidence_percent")?,
        is_sensitive: row.try_get("is_sensitive")?,
        status: row.try_get("status")?,
        review_note: row.try_get("review_note")?,
        reviewed_at: row.try_get("reviewed_at")?,
        reviewed_by_name: row.try_get("reviewed_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

// ---------------------------------------------------------------------
// Documents
// ---------------------------------------------------------------------

/// Whether another live document of this center
/// already uses the code.
pub async fn code_taken(
    pool: &PgPool,
    center_id: &str,
    code: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM ocr_documents \
         WHERE center_id = $1::uuid AND code = $2 \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR id <> $3::uuid)",
    )
    .bind(center_id)
    .bind(code)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_documents(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    document_kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<DocumentRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ocr_documents \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR document_kind = $3)",
    )
    .bind(center_id)
    .bind(status)
    .bind(document_kind)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {DOCUMENT_COLUMNS} {DOCUMENT_FROM} \
         WHERE d.center_id = $1::uuid AND d.deleted_at IS NULL \
           AND ($2::text IS NULL OR d.status = $2) \
           AND ($3::text IS NULL OR d.document_kind = $3) \
         ORDER BY (d.status = 'registered') DESC, \
                  d.created_at DESC, d.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(status)
    .bind(document_kind)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut documents = Vec::with_capacity(rows.len());
    for row in &rows {
        documents.push(document_from_row(row)?);
    }
    Ok((documents, total))
}

pub async fn get_document(
    pool: &PgPool,
    center_id: &str,
    document_id: &str,
) -> Result<Option<DocumentRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {DOCUMENT_COLUMNS} {DOCUMENT_FROM} \
         WHERE d.id = $1::uuid AND d.center_id = $2::uuid \
           AND d.deleted_at IS NULL"
    )))
    .bind(document_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(document_from_row).transpose()
}

/// Validated document fields ready to persist.
pub struct DocumentFields {
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    pub document_kind: String,
    pub file_reference: String,
    pub file_hash_sha256: String,
}

pub async fn insert_document_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &DocumentFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO ocr_documents \
             (center_id, code, title, description, \
              document_kind, file_reference, \
              file_hash_sha256, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, \
                 $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.code)
    .bind(&fields.title)
    .bind(&fields.description)
    .bind(&fields.document_kind)
    .bind(&fields.file_reference)
    .bind(&fields.file_hash_sha256)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_document_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    document_id: &str,
    fields: &DocumentFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE ocr_documents SET \
             code = $3, title = $4, description = $5, \
             document_kind = $6, file_reference = $7, \
             file_hash_sha256 = $8, \
             updated_at = now(), updated_by = $9::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(document_id)
    .bind(center_id)
    .bind(&fields.code)
    .bind(&fields.title)
    .bind(&fields.description)
    .bind(&fields.document_kind)
    .bind(&fields.file_reference)
    .bind(&fields.file_hash_sha256)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one document row and returns the fields
/// the lifecycle transitions decide on, so
/// concurrent transitions serialize per document.
pub struct LockedDocument {
    pub document_kind: String,
    pub status: String,
    pub runs_total: i64,
    pub runs_active: i64,
    pub fields_pending: i64,
}

pub async fn lock_document_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    document_id: &str,
) -> Result<Option<LockedDocument>, ApiError> {
    let row = sqlx::query(
        "SELECT d.document_kind, d.status, \
                (SELECT count(*) FROM ocr_runs r \
                 WHERE r.document_id = d.id \
                   AND r.deleted_at IS NULL) AS runs_total, \
                (SELECT count(*) FROM ocr_runs r \
                 WHERE r.document_id = d.id \
                   AND r.deleted_at IS NULL \
                   AND r.status IN ('queued', 'processing')) \
                    AS runs_active, \
                (SELECT count(*) FROM ocr_extracted_fields f \
                 JOIN ocr_runs r ON r.id = f.run_id \
                 WHERE r.document_id = d.id \
                   AND f.deleted_at IS NULL \
                   AND r.deleted_at IS NULL \
                   AND f.status = 'pending') AS fields_pending \
         FROM ocr_documents d \
         WHERE d.id = $1::uuid AND d.center_id = $2::uuid \
           AND d.deleted_at IS NULL FOR UPDATE OF d",
    )
    .bind(document_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedDocument {
            document_kind: row.try_get("document_kind")?,
            status: row.try_get("status")?,
            runs_total: row.try_get("runs_total")?,
            runs_active: row.try_get("runs_active")?,
            fields_pending: row.try_get("fields_pending")?,
        })
    })
    .transpose()
}

/// Moves one document between `registered` and
/// `archived`, stamping the archive time.
pub async fn set_document_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    document_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE ocr_documents SET \
             status = $3, \
             archived_at = CASE WHEN $3 = 'archived' \
                                THEN now() ELSE NULL END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(document_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_document_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    document_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE ocr_documents SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(document_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Runs
// ---------------------------------------------------------------------

pub async fn list_document_runs(
    pool: &PgPool,
    center_id: &str,
    document_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RunRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ocr_runs \
         WHERE center_id = $1::uuid \
           AND document_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(document_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} {RUN_FROM} \
         WHERE r.center_id = $1::uuid \
           AND r.document_id = $2::uuid \
           AND r.deleted_at IS NULL \
           AND d.deleted_at IS NULL \
         ORDER BY r.created_at DESC, r.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(document_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut runs = Vec::with_capacity(rows.len());
    for row in &rows {
        runs.push(run_from_row(row)?);
    }
    Ok((runs, total))
}

pub async fn list_runs(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RunRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ocr_runs r \
         JOIN ocr_documents d ON d.id = r.document_id \
         WHERE r.center_id = $1::uuid \
           AND r.deleted_at IS NULL \
           AND d.deleted_at IS NULL \
           AND ($2::text IS NULL OR r.status = $2)",
    )
    .bind(center_id)
    .bind(status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} {RUN_FROM} \
         WHERE r.center_id = $1::uuid \
           AND r.deleted_at IS NULL \
           AND d.deleted_at IS NULL \
           AND ($2::text IS NULL OR r.status = $2) \
         ORDER BY (r.status IN ('queued', 'processing')) DESC, \
                  (r.status = 'completed') DESC, \
                  r.created_at DESC, r.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut runs = Vec::with_capacity(rows.len());
    for row in &rows {
        runs.push(run_from_row(row)?);
    }
    Ok((runs, total))
}

pub async fn get_run(
    pool: &PgPool,
    center_id: &str,
    run_id: &str,
) -> Result<Option<RunRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} {RUN_FROM} \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL \
           AND d.deleted_at IS NULL"
    )))
    .bind(run_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(run_from_row).transpose()
}

pub async fn insert_run_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    document_id: &str,
    engine_label: &str,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO ocr_runs \
             (center_id, document_id, engine_label, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4::uuid, $4::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(document_id)
    .bind(engine_label)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Locks one run row and returns the fields the
/// lifecycle transitions decide on.
pub struct LockedRun {
    pub document_id: String,
    pub document_kind: String,
    pub engine_label: String,
    pub status: String,
    pub fields_total: i64,
    pub fields_pending: i64,
}

pub async fn lock_run_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    run_id: &str,
) -> Result<Option<LockedRun>, ApiError> {
    let row = sqlx::query(
        "SELECT r.document_id::text AS document_id, \
                d.document_kind, \
                r.engine_label, r.status, \
                (SELECT count(*) FROM ocr_extracted_fields f \
                 WHERE f.run_id = r.id \
                   AND f.deleted_at IS NULL) AS fields_total, \
                (SELECT count(*) FROM ocr_extracted_fields f \
                 WHERE f.run_id = r.id \
                   AND f.deleted_at IS NULL \
                   AND f.status = 'pending') AS fields_pending \
         FROM ocr_runs r \
         JOIN ocr_documents d ON d.id = r.document_id \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL \
           AND d.deleted_at IS NULL FOR UPDATE OF r",
    )
    .bind(run_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedRun {
            document_id: row.try_get("document_id")?,
            document_kind: row.try_get("document_kind")?,
            engine_label: row.try_get("engine_label")?,
            status: row.try_get("status")?,
            fields_total: row.try_get("fields_total")?,
            fields_pending: row.try_get("fields_pending")?,
        })
    })
    .transpose()
}

/// Moves one run to a new lifecycle status,
/// stamping start/completion/review times and
/// clearing the failure reason on requeue.
pub async fn set_run_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    run_id: &str,
    status: &str,
    failure_reason: Option<&str>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE ocr_runs SET \
             status = $3, \
             failure_reason = CASE \
                 WHEN $3 = 'failed' THEN $4 \
                 WHEN $3 = 'queued' THEN NULL \
                 ELSE failure_reason END, \
             started_at = CASE \
                 WHEN $3 = 'processing' THEN now() \
                 WHEN $3 = 'queued' THEN NULL \
                 ELSE started_at END, \
             completed_at = CASE \
                 WHEN $3 = 'completed' THEN now() \
                 WHEN $3 = 'queued' THEN NULL \
                 ELSE completed_at END, \
             reviewed_at = CASE \
                 WHEN $3 = 'reviewed' THEN now() \
                 ELSE reviewed_at END, \
             reviewed_by = CASE \
                 WHEN $3 = 'reviewed' THEN $5::uuid \
                 ELSE reviewed_by END, \
             updated_at = now(), updated_by = $5::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(run_id)
    .bind(center_id)
    .bind(status)
    .bind(failure_reason)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Extracted fields
// ---------------------------------------------------------------------

/// Whether another live field of the run already
/// holds the name.
pub async fn field_name_taken(
    pool: &PgPool,
    center_id: &str,
    run_id: &str,
    field_name: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM ocr_extracted_fields \
         WHERE center_id = $1::uuid \
           AND run_id = $2::uuid \
           AND field_name = $3 \
           AND deleted_at IS NULL \
           AND ($4::text IS NULL OR id <> $4::uuid)",
    )
    .bind(center_id)
    .bind(run_id)
    .bind(field_name)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_run_fields(
    pool: &PgPool,
    center_id: &str,
    run_id: &str,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<FieldRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ocr_extracted_fields \
         WHERE center_id = $1::uuid \
           AND run_id = $2::uuid \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR status = $3)",
    )
    .bind(center_id)
    .bind(run_id)
    .bind(status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FIELD_COLUMNS} {FIELD_FROM} \
         WHERE f.center_id = $1::uuid \
           AND f.run_id = $2::uuid \
           AND f.deleted_at IS NULL \
           AND r.deleted_at IS NULL \
           AND d.deleted_at IS NULL \
           AND ($3::text IS NULL OR f.status = $3) \
         ORDER BY (f.status = 'pending') DESC, \
                  f.confidence_percent ASC NULLS LAST, \
                  f.field_name ASC, f.id ASC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(run_id)
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut fields = Vec::with_capacity(rows.len());
    for row in &rows {
        fields.push(field_from_row(row)?);
    }
    Ok((fields, total))
}

pub async fn list_fields(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<FieldRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ocr_extracted_fields f \
         JOIN ocr_runs r ON r.id = f.run_id \
         JOIN ocr_documents d ON d.id = r.document_id \
         WHERE f.center_id = $1::uuid \
           AND f.deleted_at IS NULL \
           AND r.deleted_at IS NULL \
           AND d.deleted_at IS NULL \
           AND ($2::text IS NULL OR f.status = $2)",
    )
    .bind(center_id)
    .bind(status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FIELD_COLUMNS} {FIELD_FROM} \
         WHERE f.center_id = $1::uuid \
           AND f.deleted_at IS NULL \
           AND r.deleted_at IS NULL \
           AND d.deleted_at IS NULL \
           AND ($2::text IS NULL OR f.status = $2) \
         ORDER BY (f.status = 'pending') DESC, \
                  f.confidence_percent ASC NULLS LAST, \
                  f.created_at DESC, f.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut fields = Vec::with_capacity(rows.len());
    for row in &rows {
        fields.push(field_from_row(row)?);
    }
    Ok((fields, total))
}

pub async fn get_field(
    pool: &PgPool,
    center_id: &str,
    field_id: &str,
) -> Result<Option<FieldRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FIELD_COLUMNS} {FIELD_FROM} \
         WHERE f.id = $1::uuid AND f.center_id = $2::uuid \
           AND f.deleted_at IS NULL \
           AND r.deleted_at IS NULL \
           AND d.deleted_at IS NULL"
    )))
    .bind(field_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(field_from_row).transpose()
}

/// Validated field values ready to persist.
pub struct FieldFields {
    pub field_name: String,
    pub extracted_value: String,
    pub confidence_percent: Option<i32>,
    pub is_sensitive: bool,
}

pub async fn insert_field_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    run_id: &str,
    fields: &FieldFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO ocr_extracted_fields \
             (center_id, run_id, field_name, \
              extracted_value, confidence_percent, \
              is_sensitive, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(run_id)
    .bind(&fields.field_name)
    .bind(&fields.extracted_value)
    .bind(fields.confidence_percent)
    .bind(fields.is_sensitive)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_field_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    field_id: &str,
    fields: &FieldFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE ocr_extracted_fields SET \
             field_name = $3, extracted_value = $4, \
             confidence_percent = $5, is_sensitive = $6, \
             updated_at = now(), updated_by = $7::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(field_id)
    .bind(center_id)
    .bind(&fields.field_name)
    .bind(&fields.extracted_value)
    .bind(fields.confidence_percent)
    .bind(fields.is_sensitive)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_field_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    field_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE ocr_extracted_fields SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(field_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one field row and returns its run id,
/// sensitivity, confidence and status.
pub struct LockedField {
    pub run_id: String,
    pub is_sensitive: bool,
    pub confidence_percent: Option<i32>,
    pub status: String,
}

pub async fn lock_field_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    field_id: &str,
) -> Result<Option<LockedField>, ApiError> {
    let row = sqlx::query(
        "SELECT f.run_id::text AS run_id, f.is_sensitive, \
                f.confidence_percent, f.status \
         FROM ocr_extracted_fields f \
         JOIN ocr_runs r ON r.id = f.run_id \
         JOIN ocr_documents d ON d.id = r.document_id \
         WHERE f.id = $1::uuid AND f.center_id = $2::uuid \
           AND f.deleted_at IS NULL \
           AND r.deleted_at IS NULL \
           AND d.deleted_at IS NULL FOR UPDATE OF f",
    )
    .bind(field_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedField {
            run_id: row.try_get("run_id")?,
            is_sensitive: row.try_get("is_sensitive")?,
            confidence_percent: row.try_get("confidence_percent")?,
            status: row.try_get("status")?,
        })
    })
    .transpose()
}

/// Records one review decision on a pending
/// field, stamping the reviewer.
pub async fn review_field_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    field_id: &str,
    decision: &str,
    corrected_value: Option<&str>,
    review_note: Option<&str>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE ocr_extracted_fields SET \
             status = $3, corrected_value = $4, \
             review_note = $5, reviewed_at = now(), \
             reviewed_by = $6::uuid, \
             updated_at = now(), updated_by = $6::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(field_id)
    .bind(center_id)
    .bind(decision)
    .bind(corrected_value)
    .bind(review_note)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM ocr_documents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS documents_total, \
           (SELECT count(*) FROM ocr_documents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'registered') \
               AS documents_registered, \
           (SELECT count(*) FROM ocr_documents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'archived') AS documents_archived, \
           (SELECT count(*) FROM ocr_runs r \
            JOIN ocr_documents d ON d.id = r.document_id \
            WHERE r.center_id = $1::uuid \
              AND r.deleted_at IS NULL \
              AND d.deleted_at IS NULL) AS runs_total, \
           (SELECT count(*) FROM ocr_runs r \
            JOIN ocr_documents d ON d.id = r.document_id \
            WHERE r.center_id = $1::uuid \
              AND r.deleted_at IS NULL \
              AND d.deleted_at IS NULL \
              AND r.status = 'queued') AS runs_queued, \
           (SELECT count(*) FROM ocr_runs r \
            JOIN ocr_documents d ON d.id = r.document_id \
            WHERE r.center_id = $1::uuid \
              AND r.deleted_at IS NULL \
              AND d.deleted_at IS NULL \
              AND r.status = 'processing') AS runs_processing, \
           (SELECT count(*) FROM ocr_runs r \
            JOIN ocr_documents d ON d.id = r.document_id \
            WHERE r.center_id = $1::uuid \
              AND r.deleted_at IS NULL \
              AND d.deleted_at IS NULL \
              AND r.status = 'completed') AS runs_completed, \
           (SELECT count(*) FROM ocr_runs r \
            JOIN ocr_documents d ON d.id = r.document_id \
            WHERE r.center_id = $1::uuid \
              AND r.deleted_at IS NULL \
              AND d.deleted_at IS NULL \
              AND r.status = 'failed') AS runs_failed, \
           (SELECT count(*) FROM ocr_runs r \
            JOIN ocr_documents d ON d.id = r.document_id \
            WHERE r.center_id = $1::uuid \
              AND r.deleted_at IS NULL \
              AND d.deleted_at IS NULL \
              AND r.status = 'reviewed') AS runs_reviewed, \
           (SELECT count(*) FROM ocr_extracted_fields f \
            JOIN ocr_runs r ON r.id = f.run_id \
            JOIN ocr_documents d ON d.id = r.document_id \
            WHERE f.center_id = $1::uuid \
              AND f.deleted_at IS NULL \
              AND r.deleted_at IS NULL \
              AND d.deleted_at IS NULL) AS fields_total, \
           (SELECT count(*) FROM ocr_extracted_fields f \
            JOIN ocr_runs r ON r.id = f.run_id \
            JOIN ocr_documents d ON d.id = r.document_id \
            WHERE f.center_id = $1::uuid \
              AND f.deleted_at IS NULL \
              AND r.deleted_at IS NULL \
              AND d.deleted_at IS NULL \
              AND f.status = 'pending') AS fields_pending, \
           (SELECT count(*) FROM ocr_extracted_fields f \
            JOIN ocr_runs r ON r.id = f.run_id \
            JOIN ocr_documents d ON d.id = r.document_id \
            WHERE f.center_id = $1::uuid \
              AND f.deleted_at IS NULL \
              AND r.deleted_at IS NULL \
              AND d.deleted_at IS NULL \
              AND f.status = 'approved') AS fields_approved, \
           (SELECT count(*) FROM ocr_extracted_fields f \
            JOIN ocr_runs r ON r.id = f.run_id \
            JOIN ocr_documents d ON d.id = r.document_id \
            WHERE f.center_id = $1::uuid \
              AND f.deleted_at IS NULL \
              AND r.deleted_at IS NULL \
              AND d.deleted_at IS NULL \
              AND f.status = 'corrected') AS fields_corrected, \
           (SELECT count(*) FROM ocr_extracted_fields f \
            JOIN ocr_runs r ON r.id = f.run_id \
            JOIN ocr_documents d ON d.id = r.document_id \
            WHERE f.center_id = $1::uuid \
              AND f.deleted_at IS NULL \
              AND r.deleted_at IS NULL \
              AND d.deleted_at IS NULL \
              AND f.status = 'rejected') AS fields_rejected, \
           (SELECT count(*) FROM ocr_extracted_fields f \
            JOIN ocr_runs r ON r.id = f.run_id \
            JOIN ocr_documents d ON d.id = r.document_id \
            WHERE f.center_id = $1::uuid \
              AND f.deleted_at IS NULL \
              AND r.deleted_at IS NULL \
              AND d.deleted_at IS NULL \
              AND f.status = 'pending' \
              AND f.is_sensitive) AS fields_sensitive_pending, \
           (SELECT CASE WHEN count(f.confidence_percent) = 0 \
                        THEN NULL \
                        ELSE sum(f.confidence_percent)::bigint \
                             / count(f.confidence_percent) END \
            FROM ocr_extracted_fields f \
            JOIN ocr_runs r ON r.id = f.run_id \
            JOIN ocr_documents d ON d.id = r.document_id \
            WHERE f.center_id = $1::uuid \
              AND f.deleted_at IS NULL \
              AND r.deleted_at IS NULL \
              AND d.deleted_at IS NULL) \
               AS average_confidence_percent",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        documents_total: row.try_get("documents_total")?,
        documents_registered: row.try_get("documents_registered")?,
        documents_archived: row.try_get("documents_archived")?,
        runs_total: row.try_get("runs_total")?,
        runs_queued: row.try_get("runs_queued")?,
        runs_processing: row.try_get("runs_processing")?,
        runs_completed: row.try_get("runs_completed")?,
        runs_failed: row.try_get("runs_failed")?,
        runs_reviewed: row.try_get("runs_reviewed")?,
        fields_total: row.try_get("fields_total")?,
        fields_pending: row.try_get("fields_pending")?,
        fields_approved: row.try_get("fields_approved")?,
        fields_corrected: row.try_get("fields_corrected")?,
        fields_rejected: row.try_get("fields_rejected")?,
        fields_sensitive_pending: row.try_get("fields_sensitive_pending")?,
        average_confidence_percent: row.try_get("average_confidence_percent")?,
    })
}

pub async fn audit_tx(
    tx: &mut Tx<'_>,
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
