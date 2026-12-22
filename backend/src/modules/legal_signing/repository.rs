//! SQL repository for the legal document
//! signing registry (feature 78): every query
//! is scoped by the caller's `center_id`, and
//! writes run inside the service transaction
//! together with their audit rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

/// One legal document of a center, with signer
/// rollups. Only the file reference and its
/// SHA-256 hash are stored, never the file.
#[derive(Debug, Clone)]
pub struct DocumentRow {
    pub id: String,
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    pub document_kind: String,
    pub status: String,
    pub file_reference: Option<String>,
    pub file_hash_sha256: Option<String>,
    pub signing_deadline: Option<String>,
    pub overdue: bool,
    pub signers_total: i64,
    pub signers_signed: i64,
    pub signers_pending: i64,
    pub sent_at: Option<String>,
    pub completed_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One signing party of a legal document.
#[derive(Debug, Clone)]
pub struct SignerRow {
    pub id: String,
    pub document_id: String,
    pub document_code: Option<String>,
    pub document_title: Option<String>,
    pub document_status: Option<String>,
    pub signer_name: String,
    pub signer_role: String,
    pub signer_email: Option<String>,
    pub signing_order: i32,
    pub status: String,
    pub signed_at: Option<String>,
    pub signature_reference: Option<String>,
    pub rejection_reason: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Registry counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub documents_total: i64,
    pub documents_draft: i64,
    pub documents_pending: i64,
    pub documents_signed: i64,
    pub documents_rejected: i64,
    pub documents_expired: i64,
    pub documents_cancelled: i64,
    pub documents_overdue: i64,
    pub signers_total: i64,
    pub signers_pending: i64,
    pub signers_signed: i64,
    pub signers_rejected: i64,
}

const DOCUMENT_COLUMNS: &str = "d.id::text AS id, d.code, d.title, \
    d.description, d.document_kind, d.status, \
    d.file_reference, d.file_hash_sha256, \
    d.signing_deadline::text AS signing_deadline, \
    (d.status = 'pending_signature' \
     AND d.signing_deadline IS NOT NULL \
     AND d.signing_deadline < CURRENT_DATE) AS overdue, \
    (SELECT count(*) FROM legal_document_signers s \
     WHERE s.document_id = d.id \
       AND s.deleted_at IS NULL) AS signers_total, \
    (SELECT count(*) FROM legal_document_signers s \
     WHERE s.document_id = d.id \
       AND s.deleted_at IS NULL \
       AND s.status = 'signed') AS signers_signed, \
    (SELECT count(*) FROM legal_document_signers s \
     WHERE s.document_id = d.id \
       AND s.deleted_at IS NULL \
       AND s.status = 'pending') AS signers_pending, \
    d.sent_at::text AS sent_at, \
    d.completed_at::text AS completed_at, \
    u.full_name AS created_by_name, \
    d.created_at::text AS created_at, \
    d.updated_at::text AS updated_at";

const DOCUMENT_FROM: &str = "FROM legal_documents d \
    LEFT JOIN users u ON u.id = d.created_by";

const SIGNER_COLUMNS: &str = "s.id::text AS id, \
    s.document_id::text AS document_id, \
    d.code AS document_code, d.title AS document_title, \
    d.status AS document_status, \
    s.signer_name, s.signer_role, s.signer_email, \
    s.signing_order, s.status, \
    s.signed_at::text AS signed_at, \
    s.signature_reference, s.rejection_reason, \
    s.created_at::text AS created_at, \
    s.updated_at::text AS updated_at";

const SIGNER_FROM: &str = "FROM legal_document_signers s \
    LEFT JOIN legal_documents d ON d.id = s.document_id";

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
        signing_deadline: row.try_get("signing_deadline")?,
        overdue: row.try_get("overdue")?,
        signers_total: row.try_get("signers_total")?,
        signers_signed: row.try_get("signers_signed")?,
        signers_pending: row.try_get("signers_pending")?,
        sent_at: row.try_get("sent_at")?,
        completed_at: row.try_get("completed_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn signer_from_row(row: &sqlx::postgres::PgRow) -> Result<SignerRow, ApiError> {
    Ok(SignerRow {
        id: row.try_get("id")?,
        document_id: row.try_get("document_id")?,
        document_code: row.try_get("document_code")?,
        document_title: row.try_get("document_title")?,
        document_status: row.try_get("document_status")?,
        signer_name: row.try_get("signer_name")?,
        signer_role: row.try_get("signer_role")?,
        signer_email: row.try_get("signer_email")?,
        signing_order: row.try_get("signing_order")?,
        status: row.try_get("status")?,
        signed_at: row.try_get("signed_at")?,
        signature_reference: row.try_get("signature_reference")?,
        rejection_reason: row.try_get("rejection_reason")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Whether another live document of this center
/// already uses the code.
pub async fn code_taken(
    pool: &PgPool,
    center_id: &str,
    code: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM legal_documents \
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
        "SELECT count(*) FROM legal_documents \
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
         ORDER BY (d.status = 'pending_signature') DESC, \
                  d.signing_deadline ASC NULLS LAST, \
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
    pub file_reference: Option<String>,
    pub file_hash_sha256: Option<String>,
    pub signing_deadline: Option<String>,
}

pub async fn insert_document_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &DocumentFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO legal_documents \
             (center_id, code, title, description, \
              document_kind, file_reference, \
              file_hash_sha256, signing_deadline, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, \
                 $8::date, $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.code)
    .bind(&fields.title)
    .bind(&fields.description)
    .bind(&fields.document_kind)
    .bind(&fields.file_reference)
    .bind(&fields.file_hash_sha256)
    .bind(&fields.signing_deadline)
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
        "UPDATE legal_documents SET \
             code = $3, title = $4, description = $5, \
             document_kind = $6, file_reference = $7, \
             file_hash_sha256 = $8, \
             signing_deadline = $9::date, \
             updated_at = now(), updated_by = $10::uuid \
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
    .bind(&fields.signing_deadline)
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
    pub has_file: bool,
    pub signing_deadline: Option<String>,
    pub deadline_passed: bool,
    pub signers_total: i64,
    pub signers_signed: i64,
    pub signers_pending: i64,
}

pub async fn lock_document_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    document_id: &str,
) -> Result<Option<LockedDocument>, ApiError> {
    let row = sqlx::query(
        "SELECT d.document_kind, d.status, \
                d.file_reference IS NOT NULL AS has_file, \
                d.signing_deadline::text AS signing_deadline, \
                (d.signing_deadline IS NOT NULL \
                 AND d.signing_deadline < CURRENT_DATE) \
                    AS deadline_passed, \
                (SELECT count(*) FROM legal_document_signers s \
                 WHERE s.document_id = d.id \
                   AND s.deleted_at IS NULL) AS signers_total, \
                (SELECT count(*) FROM legal_document_signers s \
                 WHERE s.document_id = d.id \
                   AND s.deleted_at IS NULL \
                   AND s.status = 'signed') AS signers_signed, \
                (SELECT count(*) FROM legal_document_signers s \
                 WHERE s.document_id = d.id \
                   AND s.deleted_at IS NULL \
                   AND s.status = 'pending') AS signers_pending \
         FROM legal_documents d \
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
            has_file: row.try_get("has_file")?,
            signing_deadline: row.try_get("signing_deadline")?,
            deadline_passed: row.try_get("deadline_passed")?,
            signers_total: row.try_get("signers_total")?,
            signers_signed: row.try_get("signers_signed")?,
            signers_pending: row.try_get("signers_pending")?,
        })
    })
    .transpose()
}

