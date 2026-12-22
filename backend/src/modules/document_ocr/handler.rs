//! HTTP handlers for the document OCR
//! registry (feature 75): managers register
//! scanned documents, queue OCR runs, record
//! extracted fields and review them;
//! coordinators read with sensitive values
//! masked in lists. The service layer owns
//! validation and the lifecycles; these
//! handlers authenticate, check the permission
//! plus a matrix role and center scope, and map
//! DTOs.
//!
//! RBAC: `document_ocr:read` for
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`; `document_ocr:manage`
//! for `SUPER_ADMIN` and `ACADEMIC_MANAGER`
//! (including the full sensitive value detail).
//! The registry runs no OCR engine, stores no
//! file and sends no data outside the center;
//! only the file reference and its SHA-256 hash
//! are registered. Audit rows carry kinds,
//! statuses, sensitivity and counts only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::document_ocr::repository::{DocumentRow, FieldRow, RunRow, SummaryRow};
use crate::modules::document_ocr::service::{
    self, Caller, DocumentInput, FieldInput, ReviewInput, RunInput, RunTransitionInput,
};

/// Roles that may read the registry; the
/// service narrows management writes and the
/// full sensitive value to `SUPER_ADMIN` and
/// `ACADEMIC_MANAGER`.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One scanned document with its run and field
/// rollups. Only the file reference and its
/// SHA-256 hash are registered, never the file
/// itself.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OcrDocument {
    pub id: String,
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    /// `identity_card`, `passport`,
    /// `birth_certificate`, `diploma`,
    /// `certificate`, `transcript` or `other`.
    pub document_kind: String,
    /// `registered` or `archived`.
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

impl From<DocumentRow> for OcrDocument {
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
            runs_total: row.runs_total,
            runs_active: row.runs_active,
            runs_reviewed: row.runs_reviewed,
            fields_pending: row.fields_pending,
            archived_at: row.archived_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Register or replace one scanned document.
/// `fileReference` and `fileHashSha256` are both
/// required; the file itself is never uploaded
/// here.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OcrDocumentRequest {
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    pub document_kind: Option<String>,
    pub file_reference: String,
    pub file_hash_sha256: String,
}

impl From<OcrDocumentRequest> for DocumentInput {
    fn from(request: OcrDocumentRequest) -> Self {
        Self {
            code: request.code,
            title: request.title,
            description: request.description,
            document_kind: request.document_kind,
            file_reference: request.file_reference,
            file_hash_sha256: request.file_hash_sha256,
        }
    }
}

/// One OCR run of a document. `engineLabel` is
/// a manually stated label; no engine runs in
/// this slice.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OcrRun {
    pub id: String,
    pub document_id: String,
    pub document_code: Option<String>,
    pub document_title: Option<String>,
    pub document_kind: Option<String>,
    pub document_status: Option<String>,
    pub engine_label: String,
    /// `queued`, `processing`, `completed`,
    /// `failed` or `reviewed`.
    pub status: String,
    pub failure_reason: Option<String>,
    pub fields_total: i64,
    pub fields_pending: i64,
    pub fields_approved: i64,
    pub fields_corrected: i64,
    pub fields_rejected: i64,
    /// Mean stated confidence, integer percent.
    pub average_confidence_percent: Option<i64>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub reviewed_at: Option<String>,
    pub reviewed_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<RunRow> for OcrRun {
    fn from(row: RunRow) -> Self {
        Self {
            id: row.id,
            document_id: row.document_id,
            document_code: row.document_code,
            document_title: row.document_title,
            document_kind: row.document_kind,
            document_status: row.document_status,
            engine_label: row.engine_label,
            status: row.status,
            failure_reason: row.failure_reason,
            fields_total: row.fields_total,
            fields_pending: row.fields_pending,
            fields_approved: row.fields_approved,
            fields_corrected: row.fields_corrected,
            fields_rejected: row.fields_rejected,
            average_confidence_percent: row.average_confidence_percent,
            started_at: row.started_at,
            completed_at: row.completed_at,
            reviewed_at: row.reviewed_at,
            reviewed_by_name: row.reviewed_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Queue one OCR run. The engine label defaults
/// to `manual`; state `not_run` while nothing
/// has run yet.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OcrRunRequest {
    pub engine_label: Option<String>,
}

impl From<OcrRunRequest> for RunInput {
    fn from(request: OcrRunRequest) -> Self {
        Self {
            engine_label: request.engine_label,
        }
    }
}

/// Move one run through its lifecycle. The
/// failure reason is required for `failed` and
/// only stated then.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OcrRunTransitionRequest {
    /// `queued`, `processing`, `completed`,
    /// `failed` or `reviewed`.
    pub to_status: String,
    pub failure_reason: Option<String>,
}

impl From<OcrRunTransitionRequest> for RunTransitionInput {
    fn from(request: OcrRunTransitionRequest) -> Self {
        Self {
            to_status: request.to_status,
            failure_reason: request.failure_reason,
        }
    }
}

/// One extracted field. In list reads a
/// sensitive value is masked to its last four
/// characters (`valueMasked` says so); the full
/// value comes from the manager-only detail.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OcrField {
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
    /// Whether a sensitive value in this row is
    /// masked (list reads) rather than full.
    pub value_masked: bool,
    /// Integer percent 0-100; absent when the
    /// manual entry stated no confidence.
    pub confidence_percent: Option<i32>,
    pub is_sensitive: bool,
    /// `pending`, `approved`, `corrected` or
    /// `rejected`.
    pub status: String,
    pub review_note: Option<String>,
    pub reviewed_at: Option<String>,
    pub reviewed_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Whether a field value arrives masked from
/// the service list read or in full.
#[derive(Clone, Copy)]
enum ValueVisibility {
    MaskedIfSensitive,
    Full,
}

impl OcrField {
    fn masked(row: FieldRow) -> Self {
        Self::from_row(row, ValueVisibility::MaskedIfSensitive)
    }

    fn full(row: FieldRow) -> Self {
        Self::from_row(row, ValueVisibility::Full)
    }

    fn from_row(row: FieldRow, visibility: ValueVisibility) -> Self {
        let value_masked =
            matches!(visibility, ValueVisibility::MaskedIfSensitive) && row.is_sensitive;
        Self {
            id: row.id,
            run_id: row.run_id,
            document_id: row.document_id,
            document_code: row.document_code,
            document_title: row.document_title,
            run_status: row.run_status,
            engine_label: row.engine_label,
            field_name: row.field_name,
            extracted_value: row.extracted_value,
            corrected_value: row.corrected_value,
            value_masked,
            confidence_percent: row.confidence_percent,
            is_sensitive: row.is_sensitive,
            status: row.status,
            review_note: row.review_note,
            reviewed_at: row.reviewed_at,
            reviewed_by_name: row.reviewed_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Record or replace one extracted field of a
/// completed run. Known sensitive field names
/// are always sensitive.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OcrFieldRequest {
    pub field_name: String,
    pub extracted_value: String,
    pub confidence_percent: Option<i32>,
    pub is_sensitive: Option<bool>,
}

impl From<OcrFieldRequest> for FieldInput {
    fn from(request: OcrFieldRequest) -> Self {
        Self {
            field_name: request.field_name,
            extracted_value: request.extracted_value,
            confidence_percent: request.confidence_percent,
            is_sensitive: request.is_sensitive,
        }
    }
}

/// Review one pending field. `correctedValue`
/// is required for `corrected` and only stated
/// then.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OcrFieldReviewRequest {
    /// `approved`, `corrected` or `rejected`.
    pub decision: String,
    pub corrected_value: Option<String>,
    pub review_note: Option<String>,
}

impl From<OcrFieldReviewRequest> for ReviewInput {
    fn from(request: OcrFieldReviewRequest) -> Self {
        Self {
            decision: request.decision,
            corrected_value: request.corrected_value,
            review_note: request.review_note,
        }
    }
}

/// Registry counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DocumentOcrSummary {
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

impl From<SummaryRow> for DocumentOcrSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            documents_total: row.documents_total,
            documents_registered: row.documents_registered,
            documents_archived: row.documents_archived,
            runs_total: row.runs_total,
            runs_queued: row.runs_queued,
            runs_processing: row.runs_processing,
            runs_completed: row.runs_completed,
            runs_failed: row.runs_failed,
            runs_reviewed: row.runs_reviewed,
            fields_total: row.fields_total,
            fields_pending: row.fields_pending,
            fields_approved: row.fields_approved,
            fields_corrected: row.fields_corrected,
            fields_rejected: row.fields_rejected,
            fields_sensitive_pending: row.fields_sensitive_pending,
            average_confidence_percent: row.average_confidence_percent,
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
pub struct PageQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct StatusListQuery {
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

/// `GET /api/v1/document-ocr/documents`.
#[utoipa::path(
    get,
    path = "/api/v1/document-ocr/documents",
    tag = "document-ocr",
    description = "List scanned documents, registered first, optionally filtered by status and document kind. Requires permission document_ocr:read.",
    params(DocumentListQuery),
    responses((status = 200, description = "Document page", body = Envelope<Vec<OcrDocument>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_documents(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<DocumentListQuery>,
) -> Result<Json<Envelope<Vec<OcrDocument>>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:read").await?;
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
        documents.into_iter().map(OcrDocument::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/document-ocr/documents`.
