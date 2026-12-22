//! Service layer for the document OCR
//! registry (feature 75): scanned identity and
//! credential documents, OCR runs (queued /
//! processing / completed / failed / reviewed)
//! and extracted fields awaiting staff review
//! (pending / approved / corrected / rejected).
//! Handlers authenticate and check the
//! permission; this layer re-checks the matrix
//! role from the caller's roles, so a custom
//! role holding a permission alone reaches
//! nothing.
//!
//! Boundary: the registry runs no OCR engine,
//! stores no file and sends no data outside the
//! center. The engine is a manually stated
//! label (`manual` / `not_run` until a real
//! engine is approved) and staff record each
//! extracted field and review decision; only
//! the file reference and its SHA-256 hash are
//! registered. Sensitive values are masked on
//! list reads and the full value is returned
//! only by the manager-only field detail and
//! by manager write responses. Audit rows
//! carry kinds, statuses, sensitivity and
//! counts only -- never titles, references,
//! hashes, field names or values. The document
//! library and legal signing keep their own
//! modules and are not duplicated here.
//!
//! Assumptions pending the owner's word: the
//! document kinds, the registered/archived
//! lifecycle, one active run per document,
//! fields recorded only on a completed run, the
//! sensitive field-name set, masking in lists,
//! and the roles.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::document_ocr::repository::{
    self, DocumentFields, DocumentRow, FieldFields, FieldRow, RunRow, SummaryRow,
};

pub const DOCUMENT_KINDS: [&str; 7] = [
    "identity_card",
    "passport",
    "birth_certificate",
    "diploma",
    "certificate",
    "transcript",
    "other",
];
pub const DOCUMENT_STATUSES: [&str; 2] = ["registered", "archived"];
pub const RUN_STATUSES: [&str; 5] = ["queued", "processing", "completed", "failed", "reviewed"];
pub const FIELD_STATUSES: [&str; 4] = ["pending", "approved", "corrected", "rejected"];
pub const REVIEW_DECISIONS: [&str; 3] = ["approved", "corrected", "rejected"];

/// Field names that are always sensitive, even
/// when the caller states otherwise: document
/// numbers and direct personal identifiers.
pub const SENSITIVE_FIELD_NAMES: [&str; 14] = [
    "document_number",
    "identity_number",
    "id_number",
    "national_id",
    "passport_number",
    "cccd",
    "cmnd",
    "phone",
    "phone_number",
    "email",
    "date_of_birth",
    "birth_date",
    "address",
    "residence_address",
];

/// Roles that may read the registry.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage documents, runs and
/// fields, review fields and read full
/// sensitive values.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

/// Authenticated caller with matrix roles, built
/// by the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn has_role(&self, roles: &[&str]) -> bool {
        self.roles.iter().any(|role| roles.contains(&role.as_str()))
    }

    fn is_reader(&self) -> bool {
        self.has_role(&READER_ROLES)
    }

    pub fn is_manager(&self) -> bool {
        self.has_role(&MANAGER_ROLES)
    }
}

fn require_reader(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_reader() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

fn require_manager(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_manager() {
        Ok(())
    } else {
        Err(permission_denied())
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

fn document_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "OCR_DOCUMENT_NOT_FOUND",
        "The requested scanned document does not exist.",
    )
}

fn run_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "OCR_RUN_NOT_FOUND",
        "The requested OCR run does not exist.",
    )
}

fn field_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "OCR_FIELD_NOT_FOUND",
        "The requested extracted field does not exist.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "OCR_INVALID_TRANSITION",
        "The document, OCR run or extracted field cannot move to that state from its current state.",
    )
}

fn code_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "OCR_DOCUMENT_CODE_ALREADY_EXISTS",
        "Another scanned document of this center already uses that code.",
    )
}

fn run_already_active() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "OCR_RUN_ALREADY_ACTIVE",
        "Another OCR run of this document is still queued or processing.",
    )
}

fn run_not_ready(message: &'static str) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "OCR_RUN_NOT_READY",
        message,
    )
}

fn field_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "OCR_FIELD_ALREADY_EXISTS",
        "Another extracted field of this run already holds that field name.",
    )
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

/// One scanned document stated by staff. The
/// file itself is never uploaded here: only its
/// reference and SHA-256 hash are registered,
/// and both are required.
pub struct DocumentInput {
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    pub document_kind: Option<String>,
    pub file_reference: String,
    pub file_hash_sha256: String,
}

/// One OCR run stated by staff. No engine runs
/// in this slice; the label says how the fields
/// were produced (`manual`, `not_run`, ...).
pub struct RunInput {
    pub engine_label: Option<String>,
}

/// A run lifecycle move stated by staff. The
/// failure reason is required for `failed` and
/// stays out of the audit row.
pub struct RunTransitionInput {
    pub to_status: String,
    pub failure_reason: Option<String>,
}

/// One extracted field recorded by staff.
pub struct FieldInput {
    pub field_name: String,
    pub extracted_value: String,
    pub confidence_percent: Option<i32>,
    pub is_sensitive: Option<bool>,
}

/// A review decision on one pending field. The
/// corrected value and note stay out of the
/// audit row.
pub struct ReviewInput {
    pub decision: String,
    pub corrected_value: Option<String>,
    pub review_note: Option<String>,
}

// ---------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------

fn clean_label(value: &str, max: usize, message: &'static str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if cleaned.is_empty() || cleaned.chars().count() > max {
        return Err(ApiError::validation(message));
    }
    Ok(cleaned)
}

