//! HTTP handlers for operating cost management (phase 9,
//! feature 89, issue #54): the monthly cost ledger and
//! per-category budget thresholds of
//! observability-and-slo.md section 8.
//!
//! Staff record real provider invoice amounts (integer
//! VND, never estimates) per cost group and billing month;
//! the summary endpoint totals each group for one month and
//! flags groups approaching or over their budget, which is
//! the number the section 7 alert rule ("notification/AI
//! cost exceeds the period budget") judges. Categories are
//! the seven cost groups of section 8 plus `other`:
//! `infrastructure`, `observability`, `notification`,
//! `payment`, `video`, `ai`, `einvoice`, `other`.
//!
//! Boundary: this is a manual ledger. Nothing here calls a
//! provider billing API, reads an invoice, moves money or
//! stores provider credentials; `provider` is a human label
//! only and URL-shaped values are rejected. No default
//! budget exists: a category without a budget row has no
//! threshold, because budget figures are an owner decision.
//! Automatic collection from provider APIs and proactive
//! over-budget notifications are later slices.
//!
//! RBAC: operating costs are center finance.
//! `operating-costs:read`/`operating-costs:record` are
//! granted to `SUPER_ADMIN` and `ACADEMIC_MANAGER` only
//! (migration 0070; assumption pending the owner's word),
//! and every handler additionally requires one of those
//! matrix roles plus a center scope, so a custom role
//! holding the permission alone, a tenant role outside the
//! matrix and a platform-level account all reach nothing.
//! Every query is scoped to the caller's `center_id`, so no
//! figure can leak another center's ledger.

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Cost groups of observability-and-slo.md section 8, in
/// document order, plus `other` for anything unlisted.
const CATEGORIES: [&str; 8] = [
    "infrastructure",
    "observability",
    "notification",
    "payment",
    "video",
    "ai",
    "einvoice",
    "other",
];
/// Roles that read and record the center's operating costs.
/// `CLASS_COORDINATOR` and `TEACHER` are deliberately absent:
/// the ledger is center-wide finance.
const OPERATING_COST_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Largest single entry or monthly budget, integer VND;
/// matches the billing amount ceiling.
const MAX_AMOUNT_VND: i64 = 1_000_000_000_000;
/// Usage at or above this share of the budget is `warning`
/// even before the budget is exceeded. Assumption pending
/// the owner's word: section 7 names exceeding the budget,
/// not an early-warning share.
const WARNING_USAGE_BASIS_POINTS: i64 = 8_000;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Record one operating cost from a real provider invoice.
/// `periodMonth` is the billing month `YYYY-MM`;
/// `amountVnd` is integer VND >= 0 (a free-tier month may
/// legitimately record 0). `provider` is a human label only,
/// never a credential or URL.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordOperatingCostRequest {
    /// One of `infrastructure`, `observability`,
    /// `notification`, `payment`, `video`, `ai`,
    /// `einvoice`, `other`.
    pub category: String,
    /// Billing month, `YYYY-MM`.
    pub period_month: String,
    pub amount_vnd: i64,
    pub provider: Option<String>,
    pub note: Option<String>,
}

/// One recorded operating cost entry.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct OperatingCostEntry {
    pub id: String,
    pub category: String,
    /// Billing month, `YYYY-MM`.
    pub period_month: String,
    pub amount_vnd: i64,
    pub provider: Option<String>,
    pub note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListOperatingCostsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional billing-month filter, `YYYY-MM`.
    pub period_month: Option<String>,
    /// Optional cost-group filter.
    pub category: Option<String>,
}

/// Set (create or replace) the monthly budget ceiling of
/// one cost group. `budgetAmountVnd` 0 means no spend is
/// allowed that month; a group with no budget row has no
/// threshold at all.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetOperatingCostBudgetRequest {
    pub category: String,
    /// Billing month, `YYYY-MM`.
    pub period_month: String,
    pub budget_amount_vnd: i64,
}

/// One monthly budget ceiling.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct OperatingCostBudget {
    pub id: String,
    pub category: String,
    /// Billing month, `YYYY-MM`.
    pub period_month: String,
    pub budget_amount_vnd: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct OperatingCostSummaryQuery {
    /// Billing month to summarize, `YYYY-MM`.
    pub period_month: String,
}