/// Moves one document to a new lifecycle status,
/// stamping sent/completed times where the
/// transition implies them.
pub async fn set_document_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    document_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE legal_documents SET \
             status = $3, \
             sent_at = CASE WHEN $3 = 'pending_signature' \
                            THEN now() ELSE sent_at END, \
             completed_at = CASE \
                 WHEN $3 IN ('signed', 'rejected') \
                 THEN now() ELSE completed_at END, \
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
        "UPDATE legal_documents SET deleted_at = now(), \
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

/// Whether another live signer of the document
/// already holds the signing step.
pub async fn signing_order_taken(
    pool: &PgPool,
    center_id: &str,
    document_id: &str,
    signing_order: i32,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM legal_document_signers \
         WHERE center_id = $1::uuid \
           AND document_id = $2::uuid \
           AND signing_order = $3 \
           AND deleted_at IS NULL \
           AND ($4::text IS NULL OR id <> $4::uuid)",
    )
    .bind(center_id)
    .bind(document_id)
    .bind(signing_order)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_document_signers(
    pool: &PgPool,
    center_id: &str,
    document_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SignerRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM legal_document_signers \
         WHERE center_id = $1::uuid \
           AND document_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(document_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SIGNER_COLUMNS} {SIGNER_FROM} \
         WHERE s.center_id = $1::uuid \
           AND s.document_id = $2::uuid \
           AND s.deleted_at IS NULL \
         ORDER BY s.signing_order ASC, s.created_at ASC, s.id ASC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(document_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut signers = Vec::with_capacity(rows.len());
    for row in &rows {
        signers.push(signer_from_row(row)?);
    }
    Ok((signers, total))
}

pub async fn list_signers(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SignerRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM legal_document_signers s \
         JOIN legal_documents d ON d.id = s.document_id \
         WHERE s.center_id = $1::uuid \
           AND s.deleted_at IS NULL \
           AND d.deleted_at IS NULL \
           AND ($2::text IS NULL OR s.status = $2)",
    )
    .bind(center_id)
    .bind(status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SIGNER_COLUMNS} {SIGNER_FROM} \
         WHERE s.center_id = $1::uuid \
           AND s.deleted_at IS NULL \
           AND d.deleted_at IS NULL \
           AND ($2::text IS NULL OR s.status = $2) \
         ORDER BY (s.status = 'pending') DESC, \
                  d.signing_deadline ASC NULLS LAST, \
                  s.signing_order ASC, s.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut signers = Vec::with_capacity(rows.len());
    for row in &rows {
        signers.push(signer_from_row(row)?);
    }
    Ok((signers, total))
}