fn clean_optional(
    value: Option<String>,
    max: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if cleaned.is_empty() {
                Ok(None)
            } else if cleaned.chars().count() > max {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(cleaned))
            }
        }
    }
}

fn clean_choice(
    value: Option<String>,
    allowed: &[&str],
    default: &str,
    message: &'static str,
) -> Result<String, ApiError> {
    match value {
        None => Ok(default.to_string()),
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if allowed.contains(&cleaned.as_str()) {
                Ok(cleaned)
            } else {
                Err(ApiError::validation(message))
            }
        }
    }
}

fn clean_required_choice(
    value: &str,
    allowed: &[&str],
    message: &'static str,
) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if allowed.contains(&cleaned.as_str()) {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(message))
    }
}

fn parse_id(value: &str) -> Result<String, ApiError> {
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation("The id must be a UUID."))
    }
}

/// Document codes are stable registry numbers:
/// letters, digits, underscores and dashes,
/// starting with a letter or digit, kept in the
/// case staff stated (for example `CCCD-2026-01`).
pub fn clean_code(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    let valid = (2..=80).contains(&cleaned.chars().count())
        && cleaned.chars().all(|ch| {
            ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '/' || ch == '.'
        })
        && cleaned
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric());
    if valid {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "code must be 2-80 letters, digits, underscores, dashes, slashes or dots.",
        ))
    }
}

/// A SHA-256 hash is exactly 64 hexadecimal
/// characters; it is normalized to lowercase so
/// the same file always registers identically.
pub fn clean_sha256(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_ascii_lowercase();
    if cleaned.len() == 64 && cleaned.chars().all(|ch| ch.is_ascii_hexdigit()) {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "fileHashSha256 must be 64 hexadecimal characters.",
        ))
    }
}

/// Engine labels are short lowercase slugs
/// (`manual`, `not_run`): a label only, never a
/// credential, URL or provider configuration.
pub fn clean_engine_label(value: Option<String>) -> Result<String, ApiError> {
    let cleaned = match clean_optional(
        value,
        80,
        "engineLabel must be 2-80 lowercase letters, digits, underscores or dashes.",
    )? {
        None => return Ok("manual".to_string()),
        Some(cleaned) => cleaned.to_ascii_lowercase(),
    };
    let valid = (2..=80).contains(&cleaned.chars().count())
        && cleaned
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
        && cleaned
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric());
    if valid {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "engineLabel must be 2-80 lowercase letters, digits, underscores or dashes.",
        ))
    }
}

/// Field names are lowercase snake_case so the
/// same extracted field is named identically
/// across runs (`full_name`, `document_number`).
pub fn clean_field_name(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_ascii_lowercase();
    let valid = (1..=80).contains(&cleaned.chars().count())
        && cleaned
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
        && cleaned
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase());
    if valid {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "fieldName must be 1-80 lowercase letters, digits or underscores, starting with a letter.",
        ))
    }
}

/// Whether a field name is always sensitive.
pub fn is_sensitive_field_name(field_name: &str) -> bool {
    SENSITIVE_FIELD_NAMES.contains(&field_name)
}

/// Masks one sensitive value for list reads:
/// only the last four characters stay visible,
/// and short values hide entirely.
pub fn mask_value(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() <= 4 {
        "••••".to_string()
    } else {
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("••••{tail}")
    }
}

/// Masks the sensitive values of one field row
/// in place for a list read.
fn mask_field(row: &mut FieldRow) {
    if row.is_sensitive {
        row.extracted_value = mask_value(&row.extracted_value);
        if let Some(corrected) = &row.corrected_value {
            row.corrected_value = Some(mask_value(corrected));
        }
    }
}

/// Allowed run lifecycle moves. `reviewed` is
/// terminal; a failed run may be requeued, and
/// a completed run closes as reviewed only once
/// every field holds a decision.
pub fn run_transition_allowed(from_status: &str, to_status: &str) -> bool {
    matches!(
        (from_status, to_status),
        ("queued", "processing")
            | ("queued", "failed")
            | ("processing", "completed")
            | ("processing", "failed")
            | ("failed", "queued")
            | ("completed", "reviewed")
    )
}

async fn validate_document_fields(
    pool: &PgPool,
    caller: &Caller,
    input: DocumentInput,
    except_id: Option<&str>,
) -> Result<DocumentFields, ApiError> {
    let code = clean_code(&input.code)?;
    if repository::code_taken(pool, &caller.center_id, &code, except_id).await? {
        return Err(code_already_exists());
    }
    Ok(DocumentFields {
        code,
        title: clean_label(&input.title, 200, "title must be 1-200 characters.")?,
        description: clean_optional(
            input.description,
            500,
            "description must be at most 500 characters.",
        )?,
        document_kind: clean_choice(
            input.document_kind,
            &DOCUMENT_KINDS,
            "other",
            "documentKind must be identity_card, passport, birth_certificate, diploma, certificate, transcript or other.",
        )?,
        file_reference: clean_label(
            &input.file_reference,
            500,
            "fileReference must be 1-500 characters.",
        )?,
        file_hash_sha256: clean_sha256(&input.file_hash_sha256)?,
    })
}