#[utoipa::path(
    post,
    path = "/api/v1/document-ocr/documents",
    tag = "document-ocr",
    description = "Register one scanned document. Only the file reference and its SHA-256 hash are registered, never the file itself. A taken code answers 409 OCR_DOCUMENT_CODE_ALREADY_EXISTS. Requires permission document_ocr:manage.",
    request_body = OcrDocumentRequest,
    responses((status = 201, description = "Created document", body = Envelope<OcrDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<OcrDocumentRequest>,
) -> Result<(StatusCode, Json<Envelope<OcrDocument>>), ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:manage").await?;
    let document =
        service::create_document(&state.pool, &caller, DocumentInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(OcrDocument::from(document)),
    ))
}

/// `GET /api/v1/document-ocr/documents/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/document-ocr/documents/{id}",
    tag = "document-ocr",
    description = "Get one scanned document; another center document answers OCR_DOCUMENT_NOT_FOUND. Requires permission document_ocr:read.",
    params(("id" = String, Path, description = "Document id")),
    responses((status = 200, description = "Document", body = Envelope<OcrDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
) -> Result<Json<Envelope<OcrDocument>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:read").await?;
    let document = service::get_document(&state.pool, &caller, &document_id).await?;
    Ok(Envelope::ok(OcrDocument::from(document)))
}