/// One cost group's month total against its budget.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct OperatingCostCategorySummary {
    pub category: String,
    pub entry_count: i64,
    pub total_amount_vnd: i64,
    /// Monthly ceiling; null when no budget row exists for
    /// this group and month (no threshold).
    pub budget_amount_vnd: Option<i64>,
    /// Budget minus total (negative when over); null
    /// without a budget.
    pub remaining_amount_vnd: Option<i64>,
    /// Total as a share of the budget in basis points
    /// (10000 = 100%); null without a budget or when the
    /// budget is 0.
    pub usage_basis_points: Option<i64>,
    /// True when a budget exists and the total exceeds it.
    pub over_budget: bool,
    /// `ok`, `warning` (usage at or above 80% of budget) or
    /// `over_budget`.
    pub alert_level: String,
}

/// Monthly operating cost summary of the caller's center:
/// every cost group is present (zero-filled), so the
/// report shape never depends on which groups spent.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct OperatingCostSummary {
    /// Billing month summarized, `YYYY-MM`.
    pub period_month: String,
    pub categories: Vec<OperatingCostCategorySummary>,
    pub total_amount_vnd: i64,
    /// Sum of the budgets that exist; null when no group
    /// has a budget this month.
    pub total_budget_amount_vnd: Option<i64>,
    /// True when any group exceeds its budget.
    pub any_over_budget: bool,
    pub generated_at: String,
}

// ---------------------------------------------------------------------
// Validation (pure, unit-tested without a database)
// ---------------------------------------------------------------------

fn validate_category(raw: &str) -> Result<String, ApiError> {
    let category = raw.trim();
    if CATEGORIES.contains(&category) {
        Ok(category.to_string())
    } else {
        Err(ApiError::validation(
            "category must be one of infrastructure, observability, notification, \
             payment, video, ai, einvoice, other.",
        ))
    }
}

/// Strict `YYYY-MM` with a real month and a plausible year,
/// so a typo cannot park costs in a month no report reads.
fn validate_period_month(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    let bytes = value.as_bytes();
    let shape_ok = bytes.len() == 7
        && bytes[4] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..].iter().all(u8::is_ascii_digit);
    if !shape_ok {
        return Err(ApiError::validation(
            "periodMonth must be a billing month in YYYY-MM format.",
        ));
    }
    let year: i64 = value[..4].parse().unwrap_or(0);
    let month: i64 = value[5..].parse().unwrap_or(0);
    if !(2000..=2100).contains(&year) || !(1..=12).contains(&month) {
        return Err(ApiError::validation(
            "periodMonth must be a billing month in YYYY-MM format.",
        ));
    }
    Ok(value.to_string())
}

fn validate_amount(message: &'static str, amount_vnd: i64) -> Result<i64, ApiError> {
    if (0..=MAX_AMOUNT_VND).contains(&amount_vnd) {
        Ok(amount_vnd)
    } else {
        Err(ApiError::validation(message))
    }
}

/// Optional free text: trimmed, empty becomes absent, over
/// the column limit is a validation error rather than a
/// silent truncation.
fn validate_optional_text(
    message: &'static str,
    raw: Option<String>,
    max_chars: usize,
) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.trim().to_string();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > max_chars {
        return Err(ApiError::validation(message));
    }
    Ok(Some(value))
}

/// The provider label must stay a label: URL-shaped values
/// are rejected so credentials or signed URLs can never be
/// parked in the ledger (same rule as the backup registry).
fn validate_provider(raw: Option<String>) -> Result<Option<String>, ApiError> {
    let provider = validate_optional_text("provider must be at most 120 characters.", raw, 120)?;
    if let Some(value) = &provider {
        let lowered = value.to_ascii_lowercase();
        if lowered.contains("://") || lowered.starts_with("www.") {
            return Err(ApiError::validation(
                "provider must be a human label, not a URL.",
            ));
        }
    }
    Ok(provider)
}

struct ValidatedEntry {
    category: String,
    period_month: String,
    amount_vnd: i64,
    provider: Option<String>,
    note: Option<String>,
}

fn validate_entry(request: RecordOperatingCostRequest) -> Result<ValidatedEntry, ApiError> {
    Ok(ValidatedEntry {
        category: validate_category(&request.category)?,
        period_month: validate_period_month(&request.period_month)?,
        amount_vnd: validate_amount(
            "amountVnd must be an integer VND amount between 0 and 1000000000000.",
            request.amount_vnd,
        )?,
        provider: validate_provider(request.provider)?,
        note: validate_optional_text("note must be at most 1000 characters.", request.note, 1000)?,
    })
}

