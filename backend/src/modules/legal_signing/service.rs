//! Service layer for the legal document
//! signing registry (feature 78): legal
//! documents with signing parties in sequential
//! order and a draft / `pending_signature` /
//! signed / rejected / expired / cancelled
//! lifecycle. Handlers authenticate and check
//! the permission; this layer re-checks the
//! matrix role from the caller's roles, so a
//! custom role holding a permission alone
//! reaches nothing.
//!
//! Boundary: the registry calls no external
//! digital-signature provider, sends no
//! notification and asserts no legal validity.
//! Staff record each signing outcome (with an
//! optional signature reference); only the file
//! reference and its SHA-256 hash are stored,
//! never the file itself. Training contracts
//! and issued certificates keep their own
//! modules and are not duplicated here.
//!
//! Assumptions pending the owner's word: the
//! document kinds, signer roles, sequential
//! signing order, the date-only deadline, the
//! staff-recorded outcome model and the roles.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::legal_signing::repository::{
    self, DocumentFields, DocumentRow, SignerFields, SignerRow, SummaryRow,
};

pub const DOCUMENT_KINDS: [&str; 7] = [
    "contract_addendum",
    "consent_form",
    "commitment",
    "minutes",
    "decision",
    "authorization",
    "other",
];
pub const DOCUMENT_STATUSES: [&str; 6] = [
    "draft",
    "pending_signature",
    "signed",
    "rejected",
    "expired",
    "cancelled",
];
pub const SIGNER_ROLES: [&str; 7] = [
    "center_representative",
    "student",
    "parent",
    "teacher",
    "partner",
    "witness",
    "other",
];
pub const SIGNER_STATUSES: [&str; 5] = ["pending", "signed", "rejected", "expired", "cancelled"];

/// Roles that may read the registry.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage documents and signers
/// and record signing outcomes.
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
        "LEGAL_DOCUMENT_NOT_FOUND",
        "The requested legal document does not exist.",
    )
}

fn signer_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "LEGAL_SIGNER_NOT_FOUND",
        "The requested signing party does not exist.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "LEGAL_SIGNING_INVALID_TRANSITION",
        "The document or signing party cannot move to that state from its current state.",
    )
}

fn code_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "LEGAL_DOCUMENT_CODE_ALREADY_EXISTS",
        "Another legal document of this center already uses that code.",
    )
}

fn signing_order_taken() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "LEGAL_SIGNING_ORDER_ALREADY_EXISTS",
        "Another signing party of this document already holds that signing step.",
    )
}

fn document_not_ready(message: &'static str) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "LEGAL_DOCUMENT_NOT_READY",
        message,
    )
}

fn signer_out_of_order() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "LEGAL_SIGNER_OUT_OF_ORDER",
        "An earlier signing step is still pending; signing is sequential by order.",
    )
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

/// One legal document stated by staff. The file
/// itself is never uploaded here: only its
/// reference and SHA-256 hash are registered,
/// and both must be present together.
pub struct DocumentInput {
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    pub document_kind: Option<String>,
    pub file_reference: Option<String>,
    pub file_hash_sha256: Option<String>,
    pub signing_deadline: Option<String>,
}

/// One signing party of a document.
pub struct SignerInput {
    pub signer_name: String,
    pub signer_role: Option<String>,
    pub signer_email: Option<String>,
    pub signing_order: Option<i32>,
}

/// A signing outcome recorded by staff.
pub struct SignInput {
    pub signature_reference: Option<String>,
}

/// A rejection recorded by staff; the reason is
/// required and stays out of the audit row.
pub struct RejectInput {
    pub rejection_reason: String,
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
/// case staff stated (for example `PL-2026-01`).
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

/// Whether a `YYYY-MM-DD` string is a real
/// calendar date, leap years included. The
/// deadline is date-only by design, so no
/// timezone conversion can shift it.
pub fn is_valid_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<u32> { value[range].parse().ok() };
    let (Some(year), Some(month), Some(day)) = (digits(0..4), digits(5..7), digits(8..10)) else {
        return false;
    };
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        _ => 28,
    };
    day <= month_days
}

