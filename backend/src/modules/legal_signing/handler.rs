//! HTTP handlers for the legal document
//! signing registry (feature 78): managers
//! register legal documents and their signing
//! parties, send them into signing and record
//! each outcome; coordinators read. The service
//! layer owns validation and the lifecycle;
//! these handlers authenticate, check the
//! permission plus a matrix role and center
//! scope, and map DTOs.
//!
//! RBAC: `legal_signing:read` for
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`; `legal_signing:manage`
//! for `SUPER_ADMIN` and `ACADEMIC_MANAGER`.
//! The registry calls no external
//! digital-signature provider, sends no
//! notification and asserts no legal validity;
//! only the file reference and its SHA-256 hash
//! are stored, never the file itself. Audit
//! rows carry kinds, statuses and counts only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::legal_signing::repository::{DocumentRow, SignerRow, SummaryRow};
use crate::modules::legal_signing::service::{
    self, Caller, DocumentInput, RejectInput, SignInput, SignerInput,
};

/// Roles that may read the registry; the
/// service narrows management writes to
/// `SUPER_ADMIN` and `ACADEMIC_MANAGER`.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One legal document with its signer rollups.
/// Only the file reference and its SHA-256 hash
/// are registered, never the file itself.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LegalDocument {
    pub id: String,
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    /// `contract_addendum`, `consent_form`,
    /// `commitment`, `minutes`, `decision`,
    /// `authorization` or `other`.
    pub document_kind: String,
    /// `draft`, `pending_signature`, `signed`,
    /// `rejected`, `expired` or `cancelled`.
    pub status: String,
    pub file_reference: Option<String>,
    pub file_hash_sha256: Option<String>,
    /// Date-only signing deadline (`YYYY-MM-DD`).
    pub signing_deadline: Option<String>,
    /// Pending past its signing deadline.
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

impl From<DocumentRow> for LegalDocument {
    fn from(row: DocumentRow) -> Self {
        Self {
            id: row.id,
            code: row.code,
            title: row.title,
            description: row.description,
            document_kind: row.document_kind,
            status: row.status,
            file_reference: row.file_reference,
            file_hash_sha256: row.file_hash_sha256,
            signing_deadline: row.signing_deadline,
            overdue: row.overdue,
            signers_total: row.signers_total,
            signers_signed: row.signers_signed,
            signers_pending: row.signers_pending,
            sent_at: row.sent_at,
            completed_at: row.completed_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one draft legal document.
/// `fileReference` and `fileHashSha256` must be
/// stated together; the file itself is never
/// uploaded here.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LegalDocumentRequest {
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    pub document_kind: Option<String>,
    pub file_reference: Option<String>,
    pub file_hash_sha256: Option<String>,
    pub signing_deadline: Option<String>,
}

impl From<LegalDocumentRequest> for DocumentInput {
    fn from(request: LegalDocumentRequest) -> Self {
        Self {
            code: request.code,
            title: request.title,
            description: request.description,
            document_kind: request.document_kind,
            file_reference: request.file_reference,
            file_hash_sha256: request.file_hash_sha256,
            signing_deadline: request.signing_deadline,
        }
    }
}

/// One signing party of a legal document.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LegalSigner {
    pub id: String,
    pub document_id: String,
    pub document_code: Option<String>,
    pub document_title: Option<String>,
    pub document_status: Option<String>,
    pub signer_name: String,
    /// `center_representative`, `student`,
    /// `parent`, `teacher`, `partner`, `witness`
    /// or `other`.
    pub signer_role: String,
    pub signer_email: Option<String>,
    /// Sequential signing step, 1-20.
    pub signing_order: i32,
    /// `pending`, `signed`, `rejected`, `expired`
    /// or `cancelled`.
    pub status: String,
    pub signed_at: Option<String>,
    pub signature_reference: Option<String>,
    pub rejection_reason: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<SignerRow> for LegalSigner {
    fn from(row: SignerRow) -> Self {
        Self {
            id: row.id,
            document_id: row.document_id,
            document_code: row.document_code,
            document_title: row.document_title,
            document_status: row.document_status,
            signer_name: row.signer_name,
            signer_role: row.signer_role,
            signer_email: row.signer_email,
            signing_order: row.signing_order,
            status: row.status,
            signed_at: row.signed_at,
            signature_reference: row.signature_reference,
            rejection_reason: row.rejection_reason,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Add or replace one signing party of a draft
/// document. Signing is sequential by
/// `signingOrder`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LegalSignerRequest {
    pub signer_name: String,
    pub signer_role: Option<String>,
    pub signer_email: Option<String>,
    pub signing_order: Option<i32>,
}

impl From<LegalSignerRequest> for SignerInput {
    fn from(request: LegalSignerRequest) -> Self {
        Self {
            signer_name: request.signer_name,
            signer_role: request.signer_role,
            signer_email: request.signer_email,
            signing_order: request.signing_order,
        }
    }
}

/// Record one signing outcome. The optional
/// signature reference points at evidence held
/// elsewhere; no signature value is stored.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LegalSignRequest {
    pub signature_reference: Option<String>,
}

impl From<LegalSignRequest> for SignInput {
    fn from(request: LegalSignRequest) -> Self {
        Self {
            signature_reference: request.signature_reference,
        }
    }
}

/// Record one rejection; the reason is required.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LegalRejectRequest {
    pub rejection_reason: String,
}

impl From<LegalRejectRequest> for RejectInput {
    fn from(request: LegalRejectRequest) -> Self {
        Self {
            rejection_reason: request.rejection_reason,
        }
    }
}

/// Registry counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LegalSigningSummary {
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

impl From<SummaryRow> for LegalSigningSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            documents_total: row.documents_total,
            documents_draft: row.documents_draft,
            documents_pending: row.documents_pending,
            documents_signed: row.documents_signed,
            documents_rejected: row.documents_rejected,
            documents_expired: row.documents_expired,
            documents_cancelled: row.documents_cancelled,
            documents_overdue: row.documents_overdue,
            signers_total: row.signers_total,
            signers_pending: row.signers_pending,
            signers_signed: row.signers_signed,
            signers_rejected: row.signers_rejected,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct DocumentListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub document_kind: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct SignerListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct AllSignerListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
}

// ---------------------------------------------------------------------
// Authorization
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

/// Permission plus matrix role plus center scope:
/// the permission alone (custom role) reaches
/// nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<Caller, ApiError> {
    let authorized: Authorized = rbac::require_permission(state, headers, permission).await?;
    let center_id = authorized
        .center_id()
        .map(str::to_string)
        .ok_or_else(permission_denied)?;
    let roles = sqlx::query_scalar::<_, String>(
        "SELECT r.code FROM user_roles ur \
         JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1::uuid",
    )
    .bind(authorized.user_id())
    .fetch_all(&state.pool)
    .await?;
    if !roles
        .iter()
        .any(|role| READER_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        user_id: authorized.user_id().to_string(),
        center_id,
        roles,
    })
}

// ---------------------------------------------------------------------
// Documents
// ---------------------------------------------------------------------

/// `GET /api/v1/legal-signing/documents`.
#[utoipa::path(
    get,
    path = "/api/v1/legal-signing/documents",
    tag = "legal-signing",
    description = "List legal documents, pending first then by signing deadline, optionally filtered by status and document kind. Requires permission legal_signing:read.",
    params(DocumentListQuery),
    responses((status = 200, description = "Document page", body = Envelope<Vec<LegalDocument>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_documents(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<DocumentListQuery>,
) -> Result<Json<Envelope<Vec<LegalDocument>>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (documents, total) = service::list_documents(
        &state.pool,
        &caller,
        query.status.as_deref(),
        query.document_kind.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        documents.into_iter().map(LegalDocument::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/legal-signing/documents`.