/// `PUT /api/v1/document-ocr/documents/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/document-ocr/documents/{id}",
    tag = "document-ocr",
    description = "Replace one registered document with no OCR run yet. Once a run exists the registered file freezes and answers 422 OCR_INVALID_TRANSITION. Requires permission document_ocr:manage.",
    params(("id" = String, Path, description = "Document id")),
    request_body = OcrDocumentRequest,
    responses((status = 200, description = "Updated document", body = Envelope<OcrDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
    Json(request): Json<OcrDocumentRequest>,
) -> Result<Json<Envelope<OcrDocument>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:manage").await?;
    let document = service::update_document(
        &state.pool,
        &caller,
        &document_id,
        DocumentInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(OcrDocument::from(document)))
}

/// `POST /api/v1/document-ocr/documents/{id}/archive`.
#[utoipa::path(
    post,
    path = "/api/v1/document-ocr/documents/{id}/archive",
    tag = "document-ocr",
    description = "Archive one registered document. An active run or a field awaiting review blocks archiving with 422 OCR_INVALID_TRANSITION. Requires permission document_ocr:manage.",
    params(("id" = String, Path, description = "Document id")),
    responses((status = 200, description = "Updated document", body = Envelope<OcrDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn archive_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
) -> Result<Json<Envelope<OcrDocument>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:manage").await?;
    let document = service::archive_document(&state.pool, &caller, &document_id).await?;
    Ok(Envelope::ok(OcrDocument::from(document)))
}