async fn validate_field_fields(
    pool: &PgPool,
    caller: &Caller,
    run_id: &str,
    input: FieldInput,
    except_id: Option<&str>,
) -> Result<FieldFields, ApiError> {
    let field_name = clean_field_name(&input.field_name)?;
    if repository::field_name_taken(pool, &caller.center_id, run_id, &field_name, except_id).await?
    {
        return Err(field_already_exists());
    }
    if let Some(confidence) = input.confidence_percent {
        if !(0..=100).contains(&confidence) {
            return Err(ApiError::validation(
                "confidencePercent must be an integer between 0 and 100.",
            ));
        }
    }
    Ok(FieldFields {
        // Known sensitive names can never be
        // stated non-sensitive.
        is_sensitive: is_sensitive_field_name(&field_name) || input.is_sensitive.unwrap_or(false),
        field_name,
        extracted_value: clean_label(
            &input.extracted_value,
            500,
            "extractedValue must be 1-500 characters.",
        )?,
        confidence_percent: input.confidence_percent,
    })
}

// ---------------------------------------------------------------------
// Documents
// ---------------------------------------------------------------------

pub async fn list_documents(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    document_kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<DocumentRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &DOCUMENT_STATUSES,
            "status must be registered or archived.",
        )?;
    }
    if let Some(document_kind) = document_kind {
        clean_required_choice(
            document_kind,
            &DOCUMENT_KINDS,
            "documentKind must be identity_card, passport, birth_certificate, diploma, certificate, transcript or other.",
        )?;
    }
    repository::list_documents(
        pool,
        &caller.center_id,
        status,
        document_kind,
        limit,
        offset,
    )
    .await
}

pub async fn get_document(
    pool: &PgPool,
    caller: &Caller,
    document_id: &str,
) -> Result<DocumentRow, ApiError> {
    require_reader(caller)?;
    let document_id = parse_id(document_id).map_err(|_| document_not_found())?;
    repository::get_document(pool, &caller.center_id, &document_id)
        .await?
        .ok_or_else(document_not_found)
}

pub async fn create_document(
    pool: &PgPool,
    caller: &Caller,
    input: DocumentInput,
) -> Result<DocumentRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_document_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let document_id =
        repository::insert_document_tx(&mut tx, &caller.center_id, &caller.user_id, &fields)
            .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "document_ocr.document_created",
        "ocr_document",
        &document_id,
        serde_json::json!({
            "documentKind": fields.document_kind,
            "status": "registered",
        }),
    )
    .await?;
    tx.commit().await?;
    get_document(pool, caller, &document_id).await
}

/// Replaces one registered document that has no
/// OCR run yet. Once a run exists the registered
/// file reference and hash freeze, so extracted
/// fields can never point at a different scan
/// than the one staff reviewed.
pub async fn update_document(
    pool: &PgPool,
    caller: &Caller,
    document_id: &str,
    input: DocumentInput,
) -> Result<DocumentRow, ApiError> {
    require_manager(caller)?;
    let document_id = parse_id(document_id).map_err(|_| document_not_found())?;
    let fields = validate_document_fields(pool, caller, input, Some(&document_id)).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_document_tx(&mut tx, &caller.center_id, &document_id)
        .await?
        .ok_or_else(document_not_found)?;
    if locked.status != "registered" || locked.runs_total > 0 {
        return Err(invalid_transition());
    }
    repository::update_document_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &document_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "document_ocr.document_updated",
        "ocr_document",
        &document_id,
        serde_json::json!({
            "documentKind": fields.document_kind,
            "status": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    get_document(pool, caller, &document_id).await
}

/// Archives one registered document. An active
/// run or a field still awaiting review blocks
/// archiving, so review work is never stranded.
pub async fn archive_document(
    pool: &PgPool,
    caller: &Caller,
    document_id: &str,
) -> Result<DocumentRow, ApiError> {
    require_manager(caller)?;
    let document_id = parse_id(document_id).map_err(|_| document_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_document_tx(&mut tx, &caller.center_id, &document_id)
        .await?
        .ok_or_else(document_not_found)?;
    if locked.status != "registered" || locked.runs_active > 0 || locked.fields_pending > 0 {
        return Err(invalid_transition());
    }
    repository::set_document_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &document_id,
        "archived",
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "document_ocr.document_archived",
        "ocr_document",
        &document_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "status": "archived",
            "runsTotal": locked.runs_total,
        }),
    )
    .await?;
    tx.commit().await?;
    get_document(pool, caller, &document_id).await
}

/// Restores one archived document to registered.
pub async fn restore_document(
    pool: &PgPool,
    caller: &Caller,
    document_id: &str,
) -> Result<DocumentRow, ApiError> {
    require_manager(caller)?;
    let document_id = parse_id(document_id).map_err(|_| document_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_document_tx(&mut tx, &caller.center_id, &document_id)
        .await?
        .ok_or_else(document_not_found)?;
    if locked.status != "archived" {
        return Err(invalid_transition());
    }
    repository::set_document_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &document_id,
        "registered",
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "document_ocr.document_restored",
        "ocr_document",
        &document_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "status": "registered",
            "runsTotal": locked.runs_total,
        }),
    )
    .await?;
    tx.commit().await?;
    get_document(pool, caller, &document_id).await
}