#[utoipa::path(
    post,
    path = "/api/v1/legal-signing/documents",
    tag = "legal-signing",
    description = "Create one draft legal document. Only the file reference and its SHA-256 hash are registered, never the file itself. A taken code answers 409 LEGAL_DOCUMENT_CODE_ALREADY_EXISTS. Requires permission legal_signing:manage.",
    request_body = LegalDocumentRequest,
    responses((status = 201, description = "Created document", body = Envelope<LegalDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<LegalDocumentRequest>,
) -> Result<(StatusCode, Json<Envelope<LegalDocument>>), ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:manage").await?;
    let document =
        service::create_document(&state.pool, &caller, DocumentInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(LegalDocument::from(document)),
    ))
}

/// `GET /api/v1/legal-signing/documents/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/legal-signing/documents/{id}",
    tag = "legal-signing",
    description = "Get one legal document; another center document answers LEGAL_DOCUMENT_NOT_FOUND. Requires permission legal_signing:read.",
    params(("id" = String, Path, description = "Document id")),
    responses((status = 200, description = "Document", body = Envelope<LegalDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
) -> Result<Json<Envelope<LegalDocument>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:read").await?;
    let document = service::get_document(&state.pool, &caller, &document_id).await?;
    Ok(Envelope::ok(LegalDocument::from(document)))
}

