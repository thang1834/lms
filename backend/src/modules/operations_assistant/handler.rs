//! HTTP handlers for the operations
//! assistant suggestion ledger (feature 51):
//! managers configure deterministic rules,
//! run generation over the center's own data
//! and approve, reject or record applied
//! suggestions; coordinators read and propose
//! suggestions by hand. The service layer
//! owns validation and the lifecycle; these
//! handlers authenticate, check the
//! permission plus a matrix role and center
//! scope, and map DTOs.
//!
//! RBAC: `operations_assistant:read` and
//! `operations_assistant:manage` for
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`, with the service
//! narrowing rule management, generation
//! runs and decisions to `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER`. The ledger calls no
//! external AI provider, sends nothing and
//! applies no business change by itself;
//! "applied" records a change made by hand
//! in the owning module. Audit rows carry
//! kinds, statuses, priorities and counts
//! only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::operations_assistant::repository::{
    RuleRow, RunRow, SuggestionRow, SummaryRow,
};
use crate::modules::operations_assistant::service::{self, Caller, RuleInput, SuggestionInput};

/// Roles that may read the ledger and propose
/// suggestions by hand; the service narrows
/// rule management, generation runs and
/// decisions to `SUPER_ADMIN` and
/// `ACADEMIC_MANAGER`.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One deterministic rule with its suggestion
/// rollups. Only the parameters the kind uses
/// are set.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OperationsAssistantRule {
    pub id: String,
    pub code: String,
    pub display_name: String,
    /// `class_underfilled`, `class_nearly_full`,
    /// `sessions_without_teacher`,
    /// `overdue_internal_tasks`,
    /// `stale_crm_leads` or
    /// `overdue_tuition_invoices`.
    pub rule_kind: String,
    pub is_enabled: bool,
    /// Fill-rate threshold percent for the two
    /// class kinds.
    pub threshold_percent: Option<i32>,
    /// Finding count threshold for the
    /// center-level kinds.
    pub threshold_count: Option<i32>,
    /// Look-ahead or overdue window in days,
    /// per kind.
    pub window_days: Option<i32>,
    /// `urgent`, `high`, `normal` or `low`;
    /// stamped on raised suggestions.
    pub priority: String,
    pub description: Option<String>,
    pub suggestions_total: i64,
    pub suggestions_pending: i64,
    pub last_run_at: Option<String>,
    pub last_suggestions_created: Option<i32>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<RuleRow> for OperationsAssistantRule {
    fn from(row: RuleRow) -> Self {
        Self {
            id: row.id,
            code: row.code,
            display_name: row.display_name,
            rule_kind: row.rule_kind,
            is_enabled: row.is_enabled,
            threshold_percent: row.threshold_percent,
            threshold_count: row.threshold_count,
            window_days: row.window_days,
            priority: row.priority,
            description: row.description,
            suggestions_total: row.suggestions_total,
            suggestions_pending: row.suggestions_pending,
            last_run_at: row.last_run_at,
            last_suggestions_created: row.last_suggestions_created,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one deterministic rule.
/// State only the parameters the kind uses:
/// `thresholdPercent` for the class fill-rate
/// kinds, `thresholdCount` (and `windowDays`
/// where the kind has one) for the rest.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OperationsAssistantRuleRequest {
    pub code: String,
    pub display_name: String,
    pub rule_kind: String,
    pub is_enabled: Option<bool>,
    pub threshold_percent: Option<i32>,
    pub threshold_count: Option<i32>,
    pub window_days: Option<i32>,
    pub priority: Option<String>,
    pub description: Option<String>,
}

impl From<OperationsAssistantRuleRequest> for RuleInput {
    fn from(request: OperationsAssistantRuleRequest) -> Self {
        Self {
            code: request.code,
            display_name: request.display_name,
            rule_kind: request.rule_kind,
            is_enabled: request.is_enabled,
            threshold_percent: request.threshold_percent,
            threshold_count: request.threshold_count,
            window_days: request.window_days,
            priority: request.priority,
            description: request.description,
        }
    }
}

/// One suggestion in the ledger. `applied`
/// means a manager recorded that the change
/// was made by hand in the owning module;
/// the assistant itself changed nothing.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OperationsAssistantSuggestion {
    pub id: String,
    pub rule_id: Option<String>,
    pub rule_code: Option<String>,
    pub rule_display_name: Option<String>,
    /// `rule` or `manual`.
    pub source: String,
    /// One of the rule kinds, or `other`.
    pub kind: String,
    pub title: String,
    pub detail: Option<String>,
    /// `urgent`, `high`, `normal` or `low`.
    pub priority: String,
    /// `pending`, `approved`, `rejected` or
    /// `applied`.
    pub status: String,
    /// `class`, `center` or `other`.
    pub subject_kind: String,
    pub subject_id: Option<String>,
    pub subject_label: Option<String>,
    /// Measured value snapshotted at
    /// generation, with `thresholdValue` and
    /// `metricUnit` (`percent` or `count`).
    pub observed_value: Option<i64>,
    pub threshold_value: Option<i64>,
    pub metric_unit: Option<String>,
    pub decided_by_name: Option<String>,
    pub decided_at: Option<String>,
    pub rejection_reason: Option<String>,
    pub applied_by_name: Option<String>,
    pub applied_at: Option<String>,
    pub applied_note: Option<String>,
    pub created_by_id: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<SuggestionRow> for OperationsAssistantSuggestion {
    fn from(row: SuggestionRow) -> Self {
        Self {
            id: row.id,
            rule_id: row.rule_id,
            rule_code: row.rule_code,
            rule_display_name: row.rule_display_name,
            source: row.source,
            kind: row.kind,
            title: row.title,
            detail: row.detail,
            priority: row.priority,
            status: row.status,
            subject_kind: row.subject_kind,
            subject_id: row.subject_id,
            subject_label: row.subject_label,
            observed_value: row.observed_value,
            threshold_value: row.threshold_value,
            metric_unit: row.metric_unit,
            decided_by_name: row.decided_by_name,
            decided_at: row.decided_at,
            rejection_reason: row.rejection_reason,
            applied_by_name: row.applied_by_name,
            applied_at: row.applied_at,
            applied_note: row.applied_note,
            created_by_id: row.created_by_id,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Propose one suggestion by hand, or replace
/// the stated fields of a pending manual one.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OperationsAssistantSuggestionRequest {
    pub kind: Option<String>,
    pub title: String,
    pub detail: Option<String>,
    pub priority: Option<String>,
}

impl From<OperationsAssistantSuggestionRequest> for SuggestionInput {
    fn from(request: OperationsAssistantSuggestionRequest) -> Self {
        Self {
            kind: request.kind,
            title: request.title,
            detail: request.detail,
            priority: request.priority,
        }
    }
}

/// Reject one pending or approved suggestion
/// with the reason the proposer will see.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OperationsAssistantRejectRequest {
    pub reason: String,
}

/// Record that one approved suggestion was
/// carried out by hand in the owning module,
/// with an optional note saying where.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OperationsAssistantApplyRequest {
    pub note: Option<String>,
}

/// One generation run. A null `ruleId` means
/// the run evaluated every enabled rule.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OperationsAssistantRun {
    pub id: String,
    pub rule_id: Option<String>,
    pub rule_code: Option<String>,
    pub rule_display_name: Option<String>,
    pub rules_evaluated: i32,
    pub findings_total: i32,
    pub suggestions_created: i32,
    /// Findings skipped because a pending or
    /// approved suggestion already covers them.
    pub suggestions_skipped: i32,
    pub evaluated_at: String,
    pub created_by_name: Option<String>,
    pub created_at: String,
}

impl From<RunRow> for OperationsAssistantRun {
    fn from(row: RunRow) -> Self {
        Self {
            id: row.id,
            rule_id: row.rule_id,
            rule_code: row.rule_code,
            rule_display_name: row.rule_display_name,
            rules_evaluated: row.rules_evaluated,
            findings_total: row.findings_total,
            suggestions_created: row.suggestions_created,
            suggestions_skipped: row.suggestions_skipped,
            evaluated_at: row.evaluated_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
        }
    }
}

/// Ledger counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OperationsAssistantSummary {
    pub rules_total: i64,
    pub rules_enabled: i64,
    pub suggestions_total: i64,
    pub suggestions_pending: i64,
    pub suggestions_approved: i64,
    pub suggestions_rejected: i64,
    pub suggestions_applied: i64,
    /// Pending suggestions at urgent or high
    /// priority.
    pub suggestions_pending_high_priority: i64,
    pub runs_total: i64,
    pub last_run_at: Option<String>,
}

impl From<SummaryRow> for OperationsAssistantSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            rules_total: row.rules_total,
            rules_enabled: row.rules_enabled,
            suggestions_total: row.suggestions_total,
            suggestions_pending: row.suggestions_pending,
            suggestions_approved: row.suggestions_approved,
            suggestions_rejected: row.suggestions_rejected,
            suggestions_applied: row.suggestions_applied,
            suggestions_pending_high_priority: row.suggestions_pending_high_priority,
            runs_total: row.runs_total,
            last_run_at: row.last_run_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct OperationsAssistantRuleListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub rule_kind: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct OperationsAssistantSuggestionListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub kind: Option<String>,
    pub priority: Option<String>,
    pub source: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct OperationsAssistantPageQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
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
// Rules
// ---------------------------------------------------------------------

/// `GET /api/v1/operations-assistant/rules`.
#[utoipa::path(
    get,
    path = "/api/v1/operations-assistant/rules",
    tag = "operations-assistant",
    description = "List deterministic operations assistant rules, enabled first, optionally filtered by rule kind. Requires permission operations_assistant:read.",
    params(OperationsAssistantRuleListQuery),
    responses((status = 200, description = "Rule page", body = Envelope<Vec<OperationsAssistantRule>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_rules(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<OperationsAssistantRuleListQuery>,
) -> Result<Json<Envelope<Vec<OperationsAssistantRule>>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (rules, total) = service::list_rules(
        &state.pool,
        &caller,
        query.rule_kind.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        rules
            .into_iter()
            .map(OperationsAssistantRule::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/operations-assistant/rules`.