/// Soft-deletes one archived document, or a
/// registered document with no OCR run yet; a
/// document with run history is archived first.
pub async fn delete_document(
    pool: &PgPool,
    caller: &Caller,
    document_id: &str,
) -> Result<DocumentRow, ApiError> {
    require_manager(caller)?;
    let document_id = parse_id(document_id).map_err(|_| document_not_found())?;
    let document = get_document(pool, caller, &document_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_document_tx(&mut tx, &caller.center_id, &document_id)
        .await?
        .ok_or_else(document_not_found)?;
    let deletable =
        locked.status == "archived" || (locked.status == "registered" && locked.runs_total == 0);
    if !deletable {
        return Err(invalid_transition());
    }
    repository::delete_document_tx(&mut tx, &caller.center_id, &caller.user_id, &document_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "document_ocr.document_deleted",
        "ocr_document",
        &document_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "status": locked.status,
            "runsTotal": locked.runs_total,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(document)
}

// ---------------------------------------------------------------------
// Runs
// ---------------------------------------------------------------------

pub async fn list_document_runs(
    pool: &PgPool,
    caller: &Caller,
    document_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RunRow>, i64), ApiError> {
    require_reader(caller)?;
    let document = get_document(pool, caller, document_id).await?;
    repository::list_document_runs(pool, &caller.center_id, &document.id, limit, offset).await
}

pub async fn list_runs(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RunRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &RUN_STATUSES,
            "status must be queued, processing, completed, failed or reviewed.",
        )?;
    }
    repository::list_runs(pool, &caller.center_id, status, limit, offset).await
}

pub async fn get_run(pool: &PgPool, caller: &Caller, run_id: &str) -> Result<RunRow, ApiError> {
    require_reader(caller)?;
    let run_id = parse_id(run_id).map_err(|_| run_not_found())?;
    repository::get_run(pool, &caller.center_id, &run_id)
        .await?
        .ok_or_else(run_not_found)
}

/// Queues one OCR run on a registered document.
/// No engine runs: the run waits for staff to
/// move it through its lifecycle and record the
/// extracted fields. One active run per document.
pub async fn create_run(
    pool: &PgPool,
    caller: &Caller,
    document_id: &str,
    input: RunInput,
) -> Result<RunRow, ApiError> {
    require_manager(caller)?;
    let document_id = parse_id(document_id).map_err(|_| document_not_found())?;
    let engine_label = clean_engine_label(input.engine_label)?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_document_tx(&mut tx, &caller.center_id, &document_id)
        .await?
        .ok_or_else(document_not_found)?;
    if locked.status != "registered" {
        return Err(invalid_transition());
    }
    if locked.runs_active > 0 {
        return Err(run_already_active());
    }
    let run_id = repository::insert_run_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &document_id,
        &engine_label,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "document_ocr.run_created",
        "ocr_run",
        &run_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "engineLabel": engine_label,
            "status": "queued",
        }),
    )
    .await?;
    tx.commit().await?;
    get_run(pool, caller, &run_id).await
}

/// Moves one run through its lifecycle:
/// queued to processing, processing to completed
/// or failed, failed back to queued, and
/// completed to reviewed once at least one field
/// exists and none is still pending.
pub async fn transition_run(
    pool: &PgPool,
    caller: &Caller,
    run_id: &str,
    input: RunTransitionInput,
) -> Result<RunRow, ApiError> {
    require_manager(caller)?;
    let to_status = clean_required_choice(
        &input.to_status,
        &RUN_STATUSES,
        "toStatus must be queued, processing, completed, failed or reviewed.",
    )?;
    let failure_reason = clean_optional(
        input.failure_reason,
        500,
        "failureReason must be at most 500 characters.",
    )?;
    if to_status == "failed" && failure_reason.is_none() {
        return Err(ApiError::validation(
            "failureReason is required when a run fails.",
        ));
    }
    if to_status != "failed" && failure_reason.is_some() {
        return Err(ApiError::validation(
            "failureReason is only stated when a run fails.",
        ));
    }
    let run_id = parse_id(run_id).map_err(|_| run_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_run_tx(&mut tx, &caller.center_id, &run_id)
        .await?
        .ok_or_else(run_not_found)?;
    if !run_transition_allowed(&locked.status, &to_status) {
        return Err(invalid_transition());
    }
    if to_status == "reviewed" {
        if locked.fields_total < 1 {
            return Err(run_not_ready(
                "Record at least one extracted field before closing the run as reviewed.",
            ));
        }
        if locked.fields_pending > 0 {
            return Err(run_not_ready(
                "Every extracted field needs a review decision before the run closes as reviewed.",
            ));
        }
    }
    repository::set_run_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &run_id,
        &to_status,
        failure_reason.as_deref(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "document_ocr.run_transitioned",
        "ocr_run",
        &run_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "engineLabel": locked.engine_label,
            "fromStatus": locked.status,
            "toStatus": to_status,
            "fieldsTotal": locked.fields_total,
            "fieldsPending": locked.fields_pending,
        }),
    )
    .await?;
    tx.commit().await?;
    get_run(pool, caller, &run_id).await
}

// ---------------------------------------------------------------------
// Extracted fields
// ---------------------------------------------------------------------

/// Lists the fields of one run with sensitive
/// values masked, pending and lowest confidence
/// first so review starts where it matters.
pub async fn list_run_fields(
    pool: &PgPool,
    caller: &Caller,
    run_id: &str,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<FieldRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &FIELD_STATUSES,
            "status must be pending, approved, corrected or rejected.",
        )?;
    }
    let run = get_run(pool, caller, run_id).await?;
    let (mut fields, total) =
        repository::list_run_fields(pool, &caller.center_id, &run.id, status, limit, offset)
            .await?;
    for field in &mut fields {
        mask_field(field);
    }
    Ok((fields, total))
}

/// Lists fields across runs with sensitive
/// values masked.
pub async fn list_fields(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<FieldRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &FIELD_STATUSES,
            "status must be pending, approved, corrected or rejected.",
        )?;
    }
    let (mut fields, total) =
        repository::list_fields(pool, &caller.center_id, status, limit, offset).await?;
    for field in &mut fields {
        mask_field(field);
    }
    Ok((fields, total))
}