fn clean_deadline(value: Option<String>) -> Result<Option<String>, ApiError> {
    match clean_optional(value, 10, "signingDeadline must be a YYYY-MM-DD date.")? {
        None => Ok(None),
        Some(cleaned) if is_valid_date(&cleaned) => Ok(Some(cleaned)),
        Some(_) => Err(ApiError::validation(
            "signingDeadline must be a real YYYY-MM-DD date.",
        )),
    }
}

fn clean_email(value: Option<String>) -> Result<Option<String>, ApiError> {
    match clean_optional(value, 254, "signerEmail must be at most 254 characters.")? {
        None => Ok(None),
        Some(cleaned) => {
            let mut parts = cleaned.split('@');
            let valid = matches!(
                (parts.next(), parts.next(), parts.next()),
                (Some(local), Some(domain), None)
                    if !local.is_empty()
                        && domain.contains('.')
                        && !domain.starts_with('.')
                        && !domain.ends_with('.')
                        && !cleaned.contains(char::is_whitespace)
            );
            if valid {
                Ok(Some(cleaned.to_ascii_lowercase()))
            } else {
                Err(ApiError::validation(
                    "signerEmail must be a valid email address.",
                ))
            }
        }
    }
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
    let file_reference = clean_optional(
        input.file_reference,
        500,
        "fileReference must be at most 500 characters.",
    )?;
    let file_hash_sha256 = match clean_optional(
        input.file_hash_sha256,
        64,
        "fileHashSha256 must be 64 hexadecimal characters.",
    )? {
        None => None,
        Some(raw) => Some(clean_sha256(&raw)?),
    };
    if file_reference.is_none() != file_hash_sha256.is_none() {
        return Err(ApiError::validation(
            "fileReference and fileHashSha256 must be stated together.",
        ));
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
            "documentKind must be contract_addendum, consent_form, commitment, minutes, decision, authorization or other.",
        )?,
        file_reference,
        file_hash_sha256,
        signing_deadline: clean_deadline(input.signing_deadline)?,
    })
}