/// `POST /api/v1/document-ocr/documents/{id}/restore`.
#[utoipa::path(
    post,
    path = "/api/v1/document-ocr/documents/{id}/restore",
    tag = "document-ocr",
    description = "Restore one archived document to registered. Other states answer 422 OCR_INVALID_TRANSITION. Requires permission document_ocr:manage.",
    params(("id" = String, Path, description = "Document id")),
    responses((status = 200, description = "Updated document", body = Envelope<OcrDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn restore_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
) -> Result<Json<Envelope<OcrDocument>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:manage").await?;
    let document = service::restore_document(&state.pool, &caller, &document_id).await?;
    Ok(Envelope::ok(OcrDocument::from(document)))
}

/// `DELETE /api/v1/document-ocr/documents/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/document-ocr/documents/{id}",
    tag = "document-ocr",
    description = "Soft-delete one archived document, or a registered document with no OCR run yet. Requires permission document_ocr:manage.",
    params(("id" = String, Path, description = "Document id")),
    responses((status = 200, description = "Deleted document", body = Envelope<OcrDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
) -> Result<Json<Envelope<OcrDocument>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:manage").await?;
    let document = service::delete_document(&state.pool, &caller, &document_id).await?;
    Ok(Envelope::ok(OcrDocument::from(document)))
}

// ---------------------------------------------------------------------
// Runs
// ---------------------------------------------------------------------