/// Reads one field with its full value. Manager
/// only: list reads mask sensitive values, so
/// the unmasked value needs the manage role.
pub async fn get_field(
    pool: &PgPool,
    caller: &Caller,
    field_id: &str,
) -> Result<FieldRow, ApiError> {
    require_manager(caller)?;
    let field_id = parse_id(field_id).map_err(|_| field_not_found())?;
    repository::get_field(pool, &caller.center_id, &field_id)
        .await?
        .ok_or_else(field_not_found)
}

/// Internal full read for manager write
/// responses; the caller was already checked.
async fn get_field_full(
    pool: &PgPool,
    caller: &Caller,
    field_id: &str,
) -> Result<FieldRow, ApiError> {
    repository::get_field(pool, &caller.center_id, field_id)
        .await?
        .ok_or_else(field_not_found)
}

/// Records one extracted field on a completed
/// run. Fields freeze once the run is reviewed.
pub async fn create_field(
    pool: &PgPool,
    caller: &Caller,
    run_id: &str,
    input: FieldInput,
) -> Result<FieldRow, ApiError> {
    require_manager(caller)?;
    let run_id = parse_id(run_id).map_err(|_| run_not_found())?;
    let fields = validate_field_fields(pool, caller, &run_id, input, None).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_run_tx(&mut tx, &caller.center_id, &run_id)
        .await?
        .ok_or_else(run_not_found)?;
    if locked.status != "completed" {
        return Err(invalid_transition());
    }
    let field_id = repository::insert_field_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &run_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "document_ocr.field_added",
        "ocr_extracted_field",
        &field_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "engineLabel": locked.engine_label,
            "isSensitive": fields.is_sensitive,
            "confidencePercent": fields.confidence_percent,
            "status": "pending",
        }),
    )
    .await?;
    tx.commit().await?;
    get_field_full(pool, caller, &field_id).await
}

/// Replaces one pending field of a completed
/// run; a reviewed field is history.
pub async fn update_field(
    pool: &PgPool,
    caller: &Caller,
    field_id: &str,
    input: FieldInput,
) -> Result<FieldRow, ApiError> {
    require_manager(caller)?;
    let field_id = parse_id(field_id).map_err(|_| field_not_found())?;
    let existing = get_field_full(pool, caller, &field_id).await?;
    let fields =
        validate_field_fields(pool, caller, &existing.run_id, input, Some(&field_id)).await?;
    let mut tx = pool.begin().await?;
    let locked_field = repository::lock_field_tx(&mut tx, &caller.center_id, &field_id)
        .await?
        .ok_or_else(field_not_found)?;
    let locked_run = repository::lock_run_tx(&mut tx, &caller.center_id, &locked_field.run_id)
        .await?
        .ok_or_else(run_not_found)?;
    if locked_run.status != "completed" || locked_field.status != "pending" {
        return Err(invalid_transition());
    }
    repository::update_field_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &field_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "document_ocr.field_updated",
        "ocr_extracted_field",
        &field_id,
        serde_json::json!({
            "documentKind": locked_run.document_kind,
            "isSensitive": fields.is_sensitive,
            "confidencePercent": fields.confidence_percent,
            "status": locked_field.status,
        }),
    )
    .await?;
    tx.commit().await?;
    get_field_full(pool, caller, &field_id).await
}