async fn validate_signer_fields(
    pool: &PgPool,
    caller: &Caller,
    document_id: &str,
    input: SignerInput,
    except_id: Option<&str>,
) -> Result<SignerFields, ApiError> {
    let signing_order = input.signing_order.unwrap_or(1);
    if !(1..=20).contains(&signing_order) {
        return Err(ApiError::validation(
            "signingOrder must be between 1 and 20.",
        ));
    }
    if repository::signing_order_taken(
        pool,
        &caller.center_id,
        document_id,
        signing_order,
        except_id,
    )
    .await?
    {
        return Err(signing_order_taken());
    }
    Ok(SignerFields {
        signer_name: clean_label(
            &input.signer_name,
            160,
            "signerName must be 1-160 characters.",
        )?,
        signer_role: clean_choice(
            input.signer_role,
            &SIGNER_ROLES,
            "other",
            "signerRole must be center_representative, student, parent, teacher, partner, witness or other.",
        )?,
        signer_email: clean_email(input.signer_email)?,
        signing_order,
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
            "status must be draft, pending_signature, signed, rejected, expired or cancelled.",
        )?;
    }
    if let Some(document_kind) = document_kind {
        clean_required_choice(
            document_kind,
            &DOCUMENT_KINDS,
            "documentKind must be contract_addendum, consent_form, commitment, minutes, decision, authorization or other.",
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
        "legal_signing.document_created",
        "legal_document",
        &document_id,
        serde_json::json!({
            "documentKind": fields.document_kind,
            "status": "draft",
            "hasFile": fields.file_reference.is_some(),
            "hasDeadline": fields.signing_deadline.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_document(pool, caller, &document_id).await
}

/// Replaces one draft document. Once sent, the
/// registered file reference, hash and deadline
/// are frozen, so a signed flow can never point
/// at a different file than the parties saw.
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
    if locked.status != "draft" {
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
        "legal_signing.document_updated",
        "legal_document",
        &document_id,
        serde_json::json!({
            "documentKind": fields.document_kind,
            "status": locked.status,
            "hasFile": fields.file_reference.is_some(),
            "hasDeadline": fields.signing_deadline.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_document(pool, caller, &document_id).await
}

/// Sends one draft into signing: it needs a
/// registered file (reference plus hash), at
/// least one signing party and a deadline that
/// has not already passed.
pub async fn send_document(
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
    if locked.status != "draft" {
        return Err(invalid_transition());
    }
    if !locked.has_file {
        return Err(document_not_ready(
            "Register the file reference and its SHA-256 hash before sending the document for signing.",
        ));
    }
    if locked.signers_total < 1 {
        return Err(document_not_ready(
            "Add at least one signing party before sending the document for signing.",
        ));
    }
    if locked.deadline_passed {
        return Err(document_not_ready(
            "The signing deadline has already passed; move it before sending.",
        ));
    }
    repository::set_document_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &document_id,
        "pending_signature",
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "legal_signing.document_sent",
        "legal_document",
        &document_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "status": "pending_signature",
            "signersTotal": locked.signers_total,
            "hasDeadline": locked.signing_deadline.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_document(pool, caller, &document_id).await
}

/// Cancels one draft or pending document; its
/// still-pending signers are cancelled with it,
/// signed steps stay as history.
pub async fn cancel_document(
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
    if !matches!(locked.status.as_str(), "draft" | "pending_signature") {
        return Err(invalid_transition());
    }
    let closed = repository::close_pending_signers_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &document_id,
        "cancelled",
    )
    .await?;
    repository::set_document_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &document_id,
        "cancelled",
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "legal_signing.document_cancelled",
        "legal_document",
        &document_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "status": "cancelled",
            "signersSigned": locked.signers_signed,
            "signersClosed": closed,
        }),
    )
    .await?;
    tx.commit().await?;
    get_document(pool, caller, &document_id).await
}

/// Expires one pending document whose signing
/// deadline has passed; its still-pending
/// signers expire with it.
pub async fn expire_document(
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
    if locked.status != "pending_signature" || !locked.deadline_passed {
        return Err(invalid_transition());
    }
    let closed = repository::close_pending_signers_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &document_id,
        "expired",
    )
    .await?;
    repository::set_document_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &document_id,
        "expired",
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "legal_signing.document_expired",
        "legal_document",
        &document_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "status": "expired",
            "signersSigned": locked.signers_signed,
            "signersClosed": closed,
        }),
    )
    .await?;
    tx.commit().await?;
    get_document(pool, caller, &document_id).await
}

/// Soft-deletes one draft or cancelled document;
/// a document that entered signing stays as
/// history.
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
    if !matches!(locked.status.as_str(), "draft" | "cancelled") {
        return Err(invalid_transition());
    }
    repository::delete_document_tx(&mut tx, &caller.center_id, &caller.user_id, &document_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "legal_signing.document_deleted",
        "legal_document",
        &document_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "status": locked.status,
            "signersTotal": locked.signers_total,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(document)
}

// ---------------------------------------------------------------------
// Signers
// ---------------------------------------------------------------------

pub async fn list_document_signers(
    pool: &PgPool,
    caller: &Caller,
    document_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SignerRow>, i64), ApiError> {
    require_reader(caller)?;
    let document = get_document(pool, caller, document_id).await?;
    repository::list_document_signers(pool, &caller.center_id, &document.id, limit, offset).await
}

pub async fn list_signers(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SignerRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &SIGNER_STATUSES,
            "status must be pending, signed, rejected, expired or cancelled.",
        )?;
    }
    repository::list_signers(pool, &caller.center_id, status, limit, offset).await
}