#[utoipa::path(
    post,
    path = "/api/v1/operations-assistant/rules",
    tag = "operations-assistant",
    description = "Create one deterministic rule over the center own data. State only the parameters the kind uses. A taken code answers 409 OPERATIONS_ASSISTANT_RULE_CODE_ALREADY_EXISTS. Managers only. Requires permission operations_assistant:manage.",
    request_body = OperationsAssistantRuleRequest,
    responses((status = 201, description = "Created rule", body = Envelope<OperationsAssistantRule>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<OperationsAssistantRuleRequest>,
) -> Result<(StatusCode, Json<Envelope<OperationsAssistantRule>>), ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:manage").await?;
    let rule = service::create_rule(&state.pool, &caller, RuleInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(OperationsAssistantRule::from(rule)),
    ))
}

/// `GET /api/v1/operations-assistant/rules/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/operations-assistant/rules/{id}",
    tag = "operations-assistant",
    description = "Get one rule; another center rule answers OPERATIONS_ASSISTANT_RULE_NOT_FOUND. Requires permission operations_assistant:read.",
    params(("id" = String, Path, description = "Rule id")),
    responses((status = 200, description = "Rule", body = Envelope<OperationsAssistantRule>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(rule_id): Path<String>,
) -> Result<Json<Envelope<OperationsAssistantRule>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:read").await?;
    let rule = service::get_rule(&state.pool, &caller, &rule_id).await?;
    Ok(Envelope::ok(OperationsAssistantRule::from(rule)))
}