/// Soft-deletes one pending field of a completed
/// run; a reviewed field is history.
pub async fn delete_field(
    pool: &PgPool,
    caller: &Caller,
    field_id: &str,
) -> Result<FieldRow, ApiError> {
    require_manager(caller)?;
    let field_id = parse_id(field_id).map_err(|_| field_not_found())?;
    let field = get_field_full(pool, caller, &field_id).await?;
    let mut tx = pool.begin().await?;
    let locked_field = repository::lock_field_tx(&mut tx, &caller.center_id, &field_id)
        .await?
        .ok_or_else(field_not_found)?;
    let locked_run = repository::lock_run_tx(&mut tx, &caller.center_id, &locked_field.run_id)
        .await?
        .ok_or_else(run_not_found)?;
    if locked_run.status != "completed" || locked_field.status != "pending" {
        return Err(invalid_transition());
    }
    repository::delete_field_tx(&mut tx, &caller.center_id, &caller.user_id, &field_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "document_ocr.field_deleted",
        "ocr_extracted_field",
        &field_id,
        serde_json::json!({
            "documentKind": locked_run.document_kind,
            "isSensitive": locked_field.is_sensitive,
            "confidencePercent": locked_field.confidence_percent,
            "status": locked_field.status,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(field)
}

/// Records one review decision on a pending
/// field: approved keeps the extracted value,
/// corrected states the replacement value and
/// rejected discards the field. The reviewer is
/// stamped on the row.
pub async fn review_field(
    pool: &PgPool,
    caller: &Caller,
    field_id: &str,
    input: ReviewInput,
) -> Result<FieldRow, ApiError> {
    require_manager(caller)?;
    let decision = clean_required_choice(
        &input.decision,
        &REVIEW_DECISIONS,
        "decision must be approved, corrected or rejected.",
    )?;
    let corrected_value = clean_optional(
        input.corrected_value,
        500,
        "correctedValue must be at most 500 characters.",
    )?;
    if decision == "corrected" && corrected_value.is_none() {
        return Err(ApiError::validation(
            "correctedValue is required when a field is corrected.",
        ));
    }
    if decision != "corrected" && corrected_value.is_some() {
        return Err(ApiError::validation(
            "correctedValue is only stated when a field is corrected.",
        ));
    }
    let review_note = clean_optional(
        input.review_note,
        500,
        "reviewNote must be at most 500 characters.",
    )?;
    let field_id = parse_id(field_id).map_err(|_| field_not_found())?;
    let mut tx = pool.begin().await?;
    let locked_field = repository::lock_field_tx(&mut tx, &caller.center_id, &field_id)
        .await?
        .ok_or_else(field_not_found)?;
    let locked_run = repository::lock_run_tx(&mut tx, &caller.center_id, &locked_field.run_id)
        .await?
        .ok_or_else(run_not_found)?;
    if locked_run.status != "completed" || locked_field.status != "pending" {
        return Err(invalid_transition());
    }
    repository::review_field_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &field_id,
        &decision,
        corrected_value.as_deref(),
        review_note.as_deref(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "document_ocr.field_reviewed",
        "ocr_extracted_field",
        &field_id,
        serde_json::json!({
            "documentKind": locked_run.document_kind,
            "decision": decision,
            "isSensitive": locked_field.is_sensitive,
            "confidencePercent": locked_field.confidence_percent,
            "fieldsPending": locked_run.fields_pending - 1,
        }),
    )
    .await?;
    tx.commit().await?;
    get_field_full(pool, caller, &field_id).await
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_and_hash_validation() {
        assert_eq!(clean_code(" CCCD-2026-01 ").unwrap(), "CCCD-2026-01");
        assert!(clean_code("-leading").is_err());
        assert!(clean_code("có dấu").is_err());
        assert!(clean_code("x").is_err());
        let hash = "a".repeat(64);
        assert_eq!(clean_sha256(&hash.to_ascii_uppercase()).unwrap(), hash);
        assert!(clean_sha256(&"a".repeat(63)).is_err());
        assert!(clean_sha256(&"g".repeat(64)).is_err());
    }

    #[test]
    fn engine_label_and_field_name_validation() {
        assert_eq!(clean_engine_label(None).unwrap(), "manual");
        assert_eq!(
            clean_engine_label(Some(" Not_Run ".to_string())).unwrap(),
            "not_run"
        );
        assert!(clean_engine_label(Some("https://example.com".to_string())).is_err());
        assert!(clean_engine_label(Some("a".to_string())).is_err());
        assert_eq!(
            clean_field_name(" Document_Number ").unwrap(),
            "document_number"
        );
        assert!(clean_field_name("1name").is_err());
        assert!(clean_field_name("full name").is_err());
        assert!(clean_field_name("").is_err());
    }

    #[test]
    fn sensitive_names_and_masking() {
        assert!(is_sensitive_field_name("document_number"));
        assert!(is_sensitive_field_name("cccd"));
        assert!(is_sensitive_field_name("date_of_birth"));
        assert!(!is_sensitive_field_name("full_name"));
        assert!(!is_sensitive_field_name("school_name"));
        assert_eq!(mask_value("079201001234"), "••••1234");
        assert_eq!(mask_value("1234"), "••••");
        assert_eq!(mask_value("ab"), "••••");
        assert_eq!(mask_value("Nguyễn Văn A"), "••••ăn A");
    }

    #[test]
    fn run_lifecycle_moves() {
        assert!(run_transition_allowed("queued", "processing"));
        assert!(run_transition_allowed("queued", "failed"));
        assert!(run_transition_allowed("processing", "completed"));
        assert!(run_transition_allowed("processing", "failed"));
        assert!(run_transition_allowed("failed", "queued"));
        assert!(run_transition_allowed("completed", "reviewed"));
        assert!(!run_transition_allowed("queued", "completed"));
        assert!(!run_transition_allowed("queued", "reviewed"));
        assert!(!run_transition_allowed("completed", "queued"));
        assert!(!run_transition_allowed("reviewed", "queued"));
        assert!(!run_transition_allowed("failed", "completed"));
    }
}

/// Database-backed scenario tests. They are
/// ignored in the plain unit run and executed by
/// the CI `Integration (real PostgreSQL)` job
/// against its ephemeral database
/// (`DATABASE_URL`), where startup has already
/// applied every migration. Each test seeds its
/// own center so tests stay parallel-safe.
#[cfg(test)]
mod integration_tests {
    use super::*;

    #[expect(
        clippy::struct_field_names,
        reason = "every fixture field is the id of the seeded row it names"
    )]
    struct Fixture {
        center_id: String,
        manager_id: String,
        coordinator_id: String,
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
        let slug = format!("document-ocr-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Document OCR Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [
            ("manager", "ACADEMIC_MANAGER"),
            ("coordinator", "CLASS_COORDINATOR"),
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
            manager_id: user_ids[0].clone(),
            coordinator_id: user_ids[1].clone(),
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, role: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec![role.to_string()],
        }
    }

    fn document_input(code: &str) -> DocumentInput {
        DocumentInput {
            code: code.to_string(),
            title: "Căn cước công dân học viên".to_string(),
            description: None,
            document_kind: Some("identity_card".to_string()),
            file_reference: "drive://ocr/cccd-2026-01.pdf".to_string(),
            file_hash_sha256: "a".repeat(64),
        }
    }

    fn transition(to_status: &str) -> RunTransitionInput {
        RunTransitionInput {
            to_status: to_status.to_string(),
            failure_reason: None,
        }
    }

    fn field_input(name: &str, value: &str, confidence: Option<i32>) -> FieldInput {
        FieldInput {
            field_name: name.to_string(),
            extracted_value: value.to_string(),
            confidence_percent: confidence,
            is_sensitive: None,
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn ocr_review_lifecycle_flow() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // Coordinators read but never manage.
        let denied = create_document(&pool, &coordinator, document_input("CCCD-2026-01"))
            .await
            .expect_err("coordinator cannot manage documents");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let document = create_document(&pool, &manager, document_input("CCCD-2026-01"))
            .await
            .expect("create document");
        assert_eq!(document.status, "registered");
        let duplicate = create_document(&pool, &manager, document_input("CCCD-2026-01"))
            .await
            .expect_err("duplicate code rejected");
        assert_eq!(duplicate.code, "OCR_DOCUMENT_CODE_ALREADY_EXISTS");

        let run = create_run(
            &pool,
            &manager,
            &document.id,
            RunInput { engine_label: None },
        )
        .await
        .expect("queue run");
        assert_eq!(run.status, "queued");
        assert_eq!(run.engine_label, "manual");
        let active = create_run(
            &pool,
            &manager,
            &document.id,
            RunInput { engine_label: None },
        )
        .await
        .expect_err("second active run rejected");
        assert_eq!(active.code, "OCR_RUN_ALREADY_ACTIVE");

        // The document freezes once a run exists,
        // and fields wait for a completed run.
        let frozen = update_document(
            &pool,
            &manager,
            &document.id,
            document_input("CCCD-2026-02"),
        )
        .await
        .expect_err("document with a run cannot be edited");
        assert_eq!(frozen.code, "OCR_INVALID_TRANSITION");
        let early = create_field(
            &pool,
            &manager,
            &run.id,
            field_input("full_name", "Nguyễn Văn A", Some(95)),
        )
        .await
        .expect_err("queued run rejects fields");
        assert_eq!(early.code, "OCR_INVALID_TRANSITION");
        let skipped = transition_run(&pool, &manager, &run.id, transition("completed"))
            .await
            .expect_err("queued run cannot complete directly");
        assert_eq!(skipped.code, "OCR_INVALID_TRANSITION");

        transition_run(&pool, &manager, &run.id, transition("processing"))
            .await
            .expect("start run");
        let completed = transition_run(&pool, &manager, &run.id, transition("completed"))
            .await
            .expect("complete run");
        assert!(completed.started_at.is_some());
        assert!(completed.completed_at.is_some());

        // A completed run with no fields cannot
        // close as reviewed.
        let not_ready = transition_run(&pool, &manager, &run.id, transition("reviewed"))
            .await
            .expect_err("run without fields cannot be reviewed");
        assert_eq!(not_ready.code, "OCR_RUN_NOT_READY");

        let name = create_field(
            &pool,
            &manager,
            &run.id,
            field_input("full_name", "Nguyễn Văn A", Some(95)),
        )
        .await
        .expect("add name field");
        assert!(!name.is_sensitive);
        let number = create_field(
            &pool,
            &manager,
            &run.id,
            field_input("document_number", "079201001234", Some(80)),
        )
        .await
        .expect("add document number field");
        // Known sensitive names are forced sensitive.
        assert!(number.is_sensitive);
        let duplicate = create_field(
            &pool,
            &manager,
            &run.id,
            field_input("full_name", "Trần Thị B", None),
        )
        .await
        .expect_err("duplicate field name rejected");
        assert_eq!(duplicate.code, "OCR_FIELD_ALREADY_EXISTS");

        // List reads mask sensitive values for
        // every reader; the full value needs the
        // manager detail read.
        let (listed, total) = list_run_fields(&pool, &coordinator, &run.id, None, 20, 0)
            .await
            .expect("coordinator lists fields");
        assert_eq!(total, 2);
        let listed_number = listed
            .iter()
            .find(|field| field.field_name == "document_number")
            .expect("document number listed");
        assert_eq!(listed_number.extracted_value, "••••1234");
        let denied = get_field(&pool, &coordinator, &number.id)
            .await
            .expect_err("coordinator cannot read the full value");
        assert_eq!(denied.code, "PERMISSION_DENIED");
        let full = get_field(&pool, &manager, &number.id)
            .await
            .expect("manager reads the full value");
        assert_eq!(full.extracted_value, "079201001234");

        // Pending fields block closing the run.
        let not_ready = transition_run(&pool, &manager, &run.id, transition("reviewed"))
            .await
            .expect_err("pending fields block review close");
        assert_eq!(not_ready.code, "OCR_RUN_NOT_READY");

        let approved = review_field(
            &pool,
            &manager,
            &name.id,
            ReviewInput {
                decision: "approved".to_string(),
                corrected_value: None,
                review_note: None,
            },
        )
        .await
        .expect("approve name field");
        assert_eq!(approved.status, "approved");
        assert!(approved.reviewed_by_name.is_some());
        assert!(approved.reviewed_at.is_some());
        let corrected = review_field(
            &pool,
            &manager,
            &number.id,
            ReviewInput {
                decision: "corrected".to_string(),
                corrected_value: Some("079201001235".to_string()),
                review_note: Some("Đối chiếu bản gốc".to_string()),
            },
        )
        .await
        .expect("correct document number field");
        assert_eq!(corrected.status, "corrected");
        assert_eq!(corrected.corrected_value.as_deref(), Some("079201001235"));

        let reviewed = transition_run(&pool, &manager, &run.id, transition("reviewed"))
            .await
            .expect("close run as reviewed");
        assert_eq!(reviewed.status, "reviewed");
        assert!(reviewed.reviewed_at.is_some());
        assert_eq!(reviewed.fields_total, 2);
        assert_eq!(reviewed.fields_pending, 0);
        assert_eq!(reviewed.average_confidence_percent, Some(87));

        // A reviewed run is terminal and its fields
        // freeze.
        let frozen = create_field(
            &pool,
            &manager,
            &run.id,
            field_input("birth_place", "Hà Nội", None),
        )
        .await
        .expect_err("reviewed run rejects new fields");
        assert_eq!(frozen.code, "OCR_INVALID_TRANSITION");

        // Archiving now works; deleting needs the
        // archived state first.
        let blocked = delete_document(&pool, &manager, &document.id)
            .await
            .expect_err("registered document with history cannot be deleted");
        assert_eq!(blocked.code, "OCR_INVALID_TRANSITION");
        let archived = archive_document(&pool, &manager, &document.id)
            .await
            .expect("archive document");
        assert_eq!(archived.status, "archived");
        assert!(archived.archived_at.is_some());

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.documents_total, 1);
        assert_eq!(summary.documents_archived, 1);
        assert_eq!(summary.runs_reviewed, 1);
        assert_eq!(summary.fields_total, 2);
        assert_eq!(summary.fields_approved, 1);
        assert_eq!(summary.fields_corrected, 1);
        assert_eq!(summary.fields_pending, 0);
        assert_eq!(summary.average_confidence_percent, Some(87));
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn failure_requeue_reject_and_restore_flow() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");

        let document = create_document(&pool, &manager, document_input("HC-2026-01"))
            .await
            .expect("create document");
        let run = create_run(
            &pool,
            &manager,
            &document.id,
            RunInput {
                engine_label: Some("not_run".to_string()),
            },
        )
        .await
        .expect("queue run");
        assert_eq!(run.engine_label, "not_run");

        // Failing needs a reason; requeue clears it.
        let no_reason = transition_run(&pool, &manager, &run.id, transition("failed"))
            .await
            .expect_err("failure needs a reason");
        assert_eq!(no_reason.code, "VALIDATION_FAILED");
        let failed = transition_run(
            &pool,
            &manager,
            &run.id,
            RunTransitionInput {
                to_status: "failed".to_string(),
                failure_reason: Some("Ảnh mờ, chưa đọc được".to_string()),
            },
        )
        .await
        .expect("fail run");
        assert_eq!(failed.status, "failed");
        assert!(failed.failure_reason.is_some());
        let requeued = transition_run(&pool, &manager, &run.id, transition("queued"))
            .await
            .expect("requeue run");
        assert_eq!(requeued.status, "queued");
        assert!(requeued.failure_reason.is_none());
        assert!(requeued.started_at.is_none());

        transition_run(&pool, &manager, &run.id, transition("processing"))
            .await
            .expect("start run");
        transition_run(&pool, &manager, &run.id, transition("completed"))
            .await
            .expect("complete run");
        let field = create_field(
            &pool,
            &manager,
            &run.id,
            field_input("passport_number", "C1234567", Some(60)),
        )
        .await
        .expect("add passport field");
        assert!(field.is_sensitive);

        // Archiving is blocked while a field waits.
        let blocked = archive_document(&pool, &manager, &document.id)
            .await
            .expect_err("pending field blocks archiving");
        assert_eq!(blocked.code, "OCR_INVALID_TRANSITION");

        let rejected = review_field(
            &pool,
            &manager,
            &field.id,
            ReviewInput {
                decision: "rejected".to_string(),
                corrected_value: None,
                review_note: Some("Không đọc rõ".to_string()),
            },
        )
        .await
        .expect("reject field");
        assert_eq!(rejected.status, "rejected");
        transition_run(&pool, &manager, &run.id, transition("reviewed"))
            .await
            .expect("close run as reviewed");

        archive_document(&pool, &manager, &document.id)
            .await
            .expect("archive document");
        let restored = restore_document(&pool, &manager, &document.id)
            .await
            .expect("restore document");
        assert_eq!(restored.status, "registered");
        assert!(restored.archived_at.is_none());

        let summary = summary(&pool, &manager).await.expect("summary");
        assert_eq!(summary.documents_registered, 1);
        assert_eq!(summary.runs_reviewed, 1);
        assert_eq!(summary.fields_rejected, 1);
        assert_eq!(summary.fields_sensitive_pending, 0);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn other_center_is_isolated() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let other_manager = caller(&other, &other.manager_id, "ACADEMIC_MANAGER");

        let document = create_document(&pool, &manager, document_input("CCCD-2026-01"))
            .await
            .expect("create document");
        let run = create_run(
            &pool,
            &manager,
            &document.id,
            RunInput { engine_label: None },
        )
        .await
        .expect("queue run");
        transition_run(&pool, &manager, &run.id, transition("processing"))
            .await
            .expect("start run");
        transition_run(&pool, &manager, &run.id, transition("completed"))
            .await
            .expect("complete run");
        let field = create_field(
            &pool,
            &manager,
            &run.id,
            field_input("full_name", "Nguyễn Văn A", None),
        )
        .await
        .expect("add field");

        let hidden = get_document(&pool, &other_manager, &document.id)
            .await
            .expect_err("other center cannot see the document");
        assert_eq!(hidden.code, "OCR_DOCUMENT_NOT_FOUND");
        let hidden = get_run(&pool, &other_manager, &run.id)
            .await
            .expect_err("other center cannot see the run");
        assert_eq!(hidden.code, "OCR_RUN_NOT_FOUND");
        let hidden = get_field(&pool, &other_manager, &field.id)
            .await
            .expect_err("other center cannot see the field");
        assert_eq!(hidden.code, "OCR_FIELD_NOT_FOUND");

        // The same code is free in the other center.
        create_document(&pool, &other_manager, document_input("CCCD-2026-01"))
            .await
            .expect("same code in other center");
    }
}