pub async fn get_signer(
    pool: &PgPool,
    caller: &Caller,
    signer_id: &str,
) -> Result<SignerRow, ApiError> {
    require_reader(caller)?;
    let signer_id = parse_id(signer_id).map_err(|_| signer_not_found())?;
    repository::get_signer(pool, &caller.center_id, &signer_id)
        .await?
        .ok_or_else(signer_not_found)
}

/// Adds one signing party to a draft document;
/// the party list freezes once the document is
/// sent.
pub async fn create_signer(
    pool: &PgPool,
    caller: &Caller,
    document_id: &str,
    input: SignerInput,
) -> Result<SignerRow, ApiError> {
    require_manager(caller)?;
    let document_id = parse_id(document_id).map_err(|_| document_not_found())?;
    let fields = validate_signer_fields(pool, caller, &document_id, input, None).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_document_tx(&mut tx, &caller.center_id, &document_id)
        .await?
        .ok_or_else(document_not_found)?;
    if locked.status != "draft" {
        return Err(invalid_transition());
    }
    let signer_id = repository::insert_signer_tx(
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
        "legal_signing.signer_added",
        "legal_document_signer",
        &signer_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "signerRole": fields.signer_role,
            "signingOrder": fields.signing_order,
        }),
    )
    .await?;
    tx.commit().await?;
    get_signer(pool, caller, &signer_id).await
}

/// Replaces one signing party of a draft
/// document.
pub async fn update_signer(
    pool: &PgPool,
    caller: &Caller,
    signer_id: &str,
    input: SignerInput,
) -> Result<SignerRow, ApiError> {
    require_manager(caller)?;
    let signer_id = parse_id(signer_id).map_err(|_| signer_not_found())?;
    let existing = get_signer(pool, caller, &signer_id).await?;
    let fields =
        validate_signer_fields(pool, caller, &existing.document_id, input, Some(&signer_id))
            .await?;
    let mut tx = pool.begin().await?;
    let locked_signer = repository::lock_signer_tx(&mut tx, &caller.center_id, &signer_id)
        .await?
        .ok_or_else(signer_not_found)?;
    let locked =
        repository::lock_document_tx(&mut tx, &caller.center_id, &locked_signer.document_id)
            .await?
            .ok_or_else(document_not_found)?;
    if locked.status != "draft" || locked_signer.status != "pending" {
        return Err(invalid_transition());
    }
    repository::update_signer_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &signer_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "legal_signing.signer_updated",
        "legal_document_signer",
        &signer_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "signerRole": fields.signer_role,
            "signingOrder": fields.signing_order,
        }),
    )
    .await?;
    tx.commit().await?;
    get_signer(pool, caller, &signer_id).await
}