/// `PUT /api/v1/legal-signing/documents/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/legal-signing/documents/{id}",
    tag = "legal-signing",
    description = "Replace one draft legal document. A sent document is frozen and answers 422 LEGAL_SIGNING_INVALID_TRANSITION. Requires permission legal_signing:manage.",
    params(("id" = String, Path, description = "Document id")),
    request_body = LegalDocumentRequest,
    responses((status = 200, description = "Updated document", body = Envelope<LegalDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
    Json(request): Json<LegalDocumentRequest>,
) -> Result<Json<Envelope<LegalDocument>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:manage").await?;
    let document = service::update_document(
        &state.pool,
        &caller,
        &document_id,
        DocumentInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(LegalDocument::from(document)))
}

/// `POST /api/v1/legal-signing/documents/{id}/send`.
#[utoipa::path(
    post,
    path = "/api/v1/legal-signing/documents/{id}/send",
    tag = "legal-signing",
    description = "Send one draft into signing. It needs a registered file reference plus hash, at least one signing party and a deadline that has not passed, otherwise 422 LEGAL_DOCUMENT_NOT_READY. No notification is sent. Requires permission legal_signing:manage.",
    params(("id" = String, Path, description = "Document id")),
    responses((status = 200, description = "Updated document", body = Envelope<LegalDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn send_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
) -> Result<Json<Envelope<LegalDocument>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:manage").await?;
    let document = service::send_document(&state.pool, &caller, &document_id).await?;
    Ok(Envelope::ok(LegalDocument::from(document)))
}

/// `POST /api/v1/legal-signing/documents/{id}/cancel`.
#[utoipa::path(
    post,
    path = "/api/v1/legal-signing/documents/{id}/cancel",
    tag = "legal-signing",
    description = "Cancel one draft or pending document; its still-pending signers are cancelled with it. Other states answer 422 LEGAL_SIGNING_INVALID_TRANSITION. Requires permission legal_signing:manage.",
    params(("id" = String, Path, description = "Document id")),
    responses((status = 200, description = "Updated document", body = Envelope<LegalDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
) -> Result<Json<Envelope<LegalDocument>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:manage").await?;
    let document = service::cancel_document(&state.pool, &caller, &document_id).await?;
    Ok(Envelope::ok(LegalDocument::from(document)))
}

/// `POST /api/v1/legal-signing/documents/{id}/expire`.
#[utoipa::path(
    post,
    path = "/api/v1/legal-signing/documents/{id}/expire",
    tag = "legal-signing",
    description = "Expire one pending document whose signing deadline has passed; its still-pending signers expire with it. Other states answer 422 LEGAL_SIGNING_INVALID_TRANSITION. Requires permission legal_signing:manage.",
    params(("id" = String, Path, description = "Document id")),
    responses((status = 200, description = "Updated document", body = Envelope<LegalDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn expire_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
) -> Result<Json<Envelope<LegalDocument>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:manage").await?;
    let document = service::expire_document(&state.pool, &caller, &document_id).await?;
    Ok(Envelope::ok(LegalDocument::from(document)))
}

/// `DELETE /api/v1/legal-signing/documents/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/legal-signing/documents/{id}",
    tag = "legal-signing",
    description = "Soft-delete one draft or cancelled document; a document that entered signing stays as history. Requires permission legal_signing:manage.",
    params(("id" = String, Path, description = "Document id")),
    responses((status = 200, description = "Deleted document", body = Envelope<LegalDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
) -> Result<Json<Envelope<LegalDocument>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:manage").await?;
    let document = service::delete_document(&state.pool, &caller, &document_id).await?;
    Ok(Envelope::ok(LegalDocument::from(document)))
}

// ---------------------------------------------------------------------
// Signers
// ---------------------------------------------------------------------