pub async fn get_signer(
    pool: &PgPool,
    center_id: &str,
    signer_id: &str,
) -> Result<Option<SignerRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SIGNER_COLUMNS} {SIGNER_FROM} \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL"
    )))
    .bind(signer_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(signer_from_row).transpose()
}

/// Validated signer fields ready to persist.
pub struct SignerFields {
    pub signer_name: String,
    pub signer_role: String,
    pub signer_email: Option<String>,
    pub signing_order: i32,
}

pub async fn insert_signer_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    document_id: &str,
    fields: &SignerFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO legal_document_signers \
             (center_id, document_id, signer_name, \
              signer_role, signer_email, signing_order, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(document_id)
    .bind(&fields.signer_name)
    .bind(&fields.signer_role)
    .bind(&fields.signer_email)
    .bind(fields.signing_order)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_signer_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    signer_id: &str,
    fields: &SignerFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE legal_document_signers SET \
             signer_name = $3, signer_role = $4, \
             signer_email = $5, signing_order = $6, \
             updated_at = now(), updated_by = $7::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(signer_id)
    .bind(center_id)
    .bind(&fields.signer_name)
    .bind(&fields.signer_role)
    .bind(&fields.signer_email)
    .bind(fields.signing_order)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_signer_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    signer_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE legal_document_signers SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(signer_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one signer row and returns its document
/// id, role, order and status.
pub struct LockedSigner {
    pub document_id: String,
    pub signer_role: String,
    pub signing_order: i32,
    pub status: String,
}

pub async fn lock_signer_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    signer_id: &str,
) -> Result<Option<LockedSigner>, ApiError> {
    let row = sqlx::query(
        "SELECT document_id::text AS document_id, \
                signer_role, signing_order, status \
         FROM legal_document_signers \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(signer_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedSigner {
            document_id: row.try_get("document_id")?,
            signer_role: row.try_get("signer_role")?,
            signing_order: row.try_get("signing_order")?,
            status: row.try_get("status")?,
        })
    })
    .transpose()
}