/// `PUT /api/v1/operations-assistant/rules/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/operations-assistant/rules/{id}",
    tag = "operations-assistant",
    description = "Replace one rule, including enabling or disabling it. Managers only. Requires permission operations_assistant:manage.",
    params(("id" = String, Path, description = "Rule id")),
    request_body = OperationsAssistantRuleRequest,
    responses((status = 200, description = "Updated rule", body = Envelope<OperationsAssistantRule>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(rule_id): Path<String>,
    Json(request): Json<OperationsAssistantRuleRequest>,
) -> Result<Json<Envelope<OperationsAssistantRule>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:manage").await?;
    let rule =
        service::update_rule(&state.pool, &caller, &rule_id, RuleInput::from(request)).await?;
    Ok(Envelope::ok(OperationsAssistantRule::from(rule)))
}

/// `DELETE /api/v1/operations-assistant/rules/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/operations-assistant/rules/{id}",
    tag = "operations-assistant",
    description = "Soft-delete one rule; suggestions it raised stay in the ledger as history. Managers only. Requires permission operations_assistant:manage.",
    params(("id" = String, Path, description = "Rule id")),
    responses((status = 200, description = "Deleted rule", body = Envelope<OperationsAssistantRule>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(rule_id): Path<String>,
) -> Result<Json<Envelope<OperationsAssistantRule>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:manage").await?;
    let rule = service::delete_rule(&state.pool, &caller, &rule_id).await?;
    Ok(Envelope::ok(OperationsAssistantRule::from(rule)))
}