/// `GET /api/v1/legal-signing/documents/{id}/signers`.
#[utoipa::path(
    get,
    path = "/api/v1/legal-signing/documents/{id}/signers",
    tag = "legal-signing",
    description = "List signing parties of one document in signing order. Requires permission legal_signing:read.",
    params(("id" = String, Path, description = "Document id"), SignerListQuery),
    responses((status = 200, description = "Signer page", body = Envelope<Vec<LegalSigner>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_document_signers(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
    Query(query): Query<SignerListQuery>,
) -> Result<Json<Envelope<Vec<LegalSigner>>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (signers, total) = service::list_document_signers(
        &state.pool,
        &caller,
        &document_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        signers.into_iter().map(LegalSigner::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/legal-signing/documents/{id}/signers`.
#[utoipa::path(
    post,
    path = "/api/v1/legal-signing/documents/{id}/signers",
    tag = "legal-signing",
    description = "Add one signing party to a draft document. A taken signing step answers 409 LEGAL_SIGNING_ORDER_ALREADY_EXISTS. Requires permission legal_signing:manage.",
    params(("id" = String, Path, description = "Document id")),
    request_body = LegalSignerRequest,
    responses((status = 201, description = "Created signer", body = Envelope<LegalSigner>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_signer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
    Json(request): Json<LegalSignerRequest>,
) -> Result<(StatusCode, Json<Envelope<LegalSigner>>), ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:manage").await?;
    let signer = service::create_signer(
        &state.pool,
        &caller,
        &document_id,
        SignerInput::from(request),
    )
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(LegalSigner::from(signer))))
}

/// `GET /api/v1/legal-signing/signers`.
#[utoipa::path(
    get,
    path = "/api/v1/legal-signing/signers",
    tag = "legal-signing",
    description = "List signing parties across documents, pending first then by document deadline, optionally filtered by status. Requires permission legal_signing:read.",
    params(AllSignerListQuery),
    responses((status = 200, description = "Signer page", body = Envelope<Vec<LegalSigner>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_signers(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AllSignerListQuery>,
) -> Result<Json<Envelope<Vec<LegalSigner>>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (signers, total) = service::list_signers(
        &state.pool,
        &caller,
        query.status.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        signers.into_iter().map(LegalSigner::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `PUT /api/v1/legal-signing/signers/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/legal-signing/signers/{id}",
    tag = "legal-signing",
    description = "Replace one signing party of a draft document. Requires permission legal_signing:manage.",
    params(("id" = String, Path, description = "Signer id")),
    request_body = LegalSignerRequest,
    responses((status = 200, description = "Updated signer", body = Envelope<LegalSigner>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_signer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(signer_id): Path<String>,
    Json(request): Json<LegalSignerRequest>,
) -> Result<Json<Envelope<LegalSigner>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:manage").await?;
    let signer =
        service::update_signer(&state.pool, &caller, &signer_id, SignerInput::from(request))
            .await?;
    Ok(Envelope::ok(LegalSigner::from(signer)))
}

/// `DELETE /api/v1/legal-signing/signers/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/legal-signing/signers/{id}",
    tag = "legal-signing",
    description = "Soft-delete one signing party of a draft document. Requires permission legal_signing:manage.",
    params(("id" = String, Path, description = "Signer id")),
    responses((status = 200, description = "Deleted signer", body = Envelope<LegalSigner>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_signer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(signer_id): Path<String>,
) -> Result<Json<Envelope<LegalSigner>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:manage").await?;
    let signer = service::delete_signer(&state.pool, &caller, &signer_id).await?;
    Ok(Envelope::ok(LegalSigner::from(signer)))
}

/// `POST /api/v1/legal-signing/signers/{id}/sign`.
#[utoipa::path(
    post,
    path = "/api/v1/legal-signing/signers/{id}/sign",
    tag = "legal-signing",
    description = "Record one signing outcome. Signing is sequential: an earlier pending step answers 422 LEGAL_SIGNER_OUT_OF_ORDER. When the last pending signer signs, the document completes as signed. No external signature provider is called and no legal validity is asserted. Requires permission legal_signing:manage.",
    params(("id" = String, Path, description = "Signer id")),
    request_body = LegalSignRequest,
    responses((status = 200, description = "Updated signer", body = Envelope<LegalSigner>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn sign_signer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(signer_id): Path<String>,
    Json(request): Json<LegalSignRequest>,
) -> Result<Json<Envelope<LegalSigner>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:manage").await?;
    let signer =
        service::sign_signer(&state.pool, &caller, &signer_id, SignInput::from(request)).await?;
    Ok(Envelope::ok(LegalSigner::from(signer)))
}

/// `POST /api/v1/legal-signing/signers/{id}/reject`.
#[utoipa::path(
    post,
    path = "/api/v1/legal-signing/signers/{id}/reject",
    tag = "legal-signing",
    description = "Record one rejection with its reason. The document closes as rejected and its other pending signers are cancelled. An earlier pending step answers 422 LEGAL_SIGNER_OUT_OF_ORDER. Requires permission legal_signing:manage.",
    params(("id" = String, Path, description = "Signer id")),
    request_body = LegalRejectRequest,
    responses((status = 200, description = "Updated signer", body = Envelope<LegalSigner>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reject_signer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(signer_id): Path<String>,
    Json(request): Json<LegalRejectRequest>,
) -> Result<Json<Envelope<LegalSigner>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:manage").await?;
    let signer =
        service::reject_signer(&state.pool, &caller, &signer_id, RejectInput::from(request))
            .await?;
    Ok(Envelope::ok(LegalSigner::from(signer)))
}

/// `GET /api/v1/legal-signing/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/legal-signing/summary",
    tag = "legal-signing",
    description = "Registry counts for the summary cards. Requires permission legal_signing:read.",
    responses((status = 200, description = "Legal signing summary", body = Envelope<LegalSigningSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn legal_signing_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<LegalSigningSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "legal_signing:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(LegalSigningSummary::from(summary)))
}
