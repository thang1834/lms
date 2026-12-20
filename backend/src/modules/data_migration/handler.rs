//! HTTP handlers for data migration and
//! reconciliation (phase 2, feature 85): center
//! managers keep a ledger of migration batches, record
//! source-vs-target counts per dataset, run in
//! parallel, and sign off only when no discrepancy is
//! unresolved. The service layer owns validation, the
//! lifecycle and the sign-off gate; these handlers
//! authenticate, check the permission plus a matrix
//! role and center scope, and map DTOs.
//!
//! RBAC: `data-migration:read` and
//! `data-migration:manage` for `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER`; `data-migration:approve`
//! (sign-off, rollback) for the same two roles, with a
//! four-eyes ban on the creator signing off alone.
//! Audit rows carry code, status and counts only --
//! never the batch name, note, explanation or minute
//! content.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::data_migration::repository::{BatchRow, LineRow, MinuteRow, SummaryRow};
use crate::modules::data_migration::service::{self, BatchInput, Caller, LineInput, MinuteInput};

/// Roles that may read, manage and approve batches.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create or replace one migration batch.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertDataMigrationBatchRequest {
    /// Runbook code, unique among live batches.
    pub code: String,
    pub name: String,
    /// Legacy/source system the data comes from.
    pub source_system: String,
    /// `YYYY-MM-DD`.
    pub planned_cutover_date: Option<String>,
    pub note: Option<String>,
}

/// One migration batch with reconciliation totals.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DataMigrationBatch {
    pub id: String,
    pub code: String,
    pub name: String,
    pub source_system: String,
    /// `draft`, `in_progress`, `parallel_run`,
    /// `signed_off`, `rolled_back` or `cancelled`.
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
    pub created_by_name: Option<String>,
    /// Live reconciliation lines recorded.
    pub line_count: i64,
    /// Differing lines not yet accepted.
    pub unresolved_discrepancies: i64,
    /// Differing lines accepted with an explanation.
    pub accepted_discrepancies: i64,
    pub created_at: String,
    pub updated_at: String,
}

impl From<BatchRow> for DataMigrationBatch {
    fn from(row: BatchRow) -> Self {
        Self {
            id: row.id,
            code: row.code,
            name: row.name,
            source_system: row.source_system,
            status: row.status,
            planned_cutover_date: row.planned_cutover_date,
            note: row.note,
            started_at: row.started_at,
            parallel_run_started_at: row.parallel_run_started_at,
            signed_off_by_name: row.signed_off_by_name,
            signed_off_at: row.signed_off_at,
            rolled_back_by_name: row.rolled_back_by_name,
            rolled_back_at: row.rolled_back_at,
            rollback_reason: row.rollback_reason,
            created_by_name: row.created_by_name,
            line_count: row.line_count,
            unresolved_discrepancies: row.unresolved_discrepancies,
            accepted_discrepancies: row.accepted_discrepancies,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListDataMigrationBatchesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    /// Matches code, name or source system.
    pub search: Option<String>,
}

/// Optional note recorded as the transition minute.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DataMigrationNoteRequest {
    pub note: Option<String>,
}

/// Rollback decision with its mandatory reason.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RollbackDataMigrationBatchRequest {
    pub reason: String,
}

/// Record source-vs-target counts for one dataset.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertReconciliationLineRequest {
    /// `students`, `teachers`, `classes`,
    /// `enrollments`, `subjects`, `courses`,
    /// `invoices` or `other`.
    pub dataset_code: String,
    pub source_count: i64,
    pub target_count: i64,
    /// Accept a differing count; requires `explanation`.
    pub accepted_discrepancy: Option<bool>,
    pub explanation: Option<String>,
}