/// `GET /api/v1/document-ocr/documents/{id}/runs`.
#[utoipa::path(
    get,
    path = "/api/v1/document-ocr/documents/{id}/runs",
    tag = "document-ocr",
    description = "List OCR runs of one document, newest first. Requires permission document_ocr:read.",
    params(("id" = String, Path, description = "Document id"), PageQuery),
    responses((status = 200, description = "Run page", body = Envelope<Vec<OcrRun>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_document_runs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Json<Envelope<Vec<OcrRun>>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (runs, total) = service::list_document_runs(
        &state.pool,
        &caller,
        &document_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        runs.into_iter().map(OcrRun::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/document-ocr/documents/{id}/runs`.
#[utoipa::path(
    post,
    path = "/api/v1/document-ocr/documents/{id}/runs",
    tag = "document-ocr",
    description = "Queue one OCR run on a registered document. No engine runs: the engine label is stated manually (default manual, not_run while nothing has run) and staff move the run through its lifecycle. Another active run answers 409 OCR_RUN_ALREADY_ACTIVE. Requires permission document_ocr:manage.",
    params(("id" = String, Path, description = "Document id")),
    request_body = OcrRunRequest,
    responses((status = 201, description = "Created run", body = Envelope<OcrRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
    Json(request): Json<OcrRunRequest>,
) -> Result<(StatusCode, Json<Envelope<OcrRun>>), ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:manage").await?;
    let run =
        service::create_run(&state.pool, &caller, &document_id, RunInput::from(request)).await?;
    Ok((StatusCode::CREATED, Envelope::ok(OcrRun::from(run))))
}

/// `GET /api/v1/document-ocr/runs`.
#[utoipa::path(
    get,
    path = "/api/v1/document-ocr/runs",
    tag = "document-ocr",
    description = "List OCR runs across documents, active first then awaiting review, optionally filtered by status. Requires permission document_ocr:read.",
    params(StatusListQuery),
    responses((status = 200, description = "Run page", body = Envelope<Vec<OcrRun>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_runs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<StatusListQuery>,
) -> Result<Json<Envelope<Vec<OcrRun>>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (runs, total) = service::list_runs(
        &state.pool,
        &caller,
        query.status.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        runs.into_iter().map(OcrRun::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/document-ocr/runs/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/document-ocr/runs/{id}",
    tag = "document-ocr",
    description = "Get one OCR run; another center run answers OCR_RUN_NOT_FOUND. Requires permission document_ocr:read.",
    params(("id" = String, Path, description = "Run id")),
    responses((status = 200, description = "Run", body = Envelope<OcrRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
) -> Result<Json<Envelope<OcrRun>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:read").await?;
    let run = service::get_run(&state.pool, &caller, &run_id).await?;
    Ok(Envelope::ok(OcrRun::from(run)))
}

/// `POST /api/v1/document-ocr/runs/{id}/transition`.
#[utoipa::path(
    post,
    path = "/api/v1/document-ocr/runs/{id}/transition",
    tag = "document-ocr",
    description = "Move one run: queued to processing or failed, processing to completed or failed, failed back to queued, completed to reviewed once at least one field exists and none is pending (otherwise 422 OCR_RUN_NOT_READY). The failure reason is required for failed. No OCR engine is called. Requires permission document_ocr:manage.",
    params(("id" = String, Path, description = "Run id")),
    request_body = OcrRunTransitionRequest,
    responses((status = 200, description = "Updated run", body = Envelope<OcrRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn transition_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
    Json(request): Json<OcrRunTransitionRequest>,
) -> Result<Json<Envelope<OcrRun>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:manage").await?;
    let run = service::transition_run(
        &state.pool,
        &caller,
        &run_id,
        RunTransitionInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(OcrRun::from(run)))
}

// ---------------------------------------------------------------------
// Extracted fields
// ---------------------------------------------------------------------

/// `GET /api/v1/document-ocr/runs/{id}/fields`.
#[utoipa::path(
    get,
    path = "/api/v1/document-ocr/runs/{id}/fields",
    tag = "document-ocr",
    description = "List extracted fields of one run, pending and lowest confidence first, optionally filtered by status. Sensitive values are masked to their last four characters. Requires permission document_ocr:read.",
    params(("id" = String, Path, description = "Run id"), StatusListQuery),
    responses((status = 200, description = "Field page", body = Envelope<Vec<OcrField>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_run_fields(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
    Query(query): Query<StatusListQuery>,
) -> Result<Json<Envelope<Vec<OcrField>>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (fields, total) = service::list_run_fields(
        &state.pool,
        &caller,
        &run_id,
        query.status.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        fields.into_iter().map(OcrField::masked).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/document-ocr/runs/{id}/fields`.
#[utoipa::path(
    post,
    path = "/api/v1/document-ocr/runs/{id}/fields",
    tag = "document-ocr",
    description = "Record one extracted field on a completed run, with an integer confidence percent and a sensitivity flag (known sensitive names are always sensitive). A taken field name answers 409 OCR_FIELD_ALREADY_EXISTS. Requires permission document_ocr:manage.",
    params(("id" = String, Path, description = "Run id")),
    request_body = OcrFieldRequest,
    responses((status = 201, description = "Created field", body = Envelope<OcrField>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_field(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
    Json(request): Json<OcrFieldRequest>,
) -> Result<(StatusCode, Json<Envelope<OcrField>>), ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:manage").await?;
    let field =
        service::create_field(&state.pool, &caller, &run_id, FieldInput::from(request)).await?;
    Ok((StatusCode::CREATED, Envelope::ok(OcrField::full(field))))
}

/// `GET /api/v1/document-ocr/fields`.
#[utoipa::path(
    get,
    path = "/api/v1/document-ocr/fields",
    tag = "document-ocr",
    description = "List extracted fields across runs, pending and lowest confidence first, optionally filtered by status. Sensitive values are masked to their last four characters. Requires permission document_ocr:read.",
    params(StatusListQuery),
    responses((status = 200, description = "Field page", body = Envelope<Vec<OcrField>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_fields(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<StatusListQuery>,
) -> Result<Json<Envelope<Vec<OcrField>>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (fields, total) = service::list_fields(
        &state.pool,
        &caller,
        query.status.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        fields.into_iter().map(OcrField::masked).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/document-ocr/fields/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/document-ocr/fields/{id}",
    tag = "document-ocr",
    description = "Get one extracted field with its full value; another center field answers OCR_FIELD_NOT_FOUND. Manager only, because list reads mask sensitive values. Requires permission document_ocr:manage.",
    params(("id" = String, Path, description = "Field id")),
    responses((status = 200, description = "Field", body = Envelope<OcrField>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_field(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(field_id): Path<String>,
) -> Result<Json<Envelope<OcrField>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:manage").await?;
    let field = service::get_field(&state.pool, &caller, &field_id).await?;
    Ok(Envelope::ok(OcrField::full(field)))
}

/// `PUT /api/v1/document-ocr/fields/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/document-ocr/fields/{id}",
    tag = "document-ocr",
    description = "Replace one pending field of a completed run. A reviewed field is history and answers 422 OCR_INVALID_TRANSITION. Requires permission document_ocr:manage.",
    params(("id" = String, Path, description = "Field id")),
    request_body = OcrFieldRequest,
    responses((status = 200, description = "Updated field", body = Envelope<OcrField>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_field(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(field_id): Path<String>,
    Json(request): Json<OcrFieldRequest>,
) -> Result<Json<Envelope<OcrField>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:manage").await?;
    let field =
        service::update_field(&state.pool, &caller, &field_id, FieldInput::from(request)).await?;
    Ok(Envelope::ok(OcrField::full(field)))
}

/// `DELETE /api/v1/document-ocr/fields/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/document-ocr/fields/{id}",
    tag = "document-ocr",
    description = "Soft-delete one pending field of a completed run. A reviewed field is history. Requires permission document_ocr:manage.",
    params(("id" = String, Path, description = "Field id")),
    responses((status = 200, description = "Deleted field", body = Envelope<OcrField>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_field(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(field_id): Path<String>,
) -> Result<Json<Envelope<OcrField>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:manage").await?;
    let field = service::delete_field(&state.pool, &caller, &field_id).await?;
    Ok(Envelope::ok(OcrField::full(field)))
}

/// `POST /api/v1/document-ocr/fields/{id}/review`.
#[utoipa::path(
    post,
    path = "/api/v1/document-ocr/fields/{id}/review",
    tag = "document-ocr",
    description = "Review one pending field: approved keeps the extracted value, corrected states the replacement value, rejected discards the field. The reviewer is stamped on the row. Requires permission document_ocr:manage.",
    params(("id" = String, Path, description = "Field id")),
    request_body = OcrFieldReviewRequest,
    responses((status = 200, description = "Reviewed field", body = Envelope<OcrField>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn review_field(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(field_id): Path<String>,
    Json(request): Json<OcrFieldReviewRequest>,
) -> Result<Json<Envelope<OcrField>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:manage").await?;
    let field =
        service::review_field(&state.pool, &caller, &field_id, ReviewInput::from(request)).await?;
    Ok(Envelope::ok(OcrField::full(field)))
}

/// `GET /api/v1/document-ocr/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/document-ocr/summary",
    tag = "document-ocr",
    description = "Registry counts for the summary cards. Requires permission document_ocr:read.",
    responses((status = 200, description = "Document OCR summary", body = Envelope<DocumentOcrSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn document_ocr_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<DocumentOcrSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "document_ocr:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(DocumentOcrSummary::from(summary)))
}