/// Whether an earlier signing step of the
/// document is still pending, which blocks a
/// later signer under sequential signing.
pub async fn earlier_signer_pending_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    document_id: &str,
    signing_order: i32,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM legal_document_signers \
         WHERE center_id = $1::uuid \
           AND document_id = $2::uuid \
           AND signing_order < $3 \
           AND status = 'pending' \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(document_id)
    .bind(signing_order)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(found.is_some())
}

pub async fn mark_signer_signed_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    signer_id: &str,
    signature_reference: Option<&str>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE legal_document_signers SET \
             status = 'signed', signed_at = now(), \
             signature_reference = $3, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(signer_id)
    .bind(center_id)
    .bind(signature_reference)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn mark_signer_rejected_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    signer_id: &str,
    rejection_reason: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE legal_document_signers SET \
             status = 'rejected', rejection_reason = $3, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(signer_id)
    .bind(center_id)
    .bind(rejection_reason)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Moves every still-pending signer of one
/// document to a terminal status (cancelled or
/// expired) and returns how many moved.
pub async fn close_pending_signers_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    document_id: &str,
    status: &str,
) -> Result<u64, ApiError> {
    let result = sqlx::query(
        "UPDATE legal_document_signers SET \
             status = $3, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE center_id = $1::uuid \
           AND document_id = $2::uuid \
           AND status = 'pending' \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(document_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(result.rows_affected())
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM legal_documents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS documents_total, \
           (SELECT count(*) FROM legal_documents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'draft') AS documents_draft, \
           (SELECT count(*) FROM legal_documents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'pending_signature') \
               AS documents_pending, \
           (SELECT count(*) FROM legal_documents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'signed') AS documents_signed, \
           (SELECT count(*) FROM legal_documents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'rejected') \
               AS documents_rejected, \
           (SELECT count(*) FROM legal_documents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'expired') \
               AS documents_expired, \
           (SELECT count(*) FROM legal_documents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'cancelled') \
               AS documents_cancelled, \
           (SELECT count(*) FROM legal_documents \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'pending_signature' \
              AND signing_deadline IS NOT NULL \
              AND signing_deadline < CURRENT_DATE) \
               AS documents_overdue, \
           (SELECT count(*) FROM legal_document_signers s \
            JOIN legal_documents d ON d.id = s.document_id \
            WHERE s.center_id = $1::uuid \
              AND s.deleted_at IS NULL \
              AND d.deleted_at IS NULL) AS signers_total, \
           (SELECT count(*) FROM legal_document_signers s \
            JOIN legal_documents d ON d.id = s.document_id \
            WHERE s.center_id = $1::uuid \
              AND s.deleted_at IS NULL \
              AND d.deleted_at IS NULL \
              AND s.status = 'pending') AS signers_pending, \
           (SELECT count(*) FROM legal_document_signers s \
            JOIN legal_documents d ON d.id = s.document_id \
            WHERE s.center_id = $1::uuid \
              AND s.deleted_at IS NULL \
              AND d.deleted_at IS NULL \
              AND s.status = 'signed') AS signers_signed, \
           (SELECT count(*) FROM legal_document_signers s \
            JOIN legal_documents d ON d.id = s.document_id \
            WHERE s.center_id = $1::uuid \
              AND s.deleted_at IS NULL \
              AND d.deleted_at IS NULL \
              AND s.status = 'rejected') AS signers_rejected",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        documents_total: row.try_get("documents_total")?,
        documents_draft: row.try_get("documents_draft")?,
        documents_pending: row.try_get("documents_pending")?,
        documents_signed: row.try_get("documents_signed")?,
        documents_rejected: row.try_get("documents_rejected")?,
        documents_expired: row.try_get("documents_expired")?,
        documents_cancelled: row.try_get("documents_cancelled")?,
        documents_overdue: row.try_get("documents_overdue")?,
        signers_total: row.try_get("signers_total")?,
        signers_pending: row.try_get("signers_pending")?,
        signers_signed: row.try_get("signers_signed")?,
        signers_rejected: row.try_get("signers_rejected")?,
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
