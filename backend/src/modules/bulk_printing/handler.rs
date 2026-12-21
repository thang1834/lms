//! HTTP handlers for bulk printing (phase 9,
//! feature 72): staff assemble one print batch
//! per document type with one item per recipient
//! and record each item outcome while the batch
//! prints. The service layer owns validation and
//! the lifecycle; these handlers authenticate,
//! check the permission plus a matrix role and
//! center scope, and map DTOs.
//!
//! RBAC: `print:read` and `print:manage` for
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`. Audit rows carry document
//! type/status/counts only -- never recipient
//! names and never the batch note.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::bulk_printing::repository::{BatchRow, ItemRow, SummaryRow};
use crate::modules::bulk_printing::service::{self, BatchInput, BatchListQuery, Caller, ItemInput};

/// Roles that may read or manage print batches.
const OPERATOR_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One recipient line of a new print batch.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PrintItemRequest {
    pub recipient_name: String,
    pub reference_code: Option<String>,
    /// Pages of this item, 1-100 (default 1).
    pub page_count: Option<i32>,
    pub note: Option<String>,
}

/// Create one draft print batch with its items.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreatePrintBatchRequest {
    pub title: String,
    /// `certificate`, `student_card`, `receipt`,
    /// `report_card`, `contract`,
    /// `attendance_sheet`, `exam_paper` or `custom`.
    pub document_type: String,
    /// `a4` (default), `a5`, `a3`, `letter` or
    /// `card`.
    pub paper_size: Option<String>,
    /// `portrait` (default) or `landscape`.
    pub orientation: Option<String>,
    /// `grayscale` (default) or `color`.
    pub color_mode: Option<String>,
    pub duplex: Option<bool>,
    /// Copies of each item, 1-20 (default 1).
    pub copies_per_item: Option<i32>,
    /// `normal` (default), `high` or `urgent`.
    pub priority: Option<String>,
    pub note: Option<String>,
    /// 1-500 recipient items, in print order.
    pub items: Vec<PrintItemRequest>,
}

/// Record one item outcome.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PrintItemStatusRequest {
    /// `pending`, `printed`, `failed` or
    /// `skipped`.
    pub status: String,
}

/// One print batch.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PrintBatch {
    pub id: String,
    pub title: String,
    pub document_type: String,
    pub paper_size: String,
    pub orientation: String,
    pub color_mode: String,
    pub duplex: bool,
    pub copies_per_item: i32,
    pub priority: String,
    /// `draft`, `queued`, `printing`, `completed`,
    /// `failed` or `cancelled`.
    pub status: String,
    pub note: Option<String>,
    pub item_count: i64,
    pub printed_count: i64,
    pub failed_count: i64,
    pub skipped_count: i64,
    /// Item pages times copies per item.
    pub total_pages: i64,
    pub created_by_name: Option<String>,
    pub queued_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<BatchRow> for PrintBatch {
    fn from(row: BatchRow) -> Self {
        Self {
            id: row.id,
            title: row.title,
            document_type: row.document_type,
            paper_size: row.paper_size,
            orientation: row.orientation,
            color_mode: row.color_mode,
            duplex: row.duplex,
            copies_per_item: row.copies_per_item,
            priority: row.priority,
            status: row.status,
            note: row.note,
            item_count: row.item_count,
            printed_count: row.printed_count,
            failed_count: row.failed_count,
            skipped_count: row.skipped_count,
            total_pages: row.total_pages,
            created_by_name: row.created_by_name,
            queued_at: row.queued_at,
            started_at: row.started_at,
            finished_at: row.finished_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// One recipient item of a print batch.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PrintBatchItem {
    pub id: String,
    pub sequence: i32,
    pub recipient_name: String,
    pub reference_code: Option<String>,
    pub page_count: i32,
    /// `pending`, `printed`, `failed` or
    /// `skipped`.
    pub status: String,
    pub note: Option<String>,
    pub printed_at: Option<String>,
}

impl From<ItemRow> for PrintBatchItem {
    fn from(row: ItemRow) -> Self {
        Self {
            id: row.id,
            sequence: row.sequence,
            recipient_name: row.recipient_name,
            reference_code: row.reference_code,
            page_count: row.page_count,
            status: row.status,
            note: row.note,
            printed_at: row.printed_at,
        }
    }
}

/// One batch with all of its items.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PrintBatchDetail {
    #[serde(flatten)]
    pub batch: PrintBatch,
    pub items: Vec<PrintBatchItem>,
}

impl From<(BatchRow, Vec<ItemRow>)> for PrintBatchDetail {
    fn from((batch, items): (BatchRow, Vec<ItemRow>)) -> Self {
        Self {
            batch: PrintBatch::from(batch),
            items: items.into_iter().map(PrintBatchItem::from).collect(),
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListPrintBatchesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub document_type: Option<String>,
    pub search: Option<String>,
}

/// Print counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PrintSummary {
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

impl From<SummaryRow> for PrintSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            batches_total: row.batches_total,
            batches_draft: row.batches_draft,
            batches_queued: row.batches_queued,
            batches_printing: row.batches_printing,
            batches_completed: row.batches_completed,
            batches_failed: row.batches_failed,
            batches_cancelled: row.batches_cancelled,
            items_total: row.items_total,
            items_printed: row.items_printed,
            pages_total: row.pages_total,
            latest_batch_at: row.latest_batch_at,
        }
    }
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
        .any(|role| OPERATOR_ROLES.contains(&role.as_str()))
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
// Handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/print-batches` — batch list.
#[utoipa::path(
    get,
    path = "/api/v1/print-batches",
    tag = "bulk-printing",
    description = "List bulk print batches of the caller's center (feature 72), printing and queued first by priority then newest, optionally filtered by status, document type and title search. Requires permission print:read.",
    params(ListPrintBatchesQuery),
    responses((status = 200, description = "Print batch page", body = Envelope<Vec<PrintBatch>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_batches(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPrintBatchesQuery>,
) -> Result<Json<Envelope<Vec<PrintBatch>>>, ApiError> {
    let caller = authorize(&state, &headers, "print:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (batches, total) = service::list_batches(
        &state.pool,
        &caller,
        BatchListQuery {
            status: query.status.as_deref(),
            document_type: query.document_type.as_deref(),
            search: query.search.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        batches.into_iter().map(PrintBatch::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/print-batches` — create a draft.
#[utoipa::path(
    post,
    path = "/api/v1/print-batches",
    tag = "bulk-printing",
    description = "Create a draft bulk print batch with 1-500 recipient items, shared paper size, orientation, color mode, duplex, copies per item and priority. No document is rendered and no printer is contacted. Requires permission print:manage.",
    request_body = CreatePrintBatchRequest,
    responses((status = 201, description = "Created print batch with items", body = Envelope<PrintBatchDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreatePrintBatchRequest>,
) -> Result<(StatusCode, Json<Envelope<PrintBatchDetail>>), ApiError> {
    let caller = authorize(&state, &headers, "print:manage").await?;
    let detail = service::create_batch(
        &state.pool,
        &caller,
        BatchInput {
            title: request.title,
            document_type: request.document_type,
            paper_size: request.paper_size,
            orientation: request.orientation,
            color_mode: request.color_mode,
            duplex: request.duplex,
            copies_per_item: request.copies_per_item,
            priority: request.priority,
            note: request.note,
            items: request
                .items
                .into_iter()
                .map(|item| ItemInput {
                    recipient_name: item.recipient_name,
                    reference_code: item.reference_code,
                    page_count: item.page_count,
                    note: item.note,
                })
                .collect(),
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(PrintBatchDetail::from(detail)),
    ))
}

/// `GET /api/v1/print-batches/summary` — counts.
#[utoipa::path(
    get,
    path = "/api/v1/print-batches/summary",
    tag = "bulk-printing",
    description = "Count print batches by status with item and page totals and the latest batch time, for the caller's center. Requires permission print:read.",
    responses((status = 200, description = "Print summary", body = Envelope<PrintSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn print_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<PrintSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "print:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(PrintSummary::from(summary)))
}

/// `GET /api/v1/print-batches/{id}` — with items.
#[utoipa::path(
    get,
    path = "/api/v1/print-batches/{id}",
    tag = "bulk-printing",
    description = "Get one print batch of the caller's center with all recipient items in print order; another center's batch answers PRINT_BATCH_NOT_FOUND. Requires permission print:read.",
    params(("id" = String, Path, description = "Print batch id")),
    responses((status = 200, description = "Print batch with items", body = Envelope<PrintBatchDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
) -> Result<Json<Envelope<PrintBatchDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "print:read").await?;
    let detail = service::get_batch(&state.pool, &caller, &batch_id).await?;
    Ok(Envelope::ok(PrintBatchDetail::from(detail)))
}

/// `DELETE /api/v1/print-batches/{id}` — remove.
#[utoipa::path(
    delete,
    path = "/api/v1/print-batches/{id}",
    tag = "bulk-printing",
    description = "Soft-delete a draft, completed, failed or cancelled print batch together with its items; a queued or printing batch answers 422 PRINT_BATCH_INVALID_TRANSITION. Requires permission print:manage.",
    params(("id" = String, Path, description = "Print batch id")),
    responses((status = 200, description = "Deleted print batch with items", body = Envelope<PrintBatchDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
) -> Result<Json<Envelope<PrintBatchDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "print:manage").await?;
    let detail = service::get_batch(&state.pool, &caller, &batch_id).await?;
    service::delete_batch(&state.pool, &caller, &batch_id).await?;
    Ok(Envelope::ok(PrintBatchDetail::from(detail)))
}

/// `POST /api/v1/print-batches/{id}/queue`.
#[utoipa::path(
    post,
    path = "/api/v1/print-batches/{id}/queue",
    tag = "bulk-printing",
    description = "Queue a draft print batch for printing. Requires permission print:manage.",
    params(("id" = String, Path, description = "Print batch id")),
    responses((status = 200, description = "Queued print batch with items", body = Envelope<PrintBatchDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn queue_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
) -> Result<Json<Envelope<PrintBatchDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "print:manage").await?;
    let detail = service::queue_batch(&state.pool, &caller, &batch_id).await?;
    Ok(Envelope::ok(PrintBatchDetail::from(detail)))
}

/// `POST /api/v1/print-batches/{id}/start`.
#[utoipa::path(
    post,
    path = "/api/v1/print-batches/{id}/start",
    tag = "bulk-printing",
    description = "Start printing a queued print batch. Requires permission print:manage.",
    params(("id" = String, Path, description = "Print batch id")),
    responses((status = 200, description = "Printing print batch with items", body = Envelope<PrintBatchDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn start_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
) -> Result<Json<Envelope<PrintBatchDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "print:manage").await?;
    let detail = service::start_batch(&state.pool, &caller, &batch_id).await?;
    Ok(Envelope::ok(PrintBatchDetail::from(detail)))
}

/// `POST /api/v1/print-batches/{id}/complete`.
#[utoipa::path(
    post,
    path = "/api/v1/print-batches/{id}/complete",
    tag = "bulk-printing",
    description = "Finish a printing batch: still-pending items count as printed, and any failed item makes the batch failed instead of completed. Requires permission print:manage.",
    params(("id" = String, Path, description = "Print batch id")),
    responses((status = 200, description = "Finished print batch with items", body = Envelope<PrintBatchDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn complete_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
) -> Result<Json<Envelope<PrintBatchDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "print:manage").await?;
    let detail = service::complete_batch(&state.pool, &caller, &batch_id).await?;
    Ok(Envelope::ok(PrintBatchDetail::from(detail)))
}

/// `POST /api/v1/print-batches/{id}/cancel`.
#[utoipa::path(
    post,
    path = "/api/v1/print-batches/{id}/cancel",
    tag = "bulk-printing",
    description = "Cancel a draft, queued or printing print batch. Requires permission print:manage.",
    params(("id" = String, Path, description = "Print batch id")),
    responses((status = 200, description = "Cancelled print batch with items", body = Envelope<PrintBatchDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
) -> Result<Json<Envelope<PrintBatchDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "print:manage").await?;
    let detail = service::cancel_batch(&state.pool, &caller, &batch_id).await?;
    Ok(Envelope::ok(PrintBatchDetail::from(detail)))
}

/// `POST /api/v1/print-batches/{id}/items/{itemId}/status`.
#[utoipa::path(
    post,
    path = "/api/v1/print-batches/{id}/items/{itemId}/status",
    tag = "bulk-printing",
    description = "Record one item outcome (pending, printed, failed or skipped) while its batch is queued or printing; an item outside the batch answers PRINT_ITEM_NOT_FOUND. Requires permission print:manage.",
    params(("id" = String, Path, description = "Print batch id"), ("itemId" = String, Path, description = "Print item id")),
    request_body = PrintItemStatusRequest,
    responses((status = 200, description = "Print batch with updated items", body = Envelope<PrintBatchDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn set_item_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((batch_id, item_id)): Path<(String, String)>,
    Json(request): Json<PrintItemStatusRequest>,
) -> Result<Json<Envelope<PrintBatchDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "print:manage").await?;
    let detail =
        service::set_item_status(&state.pool, &caller, &batch_id, &item_id, &request.status)
            .await?;
    Ok(Envelope::ok(PrintBatchDetail::from(detail)))
}