/// `POST /api/v1/operations-assistant/rules/{id}/run`.
#[utoipa::path(
    post,
    path = "/api/v1/operations-assistant/rules/{id}/run",
    tag = "operations-assistant",
    description = "Run generation for one enabled rule against the center own data and record the run. Findings already covered by a pending or approved suggestion are skipped, never duplicated. A disabled rule answers 422 OPERATIONS_ASSISTANT_RULE_DISABLED. Nothing in the source modules is changed. Managers only. Requires permission operations_assistant:manage.",
    params(("id" = String, Path, description = "Rule id")),
    responses((status = 201, description = "Recorded run", body = Envelope<OperationsAssistantRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn run_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(rule_id): Path<String>,
) -> Result<(StatusCode, Json<Envelope<OperationsAssistantRun>>), ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:manage").await?;
    let run = service::run_generation(&state.pool, &caller, Some(&rule_id)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(OperationsAssistantRun::from(run)),
    ))
}

// ---------------------------------------------------------------------
// Suggestions
// ---------------------------------------------------------------------

/// `GET /api/v1/operations-assistant/suggestions`.
#[utoipa::path(
    get,
    path = "/api/v1/operations-assistant/suggestions",
    tag = "operations-assistant",
    description = "List suggestions, pending first then by priority, optionally filtered by status, kind, priority and source. Requires permission operations_assistant:read.",
    params(OperationsAssistantSuggestionListQuery),
    responses((status = 200, description = "Suggestion page", body = Envelope<Vec<OperationsAssistantSuggestion>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_suggestions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<OperationsAssistantSuggestionListQuery>,
) -> Result<Json<Envelope<Vec<OperationsAssistantSuggestion>>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (suggestions, total) = service::list_suggestions(
        &state.pool,
        &caller,
        query.status.as_deref(),
        query.kind.as_deref(),
        query.priority.as_deref(),
        query.source.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        suggestions
            .into_iter()
            .map(OperationsAssistantSuggestion::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/operations-assistant/suggestions`.
#[utoipa::path(
    post,
    path = "/api/v1/operations-assistant/suggestions",
    tag = "operations-assistant",
    description = "Propose one suggestion by hand. Coordinators may propose; deciding it is manager work. Requires permission operations_assistant:manage.",
    request_body = OperationsAssistantSuggestionRequest,
    responses((status = 201, description = "Created suggestion", body = Envelope<OperationsAssistantSuggestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_suggestion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<OperationsAssistantSuggestionRequest>,
) -> Result<(StatusCode, Json<Envelope<OperationsAssistantSuggestion>>), ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:manage").await?;
    let suggestion =
        service::create_suggestion(&state.pool, &caller, SuggestionInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(OperationsAssistantSuggestion::from(suggestion)),
    ))
}

/// `GET /api/v1/operations-assistant/suggestions/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/operations-assistant/suggestions/{id}",
    tag = "operations-assistant",
    description = "Get one suggestion; another center suggestion answers OPERATIONS_ASSISTANT_SUGGESTION_NOT_FOUND. Requires permission operations_assistant:read.",
    params(("id" = String, Path, description = "Suggestion id")),
    responses((status = 200, description = "Suggestion", body = Envelope<OperationsAssistantSuggestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_suggestion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(suggestion_id): Path<String>,
) -> Result<Json<Envelope<OperationsAssistantSuggestion>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:read").await?;
    let suggestion = service::get_suggestion(&state.pool, &caller, &suggestion_id).await?;
    Ok(Envelope::ok(OperationsAssistantSuggestion::from(
        suggestion,
    )))
}

/// `PUT /api/v1/operations-assistant/suggestions/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/operations-assistant/suggestions/{id}",
    tag = "operations-assistant",
    description = "Replace the stated fields of one manual suggestion that is still pending; only its proposer or a manager may edit it. Rule-generated and decided suggestions answer 422 OPERATIONS_ASSISTANT_INVALID_TRANSITION. Requires permission operations_assistant:manage.",
    params(("id" = String, Path, description = "Suggestion id")),
    request_body = OperationsAssistantSuggestionRequest,
    responses((status = 200, description = "Updated suggestion", body = Envelope<OperationsAssistantSuggestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_suggestion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(suggestion_id): Path<String>,
    Json(request): Json<OperationsAssistantSuggestionRequest>,
) -> Result<Json<Envelope<OperationsAssistantSuggestion>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:manage").await?;
    let suggestion = service::update_suggestion(
        &state.pool,
        &caller,
        &suggestion_id,
        SuggestionInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(OperationsAssistantSuggestion::from(
        suggestion,
    )))
}

/// `DELETE /api/v1/operations-assistant/suggestions/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/operations-assistant/suggestions/{id}",
    tag = "operations-assistant",
    description = "Soft-delete one pending suggestion: its proposer or a manager. Decided suggestions are history and answer 422 OPERATIONS_ASSISTANT_INVALID_TRANSITION. Requires permission operations_assistant:manage.",
    params(("id" = String, Path, description = "Suggestion id")),
    responses((status = 200, description = "Deleted suggestion", body = Envelope<OperationsAssistantSuggestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_suggestion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(suggestion_id): Path<String>,
) -> Result<Json<Envelope<OperationsAssistantSuggestion>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:manage").await?;
    let suggestion = service::delete_suggestion(&state.pool, &caller, &suggestion_id).await?;
    Ok(Envelope::ok(OperationsAssistantSuggestion::from(
        suggestion,
    )))
}

/// `POST /api/v1/operations-assistant/suggestions/{id}/approve`.
#[utoipa::path(
    post,
    path = "/api/v1/operations-assistant/suggestions/{id}/approve",
    tag = "operations-assistant",
    description = "Approve one pending suggestion. Approval changes nothing in the owning module; the change is still made by hand there and then recorded with apply. Managers only. Requires permission operations_assistant:manage.",
    params(("id" = String, Path, description = "Suggestion id")),
    responses((status = 200, description = "Approved suggestion", body = Envelope<OperationsAssistantSuggestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn approve_suggestion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(suggestion_id): Path<String>,
) -> Result<Json<Envelope<OperationsAssistantSuggestion>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:manage").await?;
    let suggestion = service::approve_suggestion(&state.pool, &caller, &suggestion_id).await?;
    Ok(Envelope::ok(OperationsAssistantSuggestion::from(
        suggestion,
    )))
}

/// `POST /api/v1/operations-assistant/suggestions/{id}/reject`.
#[utoipa::path(
    post,
    path = "/api/v1/operations-assistant/suggestions/{id}/reject",
    tag = "operations-assistant",
    description = "Reject one pending or approved suggestion with a stated reason. Managers only. Requires permission operations_assistant:manage.",
    params(("id" = String, Path, description = "Suggestion id")),
    request_body = OperationsAssistantRejectRequest,
    responses((status = 200, description = "Rejected suggestion", body = Envelope<OperationsAssistantSuggestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reject_suggestion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(suggestion_id): Path<String>,
    Json(request): Json<OperationsAssistantRejectRequest>,
) -> Result<Json<Envelope<OperationsAssistantSuggestion>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:manage").await?;
    let suggestion =
        service::reject_suggestion(&state.pool, &caller, &suggestion_id, &request.reason).await?;
    Ok(Envelope::ok(OperationsAssistantSuggestion::from(
        suggestion,
    )))
}

/// `POST /api/v1/operations-assistant/suggestions/{id}/apply`.
#[utoipa::path(
    post,
    path = "/api/v1/operations-assistant/suggestions/{id}/apply",
    tag = "operations-assistant",
    description = "Record that one approved suggestion was carried out by hand in the owning module, with an optional note. This is a ledger stamp only; nothing in that module is changed here. Managers only. Requires permission operations_assistant:manage.",
    params(("id" = String, Path, description = "Suggestion id")),
    request_body = OperationsAssistantApplyRequest,
    responses((status = 200, description = "Applied suggestion", body = Envelope<OperationsAssistantSuggestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn apply_suggestion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(suggestion_id): Path<String>,
    Json(request): Json<OperationsAssistantApplyRequest>,
) -> Result<Json<Envelope<OperationsAssistantSuggestion>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:manage").await?;
    let suggestion =
        service::apply_suggestion(&state.pool, &caller, &suggestion_id, request.note).await?;
    Ok(Envelope::ok(OperationsAssistantSuggestion::from(
        suggestion,
    )))
}

// ---------------------------------------------------------------------
// Runs and summary
// ---------------------------------------------------------------------

/// `GET /api/v1/operations-assistant/runs`.
#[utoipa::path(
    get,
    path = "/api/v1/operations-assistant/runs",
    tag = "operations-assistant",
    description = "List generation runs, newest first. Requires permission operations_assistant:read.",
    params(OperationsAssistantPageQuery),
    responses((status = 200, description = "Run page", body = Envelope<Vec<OperationsAssistantRun>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_runs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<OperationsAssistantPageQuery>,
) -> Result<Json<Envelope<Vec<OperationsAssistantRun>>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (runs, total) =
        service::list_runs(&state.pool, &caller, per_page, (page - 1) * per_page).await?;
    Ok(Envelope::paged(
        runs.into_iter().map(OperationsAssistantRun::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/operations-assistant/runs`.
#[utoipa::path(
    post,
    path = "/api/v1/operations-assistant/runs",
    tag = "operations-assistant",
    description = "Run generation for every enabled rule of the center against its own data and record the run. Findings already covered by a pending or approved suggestion are skipped, never duplicated. Nothing in the source modules is changed and no external AI provider is called. Managers only. Requires permission operations_assistant:manage.",
    responses((status = 201, description = "Recorded run", body = Envelope<OperationsAssistantRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_run(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Envelope<OperationsAssistantRun>>), ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:manage").await?;
    let run = service::run_generation(&state.pool, &caller, None).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(OperationsAssistantRun::from(run)),
    ))
}

/// `GET /api/v1/operations-assistant/runs/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/operations-assistant/runs/{id}",
    tag = "operations-assistant",
    description = "Get one generation run; another center run answers OPERATIONS_ASSISTANT_RUN_NOT_FOUND. Requires permission operations_assistant:read.",
    params(("id" = String, Path, description = "Run id")),
    responses((status = 200, description = "Run", body = Envelope<OperationsAssistantRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
) -> Result<Json<Envelope<OperationsAssistantRun>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:read").await?;
    let run = service::get_run(&state.pool, &caller, &run_id).await?;
    Ok(Envelope::ok(OperationsAssistantRun::from(run)))
}

/// `GET /api/v1/operations-assistant/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/operations-assistant/summary",
    tag = "operations-assistant",
    description = "Ledger counts for the summary cards. Requires permission operations_assistant:read.",
    responses((status = 200, description = "Operations assistant summary", body = Envelope<OperationsAssistantSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn operations_assistant_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<OperationsAssistantSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "operations_assistant:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(OperationsAssistantSummary::from(summary)))
}