struct ValidatedBudget {
    category: String,
    period_month: String,
    budget_amount_vnd: i64,
}

fn validate_budget(request: &SetOperatingCostBudgetRequest) -> Result<ValidatedBudget, ApiError> {
    Ok(ValidatedBudget {
        category: validate_category(&request.category)?,
        period_month: validate_period_month(&request.period_month)?,
        budget_amount_vnd: validate_amount(
            "budgetAmountVnd must be an integer VND amount between 0 and 1000000000000.",
            request.budget_amount_vnd,
        )?,
    })
}

/// Derives one group's alert state from its total and
/// budget. No budget means no threshold (`ok`); a zero
/// budget is exceeded by any positive spend; usage is
/// basis points of the budget, capped arithmetic so a huge
/// total cannot overflow.
fn category_summary(
    category: &str,
    entry_count: i64,
    total_amount_vnd: i64,
    budget_amount_vnd: Option<i64>,
) -> OperatingCostCategorySummary {
    let over_budget = budget_amount_vnd.is_some_and(|budget| total_amount_vnd > budget);
    let usage_basis_points = match budget_amount_vnd {
        Some(budget) if budget > 0 => Some(
            total_amount_vnd
                .saturating_mul(10_000)
                .checked_div(budget)
                .unwrap_or(i64::MAX),
        ),
        _ => None,
    };
    let alert_level = if over_budget {
        "over_budget"
    } else if usage_basis_points.is_some_and(|usage| usage >= WARNING_USAGE_BASIS_POINTS) {
        "warning"
    } else {
        "ok"
    };
    OperatingCostCategorySummary {
        category: category.to_string(),
        entry_count,
        total_amount_vnd,
        budget_amount_vnd,
        remaining_amount_vnd: budget_amount_vnd.map(|budget| budget - total_amount_vnd),
        usage_basis_points,
        over_budget,
        alert_level: alert_level.to_string(),
    }
}

/// Builds the full month summary from per-group totals and
/// budgets. Every group of section 8 is present in document
/// order, zero-filled when it recorded nothing.
fn summarize(
    period_month: &str,
    totals: &[(String, i64, i64)],
    budgets: &[(String, i64)],
    generated_at: String,
) -> OperatingCostSummary {
    let categories: Vec<OperatingCostCategorySummary> = CATEGORIES
        .iter()
        .map(|category| {
            let (entry_count, total) = totals
                .iter()
                .find(|(name, _, _)| name == category)
                .map_or((0, 0), |(_, count, total)| (*count, *total));
            let budget = budgets
                .iter()
                .find(|(name, _)| name == category)
                .map(|(_, amount)| *amount);
            category_summary(category, entry_count, total, budget)
        })
        .collect();
    OperatingCostSummary {
        period_month: period_month.to_string(),
        total_amount_vnd: categories.iter().map(|row| row.total_amount_vnd).sum(),
        total_budget_amount_vnd: if budgets.is_empty() {
            None
        } else {
            Some(budgets.iter().map(|(_, amount)| *amount).sum())
        },
        any_over_budget: categories.iter().any(|row| row.over_budget),
        categories,
        generated_at,
    }
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn require_center(caller: &Authorized) -> Result<String, ApiError> {
    caller
        .center_id()
        .map(str::to_string)
        .ok_or_else(permission_denied)
}

/// Permission plus matrix role plus center scope, the same
/// precedence as the analytics reads: the permission alone
/// (custom role) reaches nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<(Authorized, String), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = sqlx::query_scalar::<_, String>(
        "SELECT r.code FROM user_roles ur \
         JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1::uuid",
    )
    .bind(caller.user_id())
    .fetch_all(&state.pool)
    .await?;
    if !roles
        .iter()
        .any(|role| OPERATING_COST_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok((caller, center_id))
}

/// Audit row inside the caller's transaction, so a ledger
/// record and its audit entry commit or roll back together.
async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    action: &str,
    entity: &str,
    entity_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

type EntryRow = (
    String,
    String,
    String,
    i64,
    Option<String>,
    Option<String>,
    String,
    String,
);

const ENTRY_SELECT: &str = "SELECT id::text, category, period_month, \
    amount_vnd, provider, note, created_at::text, updated_at::text \
    FROM operating_cost_entries";

fn to_entry(row: EntryRow) -> OperatingCostEntry {
    OperatingCostEntry {
        id: row.0,
        category: row.1,
        period_month: row.2,
        amount_vnd: row.3,
        provider: row.4,
        note: row.5,
        created_at: row.6,
        updated_at: row.7,
    }
}