/// Soft-deletes one signing party of a draft
/// document.
pub async fn delete_signer(
    pool: &PgPool,
    caller: &Caller,
    signer_id: &str,
) -> Result<SignerRow, ApiError> {
    require_manager(caller)?;
    let signer_id = parse_id(signer_id).map_err(|_| signer_not_found())?;
    let signer = get_signer(pool, caller, &signer_id).await?;
    let mut tx = pool.begin().await?;
    let locked_signer = repository::lock_signer_tx(&mut tx, &caller.center_id, &signer_id)
        .await?
        .ok_or_else(signer_not_found)?;
    let locked =
        repository::lock_document_tx(&mut tx, &caller.center_id, &locked_signer.document_id)
            .await?
            .ok_or_else(document_not_found)?;
    if locked.status != "draft" || locked_signer.status != "pending" {
        return Err(invalid_transition());
    }
    repository::delete_signer_tx(&mut tx, &caller.center_id, &caller.user_id, &signer_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "legal_signing.signer_deleted",
        "legal_document_signer",
        &signer_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "signerRole": locked_signer.signer_role,
            "signingOrder": locked_signer.signing_order,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(signer)
}

/// Records one signing outcome: the document
/// must be pending, the signer still pending and
/// every earlier step already signed. When the
/// last pending signer signs, the document
/// completes as `signed` in the same
/// transaction.
pub async fn sign_signer(
    pool: &PgPool,
    caller: &Caller,
    signer_id: &str,
    input: SignInput,
) -> Result<SignerRow, ApiError> {
    require_manager(caller)?;
    let signature_reference = clean_optional(
        input.signature_reference,
        500,
        "signatureReference must be at most 500 characters.",
    )?;
    let signer_id = parse_id(signer_id).map_err(|_| signer_not_found())?;
    let mut tx = pool.begin().await?;
    let locked_signer = repository::lock_signer_tx(&mut tx, &caller.center_id, &signer_id)
        .await?
        .ok_or_else(signer_not_found)?;
    let locked =
        repository::lock_document_tx(&mut tx, &caller.center_id, &locked_signer.document_id)
            .await?
            .ok_or_else(document_not_found)?;
    if locked.status != "pending_signature" || locked_signer.status != "pending" {
        return Err(invalid_transition());
    }
    if repository::earlier_signer_pending_tx(
        &mut tx,
        &caller.center_id,
        &locked_signer.document_id,
        locked_signer.signing_order,
    )
    .await?
    {
        return Err(signer_out_of_order());
    }
    repository::mark_signer_signed_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &signer_id,
        signature_reference.as_deref(),
    )
    .await?;
    let completed = locked.signers_pending <= 1;
    if completed {
        repository::set_document_status_tx(
            &mut tx,
            &caller.center_id,
            &caller.user_id,
            &locked_signer.document_id,
            "signed",
        )
        .await?;
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "legal_signing.signer_signed",
        "legal_document_signer",
        &signer_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "signerRole": locked_signer.signer_role,
            "signingOrder": locked_signer.signing_order,
            "documentCompleted": completed,
            "hasSignatureReference": signature_reference.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_signer(pool, caller, &signer_id).await
}

/// Records one rejection: the document closes
/// as `rejected` and its other pending signers
/// are cancelled, all in the same transaction.
/// The reason is stored on the signer row and
/// never copied into the audit row.
pub async fn reject_signer(
    pool: &PgPool,
    caller: &Caller,
    signer_id: &str,
    input: RejectInput,
) -> Result<SignerRow, ApiError> {
    require_manager(caller)?;
    let rejection_reason = clean_label(
        &input.rejection_reason,
        500,
        "rejectionReason must be 1-500 characters.",
    )?;
    let signer_id = parse_id(signer_id).map_err(|_| signer_not_found())?;
    let mut tx = pool.begin().await?;
    let locked_signer = repository::lock_signer_tx(&mut tx, &caller.center_id, &signer_id)
        .await?
        .ok_or_else(signer_not_found)?;
    let locked =
        repository::lock_document_tx(&mut tx, &caller.center_id, &locked_signer.document_id)
            .await?
            .ok_or_else(document_not_found)?;
    if locked.status != "pending_signature" || locked_signer.status != "pending" {
        return Err(invalid_transition());
    }
    if repository::earlier_signer_pending_tx(
        &mut tx,
        &caller.center_id,
        &locked_signer.document_id,
        locked_signer.signing_order,
    )
    .await?
    {
        return Err(signer_out_of_order());
    }
    repository::mark_signer_rejected_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &signer_id,
        &rejection_reason,
    )
    .await?;
    let closed = repository::close_pending_signers_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &locked_signer.document_id,
        "cancelled",
    )
    .await?;
    repository::set_document_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &locked_signer.document_id,
        "rejected",
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "legal_signing.signer_rejected",
        "legal_document_signer",
        &signer_id,
        serde_json::json!({
            "documentKind": locked.document_kind,
            "signerRole": locked_signer.signer_role,
            "signingOrder": locked_signer.signing_order,
            "signersClosed": closed,
        }),
    )
    .await?;
    tx.commit().await?;
    get_signer(pool, caller, &signer_id).await
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_validation() {
        assert_eq!(clean_code(" PL-2026-01 ").unwrap(), "PL-2026-01");
        assert_eq!(clean_code("QD/2026.12").unwrap(), "QD/2026.12");
        assert!(clean_code("-leading").is_err());
        assert!(clean_code("có dấu").is_err());
        assert!(clean_code("x").is_err());
        assert!(clean_code("has space").is_err());
    }

    #[test]
    fn sha256_validation() {
        let hash = "a".repeat(64);
        assert_eq!(clean_sha256(&hash.to_ascii_uppercase()).unwrap(), hash);
        assert!(clean_sha256(&"a".repeat(63)).is_err());
        assert!(clean_sha256(&"g".repeat(64)).is_err());
        assert!(clean_sha256("").is_err());
    }

    #[test]
    fn date_validation() {
        assert!(is_valid_date("2026-12-22"));
        assert!(is_valid_date("2024-02-29"));
        assert!(!is_valid_date("2026-02-29"));
        assert!(!is_valid_date("2026-13-01"));
        assert!(!is_valid_date("2026-04-31"));
        assert!(!is_valid_date("22/12/2026"));
        assert!(!is_valid_date("2026-1-1"));
    }

    #[test]
    fn email_validation() {
        assert_eq!(
            clean_email(Some(" Parent@Example.COM ".to_string()))
                .unwrap()
                .as_deref(),
            Some("parent@example.com")
        );
        assert_eq!(clean_email(Some("  ".to_string())).unwrap(), None);
        assert!(clean_email(Some("not-an-email".to_string())).is_err());
        assert!(clean_email(Some("a@b".to_string())).is_err());
        assert!(clean_email(Some("a b@example.com".to_string())).is_err());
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
        let slug = format!("legal-signing-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Legal Signing Test', $1) RETURNING id::text",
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
            title: "Phụ lục hợp đồng đào tạo".to_string(),
            description: None,
            document_kind: Some("contract_addendum".to_string()),
            file_reference: Some("drive://legal/pl-2026-01.pdf".to_string()),
            file_hash_sha256: Some("a".repeat(64)),
            signing_deadline: Some("2099-12-31".to_string()),
        }
    }

    fn signer_input(name: &str, role: &str, order: i32) -> SignerInput {
        SignerInput {
            signer_name: name.to_string(),
            signer_role: Some(role.to_string()),
            signer_email: None,
            signing_order: Some(order),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn signing_lifecycle_flow() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // Coordinators read but never manage.
        let denied = create_document(&pool, &coordinator, document_input("PL-2026-01"))
            .await
            .expect_err("coordinator cannot manage documents");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let document = create_document(&pool, &manager, document_input("PL-2026-01"))
            .await
            .expect("create document");
        assert_eq!(document.status, "draft");
        let duplicate = create_document(&pool, &manager, document_input("PL-2026-01"))
            .await
            .expect_err("duplicate code rejected");
        assert_eq!(duplicate.code, "LEGAL_DOCUMENT_CODE_ALREADY_EXISTS");

        // Sending needs at least one signer.
        let not_ready = send_document(&pool, &manager, &document.id)
            .await
            .expect_err("document without signers cannot be sent");
        assert_eq!(not_ready.code, "LEGAL_DOCUMENT_NOT_READY");

        let first = create_signer(
            &pool,
            &manager,
            &document.id,
            signer_input("Nguyễn Văn A", "parent", 1),
        )
        .await
        .expect("add first signer");
        let second = create_signer(
            &pool,
            &manager,
            &document.id,
            signer_input("Trần Thị B", "center_representative", 2),
        )
        .await
        .expect("add second signer");
        let taken = create_signer(
            &pool,
            &manager,
            &document.id,
            signer_input("Lê Văn C", "witness", 2),
        )
        .await
        .expect_err("duplicate signing step rejected");
        assert_eq!(taken.code, "LEGAL_SIGNING_ORDER_ALREADY_EXISTS");

        let sent = send_document(&pool, &manager, &document.id)
            .await
            .expect("send document");
        assert_eq!(sent.status, "pending_signature");
        assert!(sent.sent_at.is_some());

        // The party list and the document freeze
        // once sent.
        let frozen = create_signer(
            &pool,
            &manager,
            &document.id,
            signer_input("Lê Văn C", "witness", 3),
        )
        .await
        .expect_err("sent document rejects new signers");
        assert_eq!(frozen.code, "LEGAL_SIGNING_INVALID_TRANSITION");
        let frozen = update_document(&pool, &manager, &document.id, document_input("PL-2026-02"))
            .await
            .expect_err("sent document cannot be edited");
        assert_eq!(frozen.code, "LEGAL_SIGNING_INVALID_TRANSITION");

        // Signing is sequential by order.
        let out_of_order = sign_signer(
            &pool,
            &manager,
            &second.id,
            SignInput {
                signature_reference: None,
            },
        )
        .await
        .expect_err("second signer cannot sign first");
        assert_eq!(out_of_order.code, "LEGAL_SIGNER_OUT_OF_ORDER");

        let signed_first = sign_signer(
            &pool,
            &manager,
            &first.id,
            SignInput {
                signature_reference: Some("sig://pl-2026-01/1".to_string()),
            },
        )
        .await
        .expect("first signer signs");
        assert_eq!(signed_first.status, "signed");
        assert!(signed_first.signed_at.is_some());
        let pending = get_document(&pool, &manager, &document.id)
            .await
            .expect("document still pending");
        assert_eq!(pending.status, "pending_signature");
        assert_eq!(pending.signers_signed, 1);

        sign_signer(
            &pool,
            &manager,
            &second.id,
            SignInput {
                signature_reference: None,
            },
        )
        .await
        .expect("second signer signs");
        let completed = get_document(&pool, &coordinator, &document.id)
            .await
            .expect("coordinator reads completed document");
        assert_eq!(completed.status, "signed");
        assert!(completed.completed_at.is_some());
        assert_eq!(completed.signers_signed, 2);
        assert_eq!(completed.signers_pending, 0);

        // A signed document is history: no cancel,
        // no delete.
        let blocked = cancel_document(&pool, &manager, &document.id)
            .await
            .expect_err("signed document cannot be cancelled");
        assert_eq!(blocked.code, "LEGAL_SIGNING_INVALID_TRANSITION");
        let blocked = delete_document(&pool, &manager, &document.id)
            .await
            .expect_err("signed document cannot be deleted");
        assert_eq!(blocked.code, "LEGAL_SIGNING_INVALID_TRANSITION");

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.documents_total, 1);
        assert_eq!(summary.documents_signed, 1);
        assert_eq!(summary.signers_total, 2);
        assert_eq!(summary.signers_signed, 2);
        assert_eq!(summary.signers_pending, 0);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn rejection_expiry_and_cancel_close_pending_signers() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");

        // Rejection closes the document and cancels
        // the other pending signers.
        let document = create_document(&pool, &manager, document_input("CK-2026-01"))
            .await
            .expect("create document");
        let first = create_signer(
            &pool,
            &manager,
            &document.id,
            signer_input("Nguyễn Văn A", "student", 1),
        )
        .await
        .expect("add signer");
        let second = create_signer(
            &pool,
            &manager,
            &document.id,
            signer_input("Trần Thị B", "parent", 2),
        )
        .await
        .expect("add signer");
        send_document(&pool, &manager, &document.id)
            .await
            .expect("send document");
        let rejected = reject_signer(
            &pool,
            &manager,
            &first.id,
            RejectInput {
                rejection_reason: "Chưa đồng ý điều khoản".to_string(),
            },
        )
        .await
        .expect("reject signing");
        assert_eq!(rejected.status, "rejected");
        let closed = get_document(&pool, &manager, &document.id)
            .await
            .expect("document rejected");
        assert_eq!(closed.status, "rejected");
        let other = get_signer(&pool, &manager, &second.id)
            .await
            .expect("other signer closed");
        assert_eq!(other.status, "cancelled");

        // A pending document past its deadline
        // expires with its pending signers. The
        // deadline is moved into the past directly
        // because sending an overdue draft is
        // rejected by design.
        let document = create_document(&pool, &manager, document_input("BB-2026-01"))
            .await
            .expect("create document");
        let signer = create_signer(
            &pool,
            &manager,
            &document.id,
            signer_input("Lê Văn C", "teacher", 1),
        )
        .await
        .expect("add signer");
        send_document(&pool, &manager, &document.id)
            .await
            .expect("send document");
        let early = expire_document(&pool, &manager, &document.id)
            .await
            .expect_err("document before deadline cannot expire");
        assert_eq!(early.code, "LEGAL_SIGNING_INVALID_TRANSITION");
        sqlx::query(
            "UPDATE legal_documents \
             SET signing_deadline = CURRENT_DATE - 1 \
             WHERE id = $1::uuid",
        )
        .bind(&document.id)
        .execute(&pool)
        .await
        .expect("move deadline into the past");
        let expired = expire_document(&pool, &manager, &document.id)
            .await
            .expect("expire document");
        assert_eq!(expired.status, "expired");
        let signer = get_signer(&pool, &manager, &signer.id)
            .await
            .expect("signer expired");
        assert_eq!(signer.status, "expired");

        // Cancelling a draft closes its signers and
        // allows deletion.
        let document = create_document(&pool, &manager, document_input("QD-2026-01"))
            .await
            .expect("create document");
        create_signer(
            &pool,
            &manager,
            &document.id,
            signer_input("Phạm Thị D", "witness", 1),
        )
        .await
        .expect("add signer");
        let cancelled = cancel_document(&pool, &manager, &document.id)
            .await
            .expect("cancel draft");
        assert_eq!(cancelled.status, "cancelled");
        delete_document(&pool, &manager, &document.id)
            .await
            .expect("delete cancelled document");
        let gone = get_document(&pool, &manager, &document.id)
            .await
            .expect_err("deleted document hidden");
        assert_eq!(gone.code, "LEGAL_DOCUMENT_NOT_FOUND");

        let summary = summary(&pool, &manager).await.expect("summary");
        assert_eq!(summary.documents_total, 2);
        assert_eq!(summary.documents_rejected, 1);
        assert_eq!(summary.documents_expired, 1);
        assert_eq!(summary.signers_rejected, 1);
        assert_eq!(summary.signers_pending, 0);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn other_center_is_isolated() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let other_manager = caller(&other, &other.manager_id, "ACADEMIC_MANAGER");

        let document = create_document(&pool, &manager, document_input("PL-2026-01"))
            .await
            .expect("create document");
        let signer = create_signer(
            &pool,
            &manager,
            &document.id,
            signer_input("Nguyễn Văn A", "parent", 1),
        )
        .await
        .expect("add signer");

        let hidden = get_document(&pool, &other_manager, &document.id)
            .await
            .expect_err("other center cannot see the document");
        assert_eq!(hidden.code, "LEGAL_DOCUMENT_NOT_FOUND");
        let hidden = get_signer(&pool, &other_manager, &signer.id)
            .await
            .expect_err("other center cannot see the signer");
        assert_eq!(hidden.code, "LEGAL_SIGNER_NOT_FOUND");

        // The same code is free in the other
        // center.
        create_document(&pool, &other_manager, document_input("PL-2026-01"))
            .await
            .expect("same code in other center");
    }
}