/// One reconciliation line with its derived state.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DataMigrationReconciliationLine {
    pub id: String,
    pub batch_id: String,
    pub dataset_code: String,
    pub source_count: i64,
    pub target_count: i64,
    /// `targetCount - sourceCount`.
    pub discrepancy: i64,
    /// `matched`, `unresolved` or `accepted`.
    pub status: String,
    pub accepted_discrepancy: bool,
    pub explanation: Option<String>,
    pub updated_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<LineRow> for DataMigrationReconciliationLine {
    fn from(row: LineRow) -> Self {
        Self {
            status: service::line_status(
                row.source_count,
                row.target_count,
                row.accepted_discrepancy,
            )
            .to_string(),
            discrepancy: row.target_count - row.source_count,
            id: row.id,
            batch_id: row.batch_id,
            dataset_code: row.dataset_code,
            source_count: row.source_count,
            target_count: row.target_count,
            accepted_discrepancy: row.accepted_discrepancy,
            explanation: row.explanation,
            updated_by_name: row.updated_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Record one parallel-run or free-note minute.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateDataMigrationMinuteRequest {
    /// `parallel_run` or `note`.
    pub kind: String,
    pub title: String,
    pub content: String,
    /// `passed`, `failed` or `not_applicable`.
    pub outcome: Option<String>,
}

/// One immutable minute of a batch.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DataMigrationMinute {
    pub id: String,
    pub batch_id: String,
    /// `parallel_run`, `sign_off`, `rollback` or `note`.
    pub kind: String,
    pub title: String,
    pub content: String,
    /// `passed`, `failed` or `not_applicable`.
    pub outcome: String,
    pub created_by_name: Option<String>,
    pub created_at: String,
}

impl From<MinuteRow> for DataMigrationMinute {
    fn from(row: MinuteRow) -> Self {
        Self {
            id: row.id,
            batch_id: row.batch_id,
            kind: row.kind,
            title: row.title,
            content: row.content,
            outcome: row.outcome,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListDataMigrationMinutesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// Batch counts by status plus open discrepancies.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DataMigrationSummary {
    pub total: i64,
    pub draft: i64,
    pub in_progress: i64,
    pub parallel_run: i64,
    pub signed_off: i64,
    pub rolled_back: i64,
    pub cancelled: i64,
    pub unresolved_discrepancies: i64,
}

impl From<SummaryRow> for DataMigrationSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            total: row.total,
            draft: row.draft,
            in_progress: row.in_progress,
            parallel_run: row.parallel_run,
            signed_off: row.signed_off,
            rolled_back: row.rolled_back,
            cancelled: row.cancelled,
            unresolved_discrepancies: row.unresolved_discrepancies,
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

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing.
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
        .any(|role| MANAGER_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        user_id: authorized.user_id().to_string(),
        center_id,
        roles,
    })
}

fn batch_input(request: UpsertDataMigrationBatchRequest) -> BatchInput {
    BatchInput {
        code: request.code,
        name: request.name,
        source_system: request.source_system,
        planned_cutover_date: request.planned_cutover_date,
        note: request.note,
    }
}

// ---------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/data-migrations` — batches of the center.
#[utoipa::path(
    get,
    path = "/api/v1/data-migrations",
    tag = "data-migration",
    description = "List data migration batches of the caller's center (feature 85), newest first, optionally filtered by status and searched by code, name or source system; each row carries reconciliation line and discrepancy totals. Requires permission data-migration:read.",
    params(ListDataMigrationBatchesQuery),
    responses((status = 200, description = "Data migration batch page", body = Envelope<Vec<DataMigrationBatch>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_data_migration_batches(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListDataMigrationBatchesQuery>,
) -> Result<Json<Envelope<Vec<DataMigrationBatch>>>, ApiError> {
    let caller = authorize(&state, &headers, "data-migration:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (batches, total) = service::list_batches(
        &state.pool,
        &caller,
        query.status.as_deref(),
        query.search.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        batches.into_iter().map(DataMigrationBatch::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/data-migrations` — open one batch.
#[utoipa::path(
    post,
    path = "/api/v1/data-migrations",
    tag = "data-migration",
    description = "Create a draft data migration batch with a code unique among live batches of the center, its source system and an optional planned cutover date. A duplicate code answers 409 DATA_MIGRATION_CODE_ALREADY_EXISTS. Audit-logged with code and status. Requires permission data-migration:manage.",
    request_body = UpsertDataMigrationBatchRequest,
    responses((status = 201, description = "Created data migration batch", body = Envelope<DataMigrationBatch>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_data_migration_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpsertDataMigrationBatchRequest>,
) -> Result<(StatusCode, Json<Envelope<DataMigrationBatch>>), ApiError> {
    let caller = authorize(&state, &headers, "data-migration:manage").await?;
    let batch = service::create_batch(&state.pool, &caller, batch_input(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(DataMigrationBatch::from(batch)),
    ))
}

/// `GET /api/v1/data-migrations/summary` — status counts.
#[utoipa::path(
    get,
    path = "/api/v1/data-migrations/summary",
    tag = "data-migration",
    description = "Count data migration batches of the caller's center by status plus unresolved discrepancies on still-open batches. Requires permission data-migration:read.",
    responses((status = 200, description = "Data migration summary", body = Envelope<DataMigrationSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn data_migration_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<DataMigrationSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "data-migration:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(DataMigrationSummary::from(summary)))
}

/// `GET /api/v1/data-migrations/{id}` — one batch.
#[utoipa::path(
    get,
    path = "/api/v1/data-migrations/{id}",
    tag = "data-migration",
    description = "Get one data migration batch of the caller's center with reconciliation totals; another center's batch answers DATA_MIGRATION_BATCH_NOT_FOUND. Requires permission data-migration:read.",
    params(("id" = String, Path, description = "Data migration batch id")),
    responses((status = 200, description = "Data migration batch", body = Envelope<DataMigrationBatch>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_data_migration_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
) -> Result<Json<Envelope<DataMigrationBatch>>, ApiError> {
    let caller = authorize(&state, &headers, "data-migration:read").await?;
    let batch = service::get_batch(&state.pool, &caller, &batch_id).await?;
    Ok(Envelope::ok(DataMigrationBatch::from(batch)))
}

/// `PUT /api/v1/data-migrations/{id}` — edit an open batch.
#[utoipa::path(
    put,
    path = "/api/v1/data-migrations/{id}",
    tag = "data-migration",
    description = "Replace the code, name, source system, planned cutover date and note of an open data migration batch; a closed batch answers 422 DATA_MIGRATION_BATCH_LOCKED and a duplicate code 409 DATA_MIGRATION_CODE_ALREADY_EXISTS. Requires permission data-migration:manage.",
    params(("id" = String, Path, description = "Data migration batch id")),
    request_body = UpsertDataMigrationBatchRequest,
    responses((status = 200, description = "Updated data migration batch", body = Envelope<DataMigrationBatch>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_data_migration_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
    Json(request): Json<UpsertDataMigrationBatchRequest>,
) -> Result<Json<Envelope<DataMigrationBatch>>, ApiError> {
    let caller = authorize(&state, &headers, "data-migration:manage").await?;
    let batch =
        service::update_batch(&state.pool, &caller, &batch_id, batch_input(request)).await?;
    Ok(Envelope::ok(DataMigrationBatch::from(batch)))
}

/// `DELETE /api/v1/data-migrations/{id}` — remove a draft.
#[utoipa::path(
    delete,
    path = "/api/v1/data-migrations/{id}",
    tag = "data-migration",
    description = "Soft-delete a draft data migration batch; a batch that has started answers 422 DATA_MIGRATION_INVALID_TRANSITION (cancel it instead so the ledger keeps it). Requires permission data-migration:manage.",
    params(("id" = String, Path, description = "Data migration batch id")),
    responses((status = 200, description = "Deleted data migration batch", body = Envelope<DataMigrationBatch>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_data_migration_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
) -> Result<Json<Envelope<DataMigrationBatch>>, ApiError> {
    let caller = authorize(&state, &headers, "data-migration:manage").await?;
    let batch = service::get_batch(&state.pool, &caller, &batch_id).await?;
    service::delete_batch(&state.pool, &caller, &batch_id).await?;
    Ok(Envelope::ok(DataMigrationBatch::from(batch)))
}

/// `POST /api/v1/data-migrations/{id}/start` — begin work.
#[utoipa::path(
    post,
    path = "/api/v1/data-migrations/{id}/start",
    tag = "data-migration",
    description = "Move a draft data migration batch to in_progress and stamp its start; any other status answers 422 DATA_MIGRATION_INVALID_TRANSITION. Requires permission data-migration:manage.",
    params(("id" = String, Path, description = "Data migration batch id")),
    responses((status = 200, description = "Started data migration batch", body = Envelope<DataMigrationBatch>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn start_data_migration_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
) -> Result<Json<Envelope<DataMigrationBatch>>, ApiError> {
    let caller = authorize(&state, &headers, "data-migration:manage").await?;
    let batch = service::start_batch(&state.pool, &caller, &batch_id).await?;
    Ok(Envelope::ok(DataMigrationBatch::from(batch)))
}

/// `POST /api/v1/data-migrations/{id}/parallel-run`.
#[utoipa::path(
    post,
    path = "/api/v1/data-migrations/{id}/parallel-run",
    tag = "data-migration",
    description = "Move an in_progress batch into its parallel run and record the opening parallel-run minute (optional note) in the same transaction. Requires permission data-migration:manage.",
    params(("id" = String, Path, description = "Data migration batch id")),
    request_body = DataMigrationNoteRequest,
    responses((status = 200, description = "Batch in parallel run", body = Envelope<DataMigrationBatch>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn start_data_migration_parallel_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
    Json(request): Json<DataMigrationNoteRequest>,
) -> Result<Json<Envelope<DataMigrationBatch>>, ApiError> {
    let caller = authorize(&state, &headers, "data-migration:manage").await?;
    let batch = service::start_parallel_run(&state.pool, &caller, &batch_id, request.note).await?;
    Ok(Envelope::ok(DataMigrationBatch::from(batch)))
}

/// `POST /api/v1/data-migrations/{id}/sign-off`.
#[utoipa::path(
    post,
    path = "/api/v1/data-migrations/{id}/sign-off",
    tag = "data-migration",
    description = "Sign off an in_progress or parallel_run batch and record the sign-off minute. Blocked with 422 DATA_MIGRATION_NO_RECONCILIATION_LINES when no line is recorded, 422 DATA_MIGRATION_HAS_UNRESOLVED_DISCREPANCIES while a differing line is not accepted, and 403 DATA_MIGRATION_SELF_SIGN_OFF for the batch creator (four eyes). Requires permission data-migration:approve.",
    params(("id" = String, Path, description = "Data migration batch id")),
    request_body = DataMigrationNoteRequest,
    responses((status = 200, description = "Signed-off data migration batch", body = Envelope<DataMigrationBatch>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn sign_off_data_migration_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
    Json(request): Json<DataMigrationNoteRequest>,
) -> Result<Json<Envelope<DataMigrationBatch>>, ApiError> {
    let caller = authorize(&state, &headers, "data-migration:approve").await?;
    let batch = service::sign_off_batch(&state.pool, &caller, &batch_id, request.note).await?;
    Ok(Envelope::ok(DataMigrationBatch::from(batch)))
}

/// `POST /api/v1/data-migrations/{id}/rollback`.
#[utoipa::path(
    post,
    path = "/api/v1/data-migrations/{id}/rollback",
    tag = "data-migration",
    description = "Record the rollback decision of an in_progress, parallel_run or signed_off batch with its mandatory reason as a rollback minute; executing the rollback itself stays with operator tooling. Requires permission data-migration:approve.",
    params(("id" = String, Path, description = "Data migration batch id")),
    request_body = RollbackDataMigrationBatchRequest,
    responses((status = 200, description = "Rolled-back data migration batch", body = Envelope<DataMigrationBatch>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn rollback_data_migration_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
    Json(request): Json<RollbackDataMigrationBatchRequest>,
) -> Result<Json<Envelope<DataMigrationBatch>>, ApiError> {
    let caller = authorize(&state, &headers, "data-migration:approve").await?;
    let batch = service::rollback_batch(&state.pool, &caller, &batch_id, &request.reason).await?;
    Ok(Envelope::ok(DataMigrationBatch::from(batch)))
}

/// `POST /api/v1/data-migrations/{id}/cancel`.
#[utoipa::path(
    post,
    path = "/api/v1/data-migrations/{id}/cancel",
    tag = "data-migration",
    description = "Cancel a draft or in_progress data migration batch, keeping it in the ledger; an optional note is recorded as a minute. Requires permission data-migration:manage.",
    params(("id" = String, Path, description = "Data migration batch id")),
    request_body = DataMigrationNoteRequest,
    responses((status = 200, description = "Cancelled data migration batch", body = Envelope<DataMigrationBatch>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_data_migration_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
    Json(request): Json<DataMigrationNoteRequest>,
) -> Result<Json<Envelope<DataMigrationBatch>>, ApiError> {
    let caller = authorize(&state, &headers, "data-migration:manage").await?;
    let batch = service::cancel_batch(&state.pool, &caller, &batch_id, request.note).await?;
    Ok(Envelope::ok(DataMigrationBatch::from(batch)))
}

/// `GET /api/v1/data-migrations/{id}/lines`.
#[utoipa::path(
    get,
    path = "/api/v1/data-migrations/{id}/lines",
    tag = "data-migration",
    description = "List the source-vs-target reconciliation lines of one batch ordered by dataset, each with its discrepancy and matched/unresolved/accepted state. Requires permission data-migration:read.",
    params(("id" = String, Path, description = "Data migration batch id")),
    responses((status = 200, description = "Reconciliation lines", body = Envelope<Vec<DataMigrationReconciliationLine>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_data_migration_lines(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
) -> Result<Json<Envelope<Vec<DataMigrationReconciliationLine>>>, ApiError> {
    let caller = authorize(&state, &headers, "data-migration:read").await?;
    let lines = service::list_lines(&state.pool, &caller, &batch_id).await?;
    Ok(Envelope::ok(
        lines
            .into_iter()
            .map(DataMigrationReconciliationLine::from)
            .collect(),
    ))
}

/// `POST /api/v1/data-migrations/{id}/lines`.
#[utoipa::path(
    post,
    path = "/api/v1/data-migrations/{id}/lines",
    tag = "data-migration",
    description = "Record or replace the source and target counts of one dataset on an open batch; accepting a discrepancy requires an explanation, and a closed batch answers 422 DATA_MIGRATION_BATCH_LOCKED. Audit-logged with dataset and counts. Requires permission data-migration:manage.",
    params(("id" = String, Path, description = "Data migration batch id")),
    request_body = UpsertReconciliationLineRequest,
    responses((status = 201, description = "Recorded reconciliation line", body = Envelope<DataMigrationReconciliationLine>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn upsert_data_migration_line(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
    Json(request): Json<UpsertReconciliationLineRequest>,
) -> Result<(StatusCode, Json<Envelope<DataMigrationReconciliationLine>>), ApiError> {
    let caller = authorize(&state, &headers, "data-migration:manage").await?;
    let line = service::upsert_line(
        &state.pool,
        &caller,
        &batch_id,
        LineInput {
            dataset_code: request.dataset_code,
            source_count: request.source_count,
            target_count: request.target_count,
            accepted_discrepancy: request.accepted_discrepancy.unwrap_or(false),
            explanation: request.explanation,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(DataMigrationReconciliationLine::from(line)),
    ))
}

/// `DELETE /api/v1/data-migrations/{id}/lines/{lineId}`.
#[utoipa::path(
    delete,
    path = "/api/v1/data-migrations/{id}/lines/{lineId}",
    tag = "data-migration",
    description = "Soft-delete one reconciliation line of an open batch; a missing or foreign line answers DATA_MIGRATION_LINE_NOT_FOUND and a closed batch 422 DATA_MIGRATION_BATCH_LOCKED. Requires permission data-migration:manage.",
    params(("id" = String, Path, description = "Data migration batch id"), ("lineId" = String, Path, description = "Reconciliation line id")),
    responses((status = 200, description = "Deleted reconciliation line", body = Envelope<DataMigrationReconciliationLine>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_data_migration_line(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((batch_id, line_id)): Path<(String, String)>,
) -> Result<Json<Envelope<DataMigrationReconciliationLine>>, ApiError> {
    let caller = authorize(&state, &headers, "data-migration:manage").await?;
    let lines = service::list_lines(&state.pool, &caller, &batch_id).await?;
    let line = lines
        .into_iter()
        .find(|line| line.id == line_id)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "DATA_MIGRATION_LINE_NOT_FOUND",
                "The requested reconciliation line does not exist.",
            )
        })?;
    service::delete_line(&state.pool, &caller, &batch_id, &line_id).await?;
    Ok(Envelope::ok(DataMigrationReconciliationLine::from(line)))
}

/// `GET /api/v1/data-migrations/{id}/minutes`.
#[utoipa::path(
    get,
    path = "/api/v1/data-migrations/{id}/minutes",
    tag = "data-migration",
    description = "List the immutable minutes of one batch (parallel run, sign-off, rollback, notes), newest first. Requires permission data-migration:read.",
    params(("id" = String, Path, description = "Data migration batch id"), ListDataMigrationMinutesQuery),
    responses((status = 200, description = "Minute page", body = Envelope<Vec<DataMigrationMinute>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_data_migration_minutes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
    Query(query): Query<ListDataMigrationMinutesQuery>,
) -> Result<Json<Envelope<Vec<DataMigrationMinute>>>, ApiError> {
    let caller = authorize(&state, &headers, "data-migration:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (minutes, total) = service::list_minutes(
        &state.pool,
        &caller,
        &batch_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        minutes.into_iter().map(DataMigrationMinute::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/data-migrations/{id}/minutes`.
#[utoipa::path(
    post,
    path = "/api/v1/data-migrations/{id}/minutes",
    tag = "data-migration",
    description = "Record one immutable parallel-run or note minute with its outcome on an open batch; sign-off and rollback minutes are written by those actions. Requires permission data-migration:manage.",
    params(("id" = String, Path, description = "Data migration batch id")),
    request_body = CreateDataMigrationMinuteRequest,
    responses((status = 201, description = "Recorded minute", body = Envelope<DataMigrationMinute>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_data_migration_minute(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch_id): Path<String>,
    Json(request): Json<CreateDataMigrationMinuteRequest>,
) -> Result<(StatusCode, Json<Envelope<DataMigrationMinute>>), ApiError> {
    let caller = authorize(&state, &headers, "data-migration:manage").await?;
    let minute = service::create_minute(
        &state.pool,
        &caller,
        &batch_id,
        MinuteInput {
            kind: request.kind,
            title: request.title,
            content: request.content,
            outcome: request.outcome,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(DataMigrationMinute::from(minute)),
    ))
}