type BudgetRow = (String, String, String, i64, String, String);

const BUDGET_SELECT: &str = "SELECT id::text, category, period_month, \
    budget_amount_vnd, created_at::text, updated_at::text \
    FROM operating_cost_budgets";

fn to_budget(row: BudgetRow) -> OperatingCostBudget {
    OperatingCostBudget {
        id: row.0,
        category: row.1,
        period_month: row.2,
        budget_amount_vnd: row.3,
        created_at: row.4,
        updated_at: row.5,
    }
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/admin/analytics/operating-costs` — records
/// one operating cost from a real provider invoice.
#[utoipa::path(
    post,
    path = "/api/v1/admin/analytics/operating-costs",
    tag = "analytics",
    description = "Record one operating cost entry of the caller's center (feature 89, observability-and-slo.md section 8): category one of infrastructure/observability/notification/payment/video/ai/einvoice/other, periodMonth billing month YYYY-MM, amountVnd integer VND 0..=1000000000000 from the real provider invoice (never an estimate), optional provider label (URLs rejected) and note. Manual ledger only: no provider billing API is called and no money moves. Requires permission operating-costs:record (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = RecordOperatingCostRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded operating cost entry", body = Envelope<OperatingCostEntry>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn record_operating_cost(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RecordOperatingCostRequest>,
) -> Result<(StatusCode, Json<Envelope<OperatingCostEntry>>), ApiError> {
    let (caller, center_id) = authorize(&state, &headers, "operating-costs:record").await?;
    let entry = validate_entry(request)?;

    let mut tx = state.pool.begin().await?;
    let entry_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO operating_cost_entries \
             (center_id, category, period_month, amount_vnd, \
              provider, note, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&entry.category)
    .bind(&entry.period_month)
    .bind(entry.amount_vnd)
    .bind(entry.provider.as_deref())
    .bind(entry.note.as_deref())
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "analytics.operating_cost_recorded",
        "operating_cost_entry",
        &entry_id,
    )
    .await?;
    tx.commit().await?;

    let row = sqlx::query_as::<_, EntryRow>(sqlx::AssertSqlSafe(format!(
        "{ENTRY_SELECT} WHERE id = $1::uuid AND center_id = $2::uuid \
         AND deleted_at IS NULL"
    )))
    .bind(&entry_id)
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(to_entry(row))))
}

/// `GET /api/v1/admin/analytics/operating-costs` — ledger
/// list of the caller's center, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/admin/analytics/operating-costs",
    tag = "analytics",
    description = "List operating cost entries of the caller's center only, newest first, paginated (page/perPage, default 20, max 100), optionally filtered by periodMonth (YYYY-MM) and category. Requires permission operating-costs:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(ListOperatingCostsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of operating cost entries with meta", body = Envelope<Vec<OperatingCostEntry>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_operating_costs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListOperatingCostsQuery>,
) -> Result<Json<Envelope<Vec<OperatingCostEntry>>>, ApiError> {
    let (_, center_id) = authorize(&state, &headers, "operating-costs:read").await?;
    let period_month = query
        .period_month
        .as_deref()
        .map(validate_period_month)
        .transpose()?;
    let category = query
        .category
        .as_deref()
        .map(validate_category)
        .transpose()?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM operating_cost_entries \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR period_month = $2) \
           AND ($3::text IS NULL OR category = $3)",
    )
    .bind(&center_id)
    .bind(period_month.as_deref())
    .bind(category.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query_as::<_, EntryRow>(sqlx::AssertSqlSafe(format!(
        "{ENTRY_SELECT} WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR period_month = $2) \
           AND ($3::text IS NULL OR category = $3) \
         ORDER BY period_month DESC, created_at DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(period_month.as_deref())
    .bind(category.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.into_iter().map(to_entry).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `PUT /api/v1/admin/analytics/operating-costs/budgets` —
/// creates or replaces one group's monthly budget ceiling.
#[utoipa::path(
    put,
    path = "/api/v1/admin/analytics/operating-costs/budgets",
    tag = "analytics",
    description = "Set the monthly budget ceiling of one operating cost group of the caller's center (feature 89): category, periodMonth YYYY-MM and budgetAmountVnd integer VND 0..=1000000000000 (0 allows no spend that month). Creates the budget or replaces the existing one for the same group and month; a group with no budget row has no threshold and no default budget is seeded. Requires permission operating-costs:record (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = SetOperatingCostBudgetRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The budget after the upsert", body = Envelope<OperatingCostBudget>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn set_operating_cost_budget(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetOperatingCostBudgetRequest>,
) -> Result<Json<Envelope<OperatingCostBudget>>, ApiError> {
    let (caller, center_id) = authorize(&state, &headers, "operating-costs:record").await?;
    let budget = validate_budget(&request)?;

    let mut tx = state.pool.begin().await?;
    let budget_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO operating_cost_budgets \
             (center_id, category, period_month, budget_amount_vnd, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5::uuid, $5::uuid) \
         ON CONFLICT (center_id, category, period_month) \
             WHERE deleted_at IS NULL \
         DO UPDATE SET budget_amount_vnd = EXCLUDED.budget_amount_vnd, \
             updated_at = now(), updated_by = EXCLUDED.updated_by \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&budget.category)
    .bind(&budget.period_month)
    .bind(budget.budget_amount_vnd)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "analytics.operating_cost_budget_set",
        "operating_cost_budget",
        &budget_id,
    )
    .await?;
    tx.commit().await?;

    let row = sqlx::query_as::<_, BudgetRow>(sqlx::AssertSqlSafe(format!(
        "{BUDGET_SELECT} WHERE id = $1::uuid AND center_id = $2::uuid \
         AND deleted_at IS NULL"
    )))
    .bind(&budget_id)
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    Ok(Envelope::ok(to_budget(row)))
}

/// `GET /api/v1/admin/analytics/operating-costs/summary` —
/// one month's totals per cost group against budgets.
#[utoipa::path(
    get,
    path = "/api/v1/admin/analytics/operating-costs/summary",
    tag = "analytics",
    description = "Monthly operating cost summary of the caller's center only for periodMonth YYYY-MM (feature 89): every cost group of observability-and-slo.md section 8 is present zero-filled with entry count, total integer VND, budget (null when no budget row exists), remaining amount, usage in basis points (null without a budget or with a zero budget), overBudget flag and alertLevel ok/warning (usage at or above 80% of budget)/over_budget, plus month totals and anyOverBudget. Requires permission operating-costs:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(OperatingCostSummaryQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Monthly operating cost summary", body = Envelope<OperatingCostSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn operating_cost_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<OperatingCostSummaryQuery>,
) -> Result<Json<Envelope<OperatingCostSummary>>, ApiError> {
    let (_, center_id) = authorize(&state, &headers, "operating-costs:read").await?;
    let period_month = validate_period_month(&query.period_month)?;

    let totals = sqlx::query_as::<_, (String, i64, i64)>(
        "SELECT category, count(*), COALESCE(sum(amount_vnd), 0)::bigint \
         FROM operating_cost_entries \
         WHERE center_id = $1::uuid AND period_month = $2 \
           AND deleted_at IS NULL \
         GROUP BY category",
    )
    .bind(&center_id)
    .bind(&period_month)
    .fetch_all(&state.pool)
    .await?;
    let budgets = sqlx::query_as::<_, (String, i64)>(
        "SELECT category, budget_amount_vnd \
         FROM operating_cost_budgets \
         WHERE center_id = $1::uuid AND period_month = $2 \
           AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .bind(&period_month)
    .fetch_all(&state.pool)
    .await?;
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(summarize(
        &period_month,
        &totals,
        &budgets,
        generated_at,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry_request() -> RecordOperatingCostRequest {
        RecordOperatingCostRequest {
            category: "notification".to_string(),
            period_month: "2026-12".to_string(),
            amount_vnd: 1_500_000,
            provider: Some("SMS vendor".to_string()),
            note: None,
        }
    }

    #[test]
    fn entry_validation_accepts_documented_categories_and_zero_amount() {
        for category in CATEGORIES {
            let mut request = entry_request();
            request.category = category.to_string();
            assert!(validate_entry(request).is_ok(), "{category}");
        }
        let mut zero = entry_request();
        zero.amount_vnd = 0;
        assert!(validate_entry(zero).is_ok());
    }

    #[test]
    fn entry_validation_rejects_bad_category_period_and_amount() {
        let mut bad_category = entry_request();
        bad_category.category = "sms_zalo".to_string();
        assert!(validate_entry(bad_category).is_err());

        for period in [
            "2026-13", "2026-00", "2026-1", "26-12", "2026/12", "1999-12",
        ] {
            let mut request = entry_request();
            request.period_month = period.to_string();
            assert!(validate_entry(request).is_err(), "{period}");
        }

        let mut negative = entry_request();
        negative.amount_vnd = -1;
        assert!(validate_entry(negative).is_err());

        let mut too_large = entry_request();
        too_large.amount_vnd = MAX_AMOUNT_VND + 1;
        assert!(validate_entry(too_large).is_err());
    }

    #[test]
    fn provider_must_be_a_label_not_a_url() {
        let mut url = entry_request();
        url.provider = Some("https://billing.example.com".to_string());
        assert!(validate_entry(url).is_err());

        let mut blank = entry_request();
        blank.provider = Some("   ".to_string());
        let validated = validate_entry(blank).expect("blank provider is absent");
        assert_eq!(validated.provider, None);
    }

    #[test]
    fn budget_validation_shares_category_period_and_amount_rules() {
        let valid = SetOperatingCostBudgetRequest {
            category: "ai".to_string(),
            period_month: "2027-01".to_string(),
            budget_amount_vnd: 0,
        };
        assert!(validate_budget(&valid).is_ok());

        let negative = SetOperatingCostBudgetRequest {
            category: "ai".to_string(),
            period_month: "2027-01".to_string(),
            budget_amount_vnd: -100,
        };
        assert!(validate_budget(&negative).is_err());
    }

    #[test]
    fn summary_zero_fills_groups_and_totals_the_month() {
        let totals = vec![
            ("infrastructure".to_string(), 2, 3_000_000),
            ("ai".to_string(), 1, 500_000),
        ];
        let budgets = vec![("ai".to_string(), 400_000)];
        let summary = summarize("2026-12", &totals, &budgets, "now".to_string());

        assert_eq!(summary.categories.len(), CATEGORIES.len());
        assert_eq!(summary.total_amount_vnd, 3_500_000);
        assert_eq!(summary.total_budget_amount_vnd, Some(400_000));
        assert!(summary.any_over_budget);

        let infrastructure = &summary.categories[0];
        assert_eq!(infrastructure.category, "infrastructure");
        assert_eq!(infrastructure.entry_count, 2);
        assert_eq!(infrastructure.budget_amount_vnd, None);
        assert_eq!(infrastructure.usage_basis_points, None);
        assert_eq!(infrastructure.alert_level, "ok");

        let video = summary
            .categories
            .iter()
            .find(|row| row.category == "video")
            .expect("video group present");
        assert_eq!(video.total_amount_vnd, 0);
        assert_eq!(video.entry_count, 0);
    }

    #[test]
    fn alert_levels_follow_budget_usage() {
        // No budget: never an alert, however large the spend.
        let no_budget = category_summary("ai", 1, 9_000_000, None);
        assert!(!no_budget.over_budget);
        assert_eq!(no_budget.alert_level, "ok");

        // Below 80%: ok. At 80%: warning. Over 100%: over.
        let ok = category_summary("ai", 1, 799_999, Some(1_000_000));
        assert_eq!(ok.alert_level, "ok");
        let warning = category_summary("ai", 1, 800_000, Some(1_000_000));
        assert_eq!(warning.usage_basis_points, Some(8_000));
        assert_eq!(warning.alert_level, "warning");
        assert!(!warning.over_budget);
        let over = category_summary("ai", 1, 1_000_001, Some(1_000_000));
        assert!(over.over_budget);
        assert_eq!(over.alert_level, "over_budget");
        assert_eq!(over.remaining_amount_vnd, Some(-1));

        // Exactly at budget is warning, not over.
        let at_budget = category_summary("ai", 1, 1_000_000, Some(1_000_000));
        assert!(!at_budget.over_budget);
        assert_eq!(at_budget.alert_level, "warning");

        // A zero budget allows no spend and has no usage ratio.
        let zero_budget = category_summary("ai", 1, 1, Some(0));
        assert!(zero_budget.over_budget);
        assert_eq!(zero_budget.usage_basis_points, None);
        let zero_spend = category_summary("ai", 0, 0, Some(0));
        assert!(!zero_spend.over_budget);
        assert_eq!(zero_spend.alert_level, "ok");
    }

    #[test]
    fn summary_without_any_budget_reports_null_total_budget() {
        let summary = summarize("2026-12", &[], &[], "now".to_string());
        assert_eq!(summary.total_amount_vnd, 0);
        assert_eq!(summary.total_budget_amount_vnd, None);
        assert!(!summary.any_over_budget);
    }
}
