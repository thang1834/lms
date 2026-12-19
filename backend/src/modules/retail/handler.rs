//! HTTP handlers for retail sales and inventory
//! (phase 8, feature 59, issue #38): managers keep a
//! per-center catalog of books, uniforms and supplies,
//! record stock receipts/adjustments in an append-only
//! ledger, and sell at the counter with stock deducted
//! atomically in the same transaction. Cancelling a
//! completed sale restores its stock exactly once. The
//! summary rolls the catalog, stock value, low-stock
//! items and completed sales up for the whole center.
//!
//! Boundary: backend only, no web UI in this slice. A
//! sale records no payment -- it creates no course
//! order, invoice, receipt or `VietQR` payload and
//! collects no money; payment stays in the billing
//! module. No supplier, purchase order, barcode,
//! discount, tax or multi-warehouse support yet.
//!
//! Assumptions pending the owner's word: the four item
//! categories, one live SKU per center
//! (case-insensitive, stored upper-cased), low stock
//! meaning stock at or below the reorder threshold, a
//! sale naming an optional STUDENT of the center or a
//! free-text walk-in buyer name, duplicate sale lines
//! merged per item, receipts/adjustments allowed on
//! inactive items while sales are not, stock value
//! counting every live item, and the role grants below.
//!
//! RBAC: `retail:read` and `retail:manage` go to
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR` (the front desk sells and
//! restocks), because prices, stock and sales totals
//! are front-desk/finance data. Every handler
//! additionally requires a matrix role plus a center
//! scope, so a custom role holding a permission alone
//! and a platform-level account reach nothing. An item
//! or sale outside the caller's center answers
//! `RETAIL_ITEM_NOT_FOUND` / `RETAIL_SALE_NOT_FOUND`,
//! never leaking existence. Audit metadata carries
//! ids, category, quantities and totals only -- never
//! item names, buyer names or notes.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that read the catalog, ledger and sales.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that manage items/stock and record/cancel sales.
const MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Item categories in display order.
const CATEGORIES: [&str; 4] = ["book", "uniform", "supply", "other"];
/// Manual stock movement kinds (sale/cancellation rows
/// are written by the sale flow, never by hand).
const MANUAL_MOVEMENT_KINDS: [&str; 2] = ["receipt", "adjustment"];
/// Sale lifecycle states.
const SALE_STATUSES: [&str; 2] = ["completed", "cancelled"];
/// Whole-VND unit price ceiling (100 billion VND).
const MAX_UNIT_PRICE_VND: i64 = 100_000_000_000;
/// Stock on hand ceiling per item.
const MAX_STOCK_QUANTITY: i64 = 10_000_000;
/// One manual movement / initial stock ceiling.
const MAX_MOVEMENT_QUANTITY: i64 = 1_000_000;
/// Quantity ceiling per merged sale line.
const MAX_LINE_QUANTITY: i64 = 100_000;
/// Sale line ceiling per request (before merging).
const MAX_SALE_LINES: usize = 50;
/// Low-stock items embedded in the summary.
const SUMMARY_LOW_STOCK_LIMIT: i64 = 20;

/// Low stock: at or below the reorder threshold, so a
/// threshold of 0 flags only an empty shelf.
fn is_low_stock(stock_quantity: i64, reorder_threshold: i64) -> bool {
    stock_quantity <= reorder_threshold
}

/// Stock after a signed delta, `None` when it would go
/// below zero or past the ceiling.
fn apply_stock_delta(current: i64, delta: i64) -> Option<i64> {
    let next = current.checked_add(delta)?;
    (0..=MAX_STOCK_QUANTITY).contains(&next).then_some(next)
}

/// A sale can be cancelled only while completed;
/// cancelling restores stock exactly once.
fn can_cancel_sale(status: &str) -> bool {
    status == "completed"
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create one retail item; initial stock above zero is
/// recorded as a receipt movement.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateRetailItemRequest {
    /// Stock keeping unit, 1-64 characters of letters,
    /// digits, `-`, `_` or `.`; stored upper-cased, one
    /// live SKU per center.
    pub sku: String,
    /// Display name, 1-200 characters.
    pub name: String,
    /// `book`, `uniform`, `supply` or `other`; defaults
    /// to `other`.
    pub category: Option<String>,
    /// Whole VND, 0-100000000000; defaults to 0.
    pub unit_price_vnd: Option<i64>,
    /// Initial stock on hand, 0-1000000; defaults to 0.
    pub stock_quantity: Option<i64>,
    /// Low-stock threshold, 0-1000000; defaults to 0.
    pub reorder_threshold: Option<i64>,
    /// Sellable flag; defaults to true.
    pub active: Option<bool>,
    /// Optional manager note, 1-2000 characters.
    pub note: Option<String>,
}

/// Replace one retail item. Stock is not editable here:
/// it changes only through movements and sales.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRetailItemRequest {
    pub sku: String,
    pub name: String,
    /// Defaults to `other` when omitted.
    pub category: Option<String>,
    /// Whole VND; defaults to 0 when omitted.
    pub unit_price_vnd: Option<i64>,
    /// Defaults to 0 when omitted.
    pub reorder_threshold: Option<i64>,
    /// Defaults to true when omitted.
    pub active: Option<bool>,
    pub note: Option<String>,
}

/// One retail item.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RetailItem {
    pub id: String,
    pub sku: String,
    pub name: String,
    pub category: String,
    pub unit_price_vnd: i64,
    pub stock_quantity: i64,
    pub reorder_threshold: i64,
    /// Stock at or below the reorder threshold.
    pub low_stock: bool,
    pub active: bool,
    pub note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListRetailItemsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional category filter from the closed list.
    pub category: Option<String>,
    /// Optional active-flag filter.
    pub active: Option<bool>,
    /// Only items at or below their reorder threshold.
    pub low_stock: Option<bool>,
    /// Free-text search over SKU and name.
    pub q: Option<String>,
}

/// Record one manual stock movement.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateRetailStockMovementRequest {
    /// `receipt` (stock in, delta positive) or
    /// `adjustment` (signed correction, never zero).
    pub kind: String,
    /// Signed quantity change, non-zero, absolute value
    /// at most 1000000; a receipt must be positive.
    pub delta: i64,
    /// Mandatory reason, 1-500 characters.
    pub reason: String,
}

/// One stock ledger row.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RetailStockMovement {
    pub id: String,
    pub item_id: String,
    /// Set for `sale`/`cancellation` rows only.
    pub sale_id: Option<String>,
    /// `receipt`, `adjustment`, `sale` or `cancellation`.
    pub kind: String,
    pub delta: i64,
    pub quantity_after: i64,
    pub reason: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListRetailQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional sale-status filter (`completed` or
    /// `cancelled`); ignored by the movement list.
    pub status: Option<String>,
    /// Optional student filter for the sale list.
    pub student_id: Option<String>,
}

/// One requested sale line.
#[derive(Deserialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RetailSaleLineRequest {
    pub item_id: String,
    /// Quantity, 1-100000; duplicate items merge.
    pub quantity: i64,
}

/// Record one counter sale. The total is computed
/// server-side from current item prices.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateRetailSaleRequest {
    /// Optional STUDENT of the center buying the items.
    pub student_user_id: Option<String>,
    /// Optional walk-in buyer name, 1-200 characters.
    pub buyer_name: Option<String>,
    /// 1-50 lines; duplicate items merge into one line.
    pub lines: Vec<RetailSaleLineRequest>,
    /// Optional note, 1-2000 characters.
    pub note: Option<String>,
}

/// Cancel one completed sale, restoring its stock.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CancelRetailSaleRequest {
    /// Optional cancellation reason, 1-500 characters.
    pub reason: Option<String>,
}

/// One sold line, with price/name snapshots.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RetailSaleLine {
    pub id: String,
    pub item_id: String,
    pub sku: String,
    pub name: String,
    pub unit_price_vnd: i64,
    pub quantity: i64,
    pub line_total_vnd: i64,
}

/// One retail sale with its lines.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RetailSale {
    pub id: String,
    pub student_user_id: Option<String>,
    pub student_name: Option<String>,
    pub buyer_name: Option<String>,
    /// `completed` or `cancelled`.
    pub status: String,
    /// Server-computed total, whole VND.
    pub total_vnd: i64,
    pub total_quantity: i64,
    pub lines: Vec<RetailSaleLine>,
    pub note: Option<String>,
    pub cancelled_at: Option<String>,
    pub cancelled_by: Option<String>,
    pub cancel_reason: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Per-category catalog/stock roll-up.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RetailCategorySummary {
    pub category: String,
    pub item_count: i64,
    pub stock_quantity: i64,
    pub stock_value_vnd: i64,
}

/// Whole-center retail and inventory roll-up.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RetailSummary {
    pub total_items: i64,
    pub active_item_count: i64,
    pub inactive_item_count: i64,
    pub total_stock_quantity: i64,
    /// Stock on hand valued at current unit prices,
    /// whole VND, counting every live item.
    pub stock_value_vnd: i64,
    pub low_stock_count: i64,
    /// Lowest-stock items first, at most 20.
    pub low_stock_items: Vec<RetailItem>,
    /// Zero-filled counts for all four categories.
    pub by_category: Vec<RetailCategorySummary>,
    pub completed_sale_count: i64,
    pub cancelled_sale_count: i64,
    /// Completed sales only, whole VND.
    pub sales_total_vnd: i64,
    /// Units sold on completed sales.
    pub sold_quantity: i64,
    pub generated_at: String,
}

// ---------------------------------------------------------------------
// Validation (pure, unit-tested without a database)
// ---------------------------------------------------------------------

fn validate_choice(
    message: &'static str,
    raw: Option<String>,
    allowed: &[&str],
    default: &str,
) -> Result<String, ApiError> {
    let Some(value) = raw else {
        return Ok(default.to_string());
    };
    let value = value.trim();
    if allowed.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

fn validate_optional_choice(
    message: &'static str,
    raw: Option<String>,
    allowed: &[&str],
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => Ok(Some(validate_choice(message, Some(value), allowed, "")?)),
    }
}

fn validate_required_text(
    message: &'static str,
    raw: &str,
    max_chars: usize,
) -> Result<String, ApiError> {
    let value = raw.trim();
    if value.is_empty() || value.chars().count() > max_chars {
        return Err(ApiError::validation(message));
    }
    Ok(value.to_string())
}

fn validate_optional_text(
    message: &'static str,
    raw: Option<String>,
    max_chars: usize,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => Ok(Some(validate_required_text(message, &value, max_chars)?)),
    }
}

fn validate_uuid(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

/// SKUs are stored upper-cased so `book-01` and
/// `BOOK-01` are the same shelf label.
fn validate_sku(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim().to_uppercase();
    let valid = (1..=64).contains(&value.chars().count())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if valid {
        Ok(value)
    } else {
        Err(ApiError::validation(
            "sku must be 1-64 characters of letters, digits, '-', '_' or '.'.",
        ))
    }
}

fn validate_bounded(
    message: &'static str,
    raw: Option<i64>,
    default: i64,
    max: i64,
) -> Result<i64, ApiError> {
    let value = raw.unwrap_or(default);
    if (0..=max).contains(&value) {
        Ok(value)
    } else {
        Err(ApiError::validation(message))
    }
}

struct ValidatedItem {
    sku: String,
    name: String,
    category: String,
    unit_price_vnd: i64,
    reorder_threshold: i64,
    active: bool,
    note: Option<String>,
}

fn validate_item_fields(
    sku: &str,
    name: &str,
    category: Option<String>,
    unit_price_vnd: Option<i64>,
    reorder_threshold: Option<i64>,
    active: Option<bool>,
    note: Option<String>,
) -> Result<ValidatedItem, ApiError> {
    Ok(ValidatedItem {
        sku: validate_sku(sku)?,
        name: validate_required_text("name must be 1-200 characters.", name, 200)?,
        category: validate_choice(
            "category must be book, uniform, supply or other.",
            category,
            &CATEGORIES,
            "other",
        )?,
        unit_price_vnd: validate_bounded(
            "unitPriceVnd must be between 0 and 100000000000.",
            unit_price_vnd,
            0,
            MAX_UNIT_PRICE_VND,
        )?,
        reorder_threshold: validate_bounded(
            "reorderThreshold must be between 0 and 1000000.",
            reorder_threshold,
            0,
            MAX_MOVEMENT_QUANTITY,
        )?,
        active: active.unwrap_or(true),
        note: validate_optional_text("note must be 1-2000 characters.", note, 2000)?,
    })
}

struct ValidatedMovement {
    kind: String,
    delta: i64,
    reason: String,
}

fn validate_movement(
    request: CreateRetailStockMovementRequest,
) -> Result<ValidatedMovement, ApiError> {
    let kind = validate_choice(
        "kind must be receipt or adjustment.",
        Some(request.kind),
        &MANUAL_MOVEMENT_KINDS,
        "receipt",
    )?;
    if request.delta == 0 || request.delta.abs() > MAX_MOVEMENT_QUANTITY {
        return Err(ApiError::validation(
            "delta must be non-zero with absolute value at most 1000000.",
        ));
    }
    if kind == "receipt" && request.delta < 0 {
        return Err(ApiError::validation(
            "a receipt delta must be positive; use adjustment for a correction.",
        ));
    }
    Ok(ValidatedMovement {
        kind,
        delta: request.delta,
        reason: validate_required_text("reason must be 1-500 characters.", &request.reason, 500)?,
    })
}

/// Merges duplicate items into one line each and sorts
/// by item id, which is also the row-lock order that
/// keeps concurrent sales deadlock-free.
fn merge_sale_lines(lines: Vec<RetailSaleLineRequest>) -> Result<Vec<(String, i64)>, ApiError> {
    if lines.is_empty() || lines.len() > MAX_SALE_LINES {
        return Err(ApiError::validation(
            "lines must contain between 1 and 50 entries.",
        ));
    }
    let mut merged: HashMap<String, i64> = HashMap::new();
    for line in lines {
        let item_id = validate_uuid("each line itemId must be a UUID.", &line.item_id)?;
        if !(1..=MAX_LINE_QUANTITY).contains(&line.quantity) {
            return Err(ApiError::validation(
                "each line quantity must be between 1 and 100000.",
            ));
        }
        let total = merged.entry(item_id).or_insert(0);
        *total = total.checked_add(line.quantity).ok_or_else(|| {
            ApiError::validation("each line quantity must be between 1 and 100000.")
        })?;
        if *total > MAX_LINE_QUANTITY {
            return Err(ApiError::validation(
                "each line quantity must be between 1 and 100000.",
            ));
        }
    }
    let mut merged: Vec<(String, i64)> = merged.into_iter().collect();
    merged.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(merged)
}

/// Server-side sale total from `(unit_price, quantity)`
/// pairs, checked so an overflowing total is a
/// validation error, never a wrapped number.
fn sale_total_vnd(lines: &[(i64, i64)]) -> Result<i64, ApiError> {
    let mut total = 0_i64;
    for (unit_price, quantity) in lines {
        let line_total = unit_price
            .checked_mul(*quantity)
            .ok_or_else(|| ApiError::validation("the sale total exceeds the supported amount."))?;
        total = total
            .checked_add(line_total)
            .ok_or_else(|| ApiError::validation("the sale total exceeds the supported amount."))?;
    }
    Ok(total)
}

/// Zero-fills the category roll-up so the summary
/// renders the same shape whether or not a category
/// has items yet.
fn zero_fill_categories(rows: &[(String, i64, i64, i64)]) -> Vec<RetailCategorySummary> {
    CATEGORIES
        .iter()
        .map(|category| {
            let row = rows.iter().find(|(name, ..)| name == category);
            RetailCategorySummary {
                category: (*category).to_string(),
                item_count: row.map_or(0, |(_, count, _, _)| *count),
                stock_quantity: row.map_or(0, |(_, _, stock, _)| *stock),
                stock_value_vnd: row.map_or(0, |(_, _, _, value)| *value),
            }
        })
        .collect()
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

fn item_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "RETAIL_ITEM_NOT_FOUND",
        "Retail item not found.",
    )
}

fn sale_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "RETAIL_SALE_NOT_FOUND",
        "Retail sale not found.",
    )
}

fn sku_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "RETAIL_SKU_EXISTS",
        "A live item with this SKU already exists in this center.",
    )
}

fn item_inactive() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "RETAIL_ITEM_INACTIVE",
        "This item is inactive and cannot be sold.",
    )
}

fn insufficient_stock() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "RETAIL_INSUFFICIENT_STOCK",
        "There is not enough stock on hand for this sale.",
    )
}

fn stock_negative() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "RETAIL_STOCK_NEGATIVE",
        "This movement would take stock below zero or past the ceiling.",
    )
}

fn sale_invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "RETAIL_SALE_INVALID_TRANSITION",
        "Only a completed sale can be cancelled.",
    )
}

fn student_not_found() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "RETAIL_STUDENT_NOT_FOUND",
        "The named student was not found in this center.",
    )
}

/// Maps a live unique-index race to the same 409 the
/// pre-check returns.
fn map_unique_error(error: sqlx::Error, conflict: fn() -> ApiError) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => conflict(),
        other => ApiError::from(other),
    }
}

struct Caller {
    authorized: Authorized,
    center_id: String,
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<Caller, ApiError> {
    let authorized = rbac::require_permission(state, headers, permission).await?;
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
        .any(|role| allowed_roles.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        authorized,
        center_id,
    })
}

/// Audit row inside the caller's transaction. Metadata
/// carries ids, category, quantities and totals only --
/// never item names, buyer names or notes.
async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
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
    .bind(actor_user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

const ITEM_SELECT: &str = "SELECT i.id::text AS id, \
    i.sku, i.name, i.category, i.unit_price_vnd, \
    i.stock_quantity, i.reorder_threshold, i.active, \
    i.note, i.created_at::text AS created_at, \
    i.updated_at::text AS updated_at \
    FROM retail_items i";

fn item_from_row(row: &sqlx::postgres::PgRow) -> Result<RetailItem, ApiError> {
    let stock_quantity = i64::from(row.try_get::<i32, _>("stock_quantity")?);
    let reorder_threshold = i64::from(row.try_get::<i32, _>("reorder_threshold")?);
    Ok(RetailItem {
        id: row.try_get("id")?,
        sku: row.try_get("sku")?,
        name: row.try_get("name")?,
        category: row.try_get("category")?,
        unit_price_vnd: row.try_get("unit_price_vnd")?,
        stock_quantity,
        reorder_threshold,
        low_stock: is_low_stock(stock_quantity, reorder_threshold),
        active: row.try_get("active")?,
        note: row.try_get("note")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_item(
    pool: &sqlx::PgPool,
    center_id: &str,
    item_id: &str,
) -> Result<RetailItem, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{ITEM_SELECT} WHERE i.id = $1::uuid \
           AND i.center_id = $2::uuid AND i.deleted_at IS NULL"
    )))
    .bind(item_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => item_from_row(&row),
        None => Err(item_not_found()),
    }
}

const MOVEMENT_SELECT: &str = "SELECT m.id::text AS id, \
    m.item_id::text AS item_id, \
    m.sale_id::text AS sale_id, m.kind, m.delta, \
    m.quantity_after, m.reason, \
    m.created_at::text AS created_at, \
    m.updated_at::text AS updated_at \
    FROM retail_stock_movements m";

fn movement_from_row(row: &sqlx::postgres::PgRow) -> Result<RetailStockMovement, ApiError> {
    Ok(RetailStockMovement {
        id: row.try_get("id")?,
        item_id: row.try_get("item_id")?,
        sale_id: row.try_get("sale_id")?,
        kind: row.try_get("kind")?,
        delta: i64::from(row.try_get::<i32, _>("delta")?),
        quantity_after: i64::from(row.try_get::<i32, _>("quantity_after")?),
        reason: row.try_get("reason")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const SALE_SELECT: &str = "SELECT s.id::text AS id, \
    s.student_user_id::text AS student_user_id, \
    u.full_name AS student_name, s.buyer_name, \
    s.status, s.total_vnd, \
    COALESCE((SELECT sum(l.quantity) FROM retail_sale_lines l \
       WHERE l.sale_id = s.id AND l.deleted_at IS NULL), 0)::bigint \
        AS total_quantity, \
    s.note, s.cancelled_at::text AS cancelled_at, \
    s.cancelled_by::text AS cancelled_by, \
    s.cancel_reason, \
    s.created_at::text AS created_at, \
    s.updated_at::text AS updated_at \
    FROM retail_sales s \
    LEFT JOIN users u ON u.id = s.student_user_id";

fn sale_from_row(
    row: &sqlx::postgres::PgRow,
    lines: Vec<RetailSaleLine>,
) -> Result<RetailSale, ApiError> {
    Ok(RetailSale {
        id: row.try_get("id")?,
        student_user_id: row.try_get("student_user_id")?,
        student_name: row.try_get("student_name")?,
        buyer_name: row.try_get("buyer_name")?,
        status: row.try_get("status")?,
        total_vnd: row.try_get("total_vnd")?,
        total_quantity: row.try_get("total_quantity")?,
        lines,
        note: row.try_get("note")?,
        cancelled_at: row.try_get("cancelled_at")?,
        cancelled_by: row.try_get("cancelled_by")?,
        cancel_reason: row.try_get("cancel_reason")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Lines for a page of sales, grouped by sale id.
async fn fetch_sale_lines(
    pool: &sqlx::PgPool,
    center_id: &str,
    sale_ids: &[String],
) -> Result<HashMap<String, Vec<RetailSaleLine>>, ApiError> {
    let mut grouped: HashMap<String, Vec<RetailSaleLine>> = HashMap::new();
    if sale_ids.is_empty() {
        return Ok(grouped);
    }
    let rows = sqlx::query(
        "SELECT l.id::text AS id, l.sale_id::text AS sale_id, \
                l.item_id::text AS item_id, l.sku_snapshot, \
                l.name_snapshot, l.unit_price_vnd, l.quantity, \
                l.line_total_vnd \
         FROM retail_sale_lines l \
         WHERE l.center_id = $1::uuid \
           AND l.sale_id = ANY($2::uuid[]) \
           AND l.deleted_at IS NULL \
         ORDER BY l.sku_snapshot ASC, l.id ASC",
    )
    .bind(center_id)
    .bind(sale_ids)
    .fetch_all(pool)
    .await?;
    for row in &rows {
        let sale_id: String = row.try_get("sale_id")?;
        grouped.entry(sale_id).or_default().push(RetailSaleLine {
            id: row.try_get("id")?,
            item_id: row.try_get("item_id")?,
            sku: row.try_get("sku_snapshot")?,
            name: row.try_get("name_snapshot")?,
            unit_price_vnd: row.try_get("unit_price_vnd")?,
            quantity: i64::from(row.try_get::<i32, _>("quantity")?),
            line_total_vnd: row.try_get("line_total_vnd")?,
        });
    }
    Ok(grouped)
}

async fn fetch_sale(
    pool: &sqlx::PgPool,
    center_id: &str,
    sale_id: &str,
) -> Result<RetailSale, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SALE_SELECT} WHERE s.id = $1::uuid \
           AND s.center_id = $2::uuid AND s.deleted_at IS NULL"
    )))
    .bind(sale_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(sale_not_found());
    };
    let mut lines = fetch_sale_lines(pool, center_id, &[sale_id.to_string()]).await?;
    sale_from_row(&row, lines.remove(sale_id).unwrap_or_default())
}

/// The named buyer must be a STUDENT of this center;
/// anyone else (including another center's student)
/// answers the same 422.
async fn verify_student(
    pool: &sqlx::PgPool,
    center_id: &str,
    student_user_id: &str,
) -> Result<(), ApiError> {
    let known: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users u \
           WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
             AND EXISTS(SELECT 1 FROM user_roles ur \
                   JOIN roles r ON r.id = ur.role_id \
                   WHERE ur.user_id = u.id AND r.code = 'STUDENT'))",
    )
    .bind(student_user_id)
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    if known {
        Ok(())
    } else {
        Err(student_not_found())
    }
}

/// One ledger row inside the caller's transaction.
#[expect(
    clippy::too_many_arguments,
    reason = "one ledger row, fields grouped by the caller"
)]
async fn insert_movement_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    item_id: &str,
    sale_id: Option<&str>,
    kind: &str,
    delta: i64,
    quantity_after: i64,
    reason: Option<&str>,
    actor_user_id: &str,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO retail_stock_movements \
             (center_id, item_id, sale_id, kind, delta, \
              quantity_after, reason, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, $7, \
                 $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(item_id)
    .bind(sale_id)
    .bind(kind)
    .bind(delta)
    .bind(quantity_after)
    .bind(reason)
    .bind(actor_user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

// ---------------------------------------------------------------------
// Endpoints: items
// ---------------------------------------------------------------------

/// `POST /api/v1/retail/items` — add one catalog item.
#[utoipa::path(
    post,
    path = "/api/v1/retail/items",
    tag = "retail",
    description = "Create one retail item (phase 8, feature 59): sku 1-64 characters of letters/digits/-/_/. stored upper-cased (one live SKU per center, a duplicate answers 409 RETAIL_SKU_EXISTS), name 1-200 characters, category book/uniform/supply/other, unitPriceVnd whole VND, optional initial stockQuantity recorded as a receipt movement, reorderThreshold for low-stock flagging and an active flag. Requires permission retail:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = CreateRetailItemRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created; the item", body = Envelope<RetailItem>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_retail_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateRetailItemRequest>,
) -> Result<(StatusCode, Json<Envelope<RetailItem>>), ApiError> {
    let caller = authorize(&state, &headers, "retail:manage", &MANAGER_ROLES).await?;
    let item = validate_item_fields(
        &request.sku,
        &request.name,
        request.category,
        request.unit_price_vnd,
        request.reorder_threshold,
        request.active,
        request.note,
    )?;
    let initial_stock = validate_bounded(
        "stockQuantity must be between 0 and 1000000.",
        request.stock_quantity,
        0,
        MAX_MOVEMENT_QUANTITY,
    )?;

    let mut tx = state.pool.begin().await?;
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO retail_items \
             (center_id, sku, name, category, unit_price_vnd, \
              stock_quantity, reorder_threshold, active, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, $9, \
                 $10::uuid, $10::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&item.sku)
    .bind(&item.name)
    .bind(&item.category)
    .bind(item.unit_price_vnd)
    .bind(initial_stock)
    .bind(item.reorder_threshold)
    .bind(item.active)
    .bind(item.note.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| map_unique_error(error, sku_exists))?;
    if initial_stock > 0 {
        insert_movement_tx(
            &mut tx,
            &caller.center_id,
            &id,
            None,
            "receipt",
            initial_stock,
            initial_stock,
            Some("Initial stock"),
            caller.authorized.user_id(),
        )
        .await?;
    }
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "retail.item_created",
        "retail_item",
        &id,
        serde_json::json!({
            "category": item.category,
            "unitPriceVnd": item.unit_price_vnd,
            "stockQuantity": initial_stock,
        }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_item(&state.pool, &caller.center_id, &id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/retail/items` — the catalog by name.
#[utoipa::path(
    get,
    path = "/api/v1/retail/items",
    tag = "retail",
    description = "List retail items of the caller's center (phase 8, feature 59) by name, paginated page/perPage (default 20, max 100), with optional category and active filters, lowStock=true for items at or below their reorder threshold, and a free-text q search over SKU and name. Requires permission retail:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(ListRetailItemsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of items with pagination meta", body = Envelope<Vec<RetailItem>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_retail_items(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListRetailItemsQuery>,
) -> Result<Json<Envelope<Vec<RetailItem>>>, ApiError> {
    let caller = authorize(&state, &headers, "retail:read", &READER_ROLES).await?;
    let category = validate_optional_choice(
        "category must be book, uniform, supply or other.",
        query.category,
        &CATEGORIES,
    )?;
    let search = validate_optional_text("q must be at most 200 characters.", query.q, 200)?
        .map(|text| format!("%{}%", text.to_lowercase()));
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM retail_items i \
         WHERE i.center_id = $1::uuid AND i.deleted_at IS NULL \
           AND ($2::text IS NULL OR i.category = $2) \
           AND ($3::boolean IS NULL OR i.active = $3) \
           AND ($4::boolean IS NOT TRUE \
                OR i.stock_quantity <= i.reorder_threshold) \
           AND ($5::text IS NULL \
                OR lower(i.sku) LIKE $5 \
                OR lower(i.name) LIKE $5)",
    )
    .bind(&caller.center_id)
    .bind(category.as_deref())
    .bind(query.active)
    .bind(query.low_stock)
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{ITEM_SELECT} \
         WHERE i.center_id = $1::uuid AND i.deleted_at IS NULL \
           AND ($2::text IS NULL OR i.category = $2) \
           AND ($3::boolean IS NULL OR i.active = $3) \
           AND ($4::boolean IS NOT TRUE \
                OR i.stock_quantity <= i.reorder_threshold) \
           AND ($5::text IS NULL \
                OR lower(i.sku) LIKE $5 \
                OR lower(i.name) LIKE $5) \
         ORDER BY i.name ASC, i.sku ASC, i.id ASC \
         LIMIT $6 OFFSET $7"
    )))
    .bind(&caller.center_id)
    .bind(category.as_deref())
    .bind(query.active)
    .bind(query.low_stock)
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let items = rows
        .iter()
        .map(item_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `GET /api/v1/retail/items/{id}` — one item.
#[utoipa::path(
    get,
    path = "/api/v1/retail/items/{id}",
    tag = "retail",
    description = "Read one retail item of the caller's center (phase 8, feature 59) with its stock and low-stock flag. An item of another center answers 404 RETAIL_ITEM_NOT_FOUND. Requires permission retail:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The item", body = Envelope<RetailItem>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_retail_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<RetailItem>>, ApiError> {
    let caller = authorize(&state, &headers, "retail:read", &READER_ROLES).await?;
    let item_id = validate_uuid("item id must be a UUID.", &id)?;
    let item = fetch_item(&state.pool, &caller.center_id, &item_id).await?;
    Ok(Envelope::ok(item))
}

/// `PUT /api/v1/retail/items/{id}` — replace one item
/// (stock changes only through movements and sales).
#[utoipa::path(
    put,
    path = "/api/v1/retail/items/{id}",
    tag = "retail",
    description = "Replace one retail item (phase 8, feature 59): sku, name, category, unitPriceVnd, reorderThreshold, active flag and note. Stock on hand is not editable here -- it changes only through stock movements and sales, and past sales keep their price/name snapshots. Moving the SKU onto another live item answers 409 RETAIL_SKU_EXISTS; another center's item answers 404 RETAIL_ITEM_NOT_FOUND. Requires permission retail:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = UpdateRetailItemRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated; the item", body = Envelope<RetailItem>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_retail_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<UpdateRetailItemRequest>,
) -> Result<Json<Envelope<RetailItem>>, ApiError> {
    let caller = authorize(&state, &headers, "retail:manage", &MANAGER_ROLES).await?;
    let item_id = validate_uuid("item id must be a UUID.", &id)?;
    let item = validate_item_fields(
        &request.sku,
        &request.name,
        request.category,
        request.unit_price_vnd,
        request.reorder_threshold,
        request.active,
        request.note,
    )?;
    fetch_item(&state.pool, &caller.center_id, &item_id).await?;

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE retail_items \
         SET sku = $3, name = $4, category = $5, \
             unit_price_vnd = $6, reorder_threshold = $7, \
             active = $8, note = $9, \
             updated_by = $10::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&item_id)
    .bind(&caller.center_id)
    .bind(&item.sku)
    .bind(&item.name)
    .bind(&item.category)
    .bind(item.unit_price_vnd)
    .bind(item.reorder_threshold)
    .bind(item.active)
    .bind(item.note.as_deref())
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await
    .map_err(|error| map_unique_error(error, sku_exists))?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "retail.item_updated",
        "retail_item",
        &item_id,
        serde_json::json!({
            "category": item.category,
            "unitPriceVnd": item.unit_price_vnd,
            "active": item.active,
        }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_item(&state.pool, &caller.center_id, &item_id).await?;
    Ok(Envelope::ok(updated))
}

// ---------------------------------------------------------------------
// Endpoints: stock movements
// ---------------------------------------------------------------------

/// `POST /api/v1/retail/items/{id}/stock-movements` —
/// record one receipt/adjustment and move the stock.
#[utoipa::path(
    post,
    path = "/api/v1/retail/items/{id}/stock-movements",
    tag = "retail",
    description = "Record one manual stock movement (phase 8, feature 59): kind receipt (delta positive) or adjustment (signed, non-zero), absolute delta at most 1000000 and a mandatory reason. Stock moves and the ledger row is written in one transaction under the item row lock; a movement that would take stock below zero answers 422 RETAIL_STOCK_NEGATIVE. Receipts/adjustments are allowed on inactive items; another center's item answers 404 RETAIL_ITEM_NOT_FOUND. Requires permission retail:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = CreateRetailStockMovementRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded; the movement", body = Envelope<RetailStockMovement>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_retail_stock_movement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<CreateRetailStockMovementRequest>,
) -> Result<(StatusCode, Json<Envelope<RetailStockMovement>>), ApiError> {
    let caller = authorize(&state, &headers, "retail:manage", &MANAGER_ROLES).await?;
    let item_id = validate_uuid("item id must be a UUID.", &id)?;
    let movement = validate_movement(request)?;

    let mut tx = state.pool.begin().await?;
    // Lock the item row so the stock check and the
    // ledger write cannot race another movement/sale.
    let current = sqlx::query_scalar::<_, i32>(
        "SELECT stock_quantity FROM retail_items \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&item_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(current) = current else {
        return Err(item_not_found());
    };
    let quantity_after =
        apply_stock_delta(i64::from(current), movement.delta).ok_or_else(stock_negative)?;
    sqlx::query(
        "UPDATE retail_items \
         SET stock_quantity = $3, \
             updated_by = $4::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&item_id)
    .bind(&caller.center_id)
    .bind(quantity_after)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    let movement_id = insert_movement_tx(
        &mut tx,
        &caller.center_id,
        &item_id,
        None,
        &movement.kind,
        movement.delta,
        quantity_after,
        Some(&movement.reason),
        caller.authorized.user_id(),
    )
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "retail.stock_movement_recorded",
        "retail_stock_movement",
        &movement_id,
        serde_json::json!({
            "itemId": item_id,
            "kind": movement.kind,
            "delta": movement.delta,
            "quantityAfter": quantity_after,
        }),
    )
    .await?;
    tx.commit().await?;

    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{MOVEMENT_SELECT} WHERE m.id = $1::uuid"
    )))
    .bind(&movement_id)
    .fetch_one(&state.pool)
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(movement_from_row(&row)?)))
}

/// `GET /api/v1/retail/items/{id}/stock-movements` —
/// one item's ledger, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/retail/items/{id}/stock-movements",
    tag = "retail",
    description = "List one item's stock movements (phase 8, feature 59), newest first, paginated page/perPage (default 20, max 100): manual receipts/adjustments with their reasons plus the sale/cancellation rows written by the sale flow. Another center's item answers 404 RETAIL_ITEM_NOT_FOUND. Requires permission retail:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(ListRetailQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of movements with pagination meta", body = Envelope<Vec<RetailStockMovement>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_retail_stock_movements(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<ListRetailQuery>,
) -> Result<Json<Envelope<Vec<RetailStockMovement>>>, ApiError> {
    let caller = authorize(&state, &headers, "retail:read", &READER_ROLES).await?;
    let item_id = validate_uuid("item id must be a UUID.", &id)?;
    fetch_item(&state.pool, &caller.center_id, &item_id).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM retail_stock_movements \
         WHERE center_id = $1::uuid AND item_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&caller.center_id)
    .bind(&item_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{MOVEMENT_SELECT} \
         WHERE m.center_id = $1::uuid AND m.item_id = $2::uuid \
           AND m.deleted_at IS NULL \
         ORDER BY m.created_at DESC, m.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(&caller.center_id)
    .bind(&item_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let movements = rows
        .iter()
        .map(movement_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(movements, page_meta(page, per_page, total)))
}

// ---------------------------------------------------------------------
// Endpoints: sales
// ---------------------------------------------------------------------

/// One sale line after its item row is locked and
/// priced, ready to write.
struct LockedSaleLine {
    item_id: String,
    sku: String,
    name: String,
    unit_price_vnd: i64,
    quantity: i64,
    quantity_after: i64,
}

/// `POST /api/v1/retail/sales` — record one counter
/// sale, deducting stock atomically.
#[utoipa::path(
    post,
    path = "/api/v1/retail/sales",
    tag = "retail",
    description = "Record one retail sale (phase 8, feature 59): optional studentUserId (must be a STUDENT of the center, else 422 RETAIL_STUDENT_NOT_FOUND) and/or walk-in buyerName, and 1-50 lines whose duplicate items merge. The total is computed server-side from current unit prices (whole VND, lines keep price/name snapshots) and stock is deducted in the same transaction under item row locks taken in item-id order: an inactive item answers 422 RETAIL_ITEM_INACTIVE, short stock 422 RETAIL_INSUFFICIENT_STOCK, an unknown/other-center item 404 RETAIL_ITEM_NOT_FOUND, and nothing is written unless every line succeeds. The sale records no payment and creates no invoice or order. Requires permission retail:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = CreateRetailSaleRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded; the sale with its lines", body = Envelope<RetailSale>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_retail_sale(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateRetailSaleRequest>,
) -> Result<(StatusCode, Json<Envelope<RetailSale>>), ApiError> {
    let caller = authorize(&state, &headers, "retail:manage", &MANAGER_ROLES).await?;
    let student_user_id = match request.student_user_id {
        None => None,
        Some(raw) if raw.trim().is_empty() => None,
        Some(raw) => Some(validate_uuid("studentUserId must be a UUID.", &raw)?),
    };
    let buyer_name = validate_optional_text(
        "buyerName must be 1-200 characters.",
        request.buyer_name,
        200,
    )?;
    let note = validate_optional_text("note must be 1-2000 characters.", request.note, 2000)?;
    // Sorted by item id: also the row-lock order.
    let lines = merge_sale_lines(request.lines)?;
    if let Some(student_id) = &student_user_id {
        verify_student(&state.pool, &caller.center_id, student_id).await?;
    }

    let mut tx = state.pool.begin().await?;
    let mut locked = Vec::with_capacity(lines.len());
    for (item_id, quantity) in &lines {
        let row = sqlx::query(
            "SELECT sku, name, unit_price_vnd, stock_quantity, active \
             FROM retail_items \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(item_id)
        .bind(&caller.center_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Err(item_not_found());
        };
        if !row.try_get::<bool, _>("active")? {
            return Err(item_inactive());
        }
        let stock = i64::from(row.try_get::<i32, _>("stock_quantity")?);
        let quantity_after = apply_stock_delta(stock, -*quantity).ok_or_else(insufficient_stock)?;
        locked.push(LockedSaleLine {
            item_id: item_id.clone(),
            sku: row.try_get("sku")?,
            name: row.try_get("name")?,
            unit_price_vnd: row.try_get("unit_price_vnd")?,
            quantity: *quantity,
            quantity_after,
        });
    }
    let priced: Vec<(i64, i64)> = locked
        .iter()
        .map(|line| (line.unit_price_vnd, line.quantity))
        .collect();
    let total_vnd = sale_total_vnd(&priced)?;

    let sale_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO retail_sales \
             (center_id, student_user_id, buyer_name, status, \
              total_vnd, note, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, 'completed', $4, $5, \
                 $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(student_user_id.as_deref())
    .bind(buyer_name.as_deref())
    .bind(total_vnd)
    .bind(note.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await?;
    for line in &locked {
        sqlx::query(
            "INSERT INTO retail_sale_lines \
                 (center_id, sale_id, item_id, sku_snapshot, \
                  name_snapshot, unit_price_vnd, quantity, \
                  line_total_vnd, created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, $7, $8, \
                     $9::uuid, $9::uuid)",
        )
        .bind(&caller.center_id)
        .bind(&sale_id)
        .bind(&line.item_id)
        .bind(&line.sku)
        .bind(&line.name)
        .bind(line.unit_price_vnd)
        .bind(line.quantity)
        .bind(line.unit_price_vnd * line.quantity)
        .bind(caller.authorized.user_id())
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE retail_items \
             SET stock_quantity = $3, \
                 updated_by = $4::uuid, updated_at = now() \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL",
        )
        .bind(&line.item_id)
        .bind(&caller.center_id)
        .bind(line.quantity_after)
        .bind(caller.authorized.user_id())
        .execute(&mut *tx)
        .await?;
        insert_movement_tx(
            &mut tx,
            &caller.center_id,
            &line.item_id,
            Some(&sale_id),
            "sale",
            -line.quantity,
            line.quantity_after,
            None,
            caller.authorized.user_id(),
        )
        .await?;
    }
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "retail.sale_recorded",
        "retail_sale",
        &sale_id,
        serde_json::json!({
            "lineCount": locked.len(),
            "totalQuantity": locked.iter().map(|line| line.quantity).sum::<i64>(),
            "totalVnd": total_vnd,
            "hasStudent": student_user_id.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_sale(&state.pool, &caller.center_id, &sale_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/retail/sales` — sales, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/retail/sales",
    tag = "retail",
    description = "List retail sales of the caller's center (phase 8, feature 59), newest first with their lines, paginated page/perPage (default 20, max 100), with optional status (completed/cancelled) and studentId filters. Requires permission retail:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(ListRetailQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of sales with pagination meta", body = Envelope<Vec<RetailSale>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_retail_sales(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListRetailQuery>,
) -> Result<Json<Envelope<Vec<RetailSale>>>, ApiError> {
    let caller = authorize(&state, &headers, "retail:read", &READER_ROLES).await?;
    let status = validate_optional_choice(
        "status must be completed or cancelled.",
        query.status,
        &SALE_STATUSES,
    )?;
    let student_id = match query.student_id {
        None => None,
        Some(raw) if raw.trim().is_empty() => None,
        Some(raw) => Some(validate_uuid("studentId must be a UUID.", &raw)?),
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM retail_sales s \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND ($2::text IS NULL OR s.status = $2) \
           AND ($3::uuid IS NULL OR s.student_user_id = $3)",
    )
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(student_id.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SALE_SELECT} \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND ($2::text IS NULL OR s.status = $2) \
           AND ($3::uuid IS NULL OR s.student_user_id = $3) \
         ORDER BY s.created_at DESC, s.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(student_id.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let sale_ids: Vec<String> = rows
        .iter()
        .map(|row| row.try_get::<String, _>("id"))
        .collect::<Result<Vec<_>, _>>()?;
    let mut lines_by_sale = fetch_sale_lines(&state.pool, &caller.center_id, &sale_ids).await?;
    let sales = rows
        .iter()
        .map(|row| {
            let id: String = row.try_get("id")?;
            sale_from_row(row, lines_by_sale.remove(&id).unwrap_or_default())
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(sales, page_meta(page, per_page, total)))
}

/// `GET /api/v1/retail/sales/{id}` — one sale.
#[utoipa::path(
    get,
    path = "/api/v1/retail/sales/{id}",
    tag = "retail",
    description = "Read one retail sale of the caller's center (phase 8, feature 59) with its snapshot lines. A sale of another center answers 404 RETAIL_SALE_NOT_FOUND. Requires permission retail:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The sale", body = Envelope<RetailSale>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_retail_sale(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<RetailSale>>, ApiError> {
    let caller = authorize(&state, &headers, "retail:read", &READER_ROLES).await?;
    let sale_id = validate_uuid("sale id must be a UUID.", &id)?;
    let sale = fetch_sale(&state.pool, &caller.center_id, &sale_id).await?;
    Ok(Envelope::ok(sale))
}

/// `POST /api/v1/retail/sales/{id}/cancel` — cancel a
/// completed sale and restore its stock.
#[utoipa::path(
    post,
    path = "/api/v1/retail/sales/{id}/cancel",
    tag = "retail",
    description = "Cancel one completed retail sale (phase 8, feature 59) with an optional reason: the sale is stamped cancelled and every line's quantity returns to stock with a cancellation ledger row, all in one transaction under the sale and item row locks (items locked in item-id order). Cancelling an already cancelled sale answers 422 RETAIL_SALE_INVALID_TRANSITION and restores nothing twice; another center's sale answers 404 RETAIL_SALE_NOT_FOUND. No payment is refunded because the sale recorded none. Requires permission retail:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = CancelRetailSaleRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Cancelled; the sale", body = Envelope<RetailSale>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_retail_sale(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<CancelRetailSaleRequest>,
) -> Result<Json<Envelope<RetailSale>>, ApiError> {
    let caller = authorize(&state, &headers, "retail:manage", &MANAGER_ROLES).await?;
    let sale_id = validate_uuid("sale id must be a UUID.", &id)?;
    let reason = validate_optional_text("reason must be 1-500 characters.", request.reason, 500)?;

    let mut tx = state.pool.begin().await?;
    // Lock the sale first so two cancels cannot both
    // restore the same stock.
    let status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM retail_sales \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&sale_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(status) = status else {
        return Err(sale_not_found());
    };
    if !can_cancel_sale(&status) {
        return Err(sale_invalid_transition());
    }
    let line_rows = sqlx::query(
        "SELECT item_id::text AS item_id, quantity \
         FROM retail_sale_lines \
         WHERE center_id = $1::uuid AND sale_id = $2::uuid \
           AND deleted_at IS NULL \
         ORDER BY item_id ASC",
    )
    .bind(&caller.center_id)
    .bind(&sale_id)
    .fetch_all(&mut *tx)
    .await?;
    let mut restored_quantity = 0_i64;
    for row in &line_rows {
        let item_id: String = row.try_get("item_id")?;
        let quantity = i64::from(row.try_get::<i32, _>("quantity")?);
        let current = sqlx::query_scalar::<_, i32>(
            "SELECT stock_quantity FROM retail_items \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(&item_id)
        .bind(&caller.center_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(current) = current else {
            return Err(item_not_found());
        };
        let quantity_after =
            apply_stock_delta(i64::from(current), quantity).ok_or_else(stock_negative)?;
        sqlx::query(
            "UPDATE retail_items \
             SET stock_quantity = $3, \
                 updated_by = $4::uuid, updated_at = now() \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL",
        )
        .bind(&item_id)
        .bind(&caller.center_id)
        .bind(quantity_after)
        .bind(caller.authorized.user_id())
        .execute(&mut *tx)
        .await?;
        insert_movement_tx(
            &mut tx,
            &caller.center_id,
            &item_id,
            Some(&sale_id),
            "cancellation",
            quantity,
            quantity_after,
            reason.as_deref(),
            caller.authorized.user_id(),
        )
        .await?;
        restored_quantity += quantity;
    }
    sqlx::query(
        "UPDATE retail_sales \
         SET status = 'cancelled', cancelled_at = now(), \
             cancelled_by = $3::uuid, cancel_reason = $4, \
             updated_by = $3::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&sale_id)
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(reason.as_deref())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "retail.sale_cancelled",
        "retail_sale",
        &sale_id,
        serde_json::json!({
            "lineCount": line_rows.len(),
            "restoredQuantity": restored_quantity,
        }),
    )
    .await?;
    tx.commit().await?;

    let cancelled = fetch_sale(&state.pool, &caller.center_id, &sale_id).await?;
    Ok(Envelope::ok(cancelled))
}

// ---------------------------------------------------------------------
// Endpoints: summary
// ---------------------------------------------------------------------

/// `GET /api/v1/retail/summary` — the whole-center
/// roll-up.
#[utoipa::path(
    get,
    path = "/api/v1/retail/summary",
    tag = "retail",
    description = "Whole-center retail and inventory summary (phase 8, feature 59): item counts by active flag, total stock quantity and stock value at current unit prices (whole VND, every live item), low-stock count with the 20 lowest-stock items, zero-filled per-category counts/stock/value, and completed/cancelled sale counts with the completed sales total and units sold. Requires permission retail:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The retail summary", body = Envelope<RetailSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn retail_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<RetailSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "retail:read", &READER_ROLES).await?;

    let item_row = sqlx::query(
        "SELECT count(*) AS total_items, \
                count(*) FILTER (WHERE active) AS active_count, \
                count(*) FILTER (WHERE NOT active) AS inactive_count, \
                COALESCE(sum(stock_quantity), 0)::bigint AS stock_quantity, \
                COALESCE(sum(stock_quantity::bigint * unit_price_vnd), 0)::bigint \
                    AS stock_value_vnd, \
                count(*) FILTER (WHERE stock_quantity <= reorder_threshold) \
                    AS low_stock_count, \
                now()::text AS generated_at \
         FROM retail_items \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;

    let category_rows = sqlx::query(
        "SELECT category, count(*) AS item_count, \
                COALESCE(sum(stock_quantity), 0)::bigint AS stock_quantity, \
                COALESCE(sum(stock_quantity::bigint * unit_price_vnd), 0)::bigint \
                    AS stock_value_vnd \
         FROM retail_items \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
         GROUP BY category",
    )
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?;
    let mut by_category_rows: Vec<(String, i64, i64, i64)> = Vec::new();
    for row in &category_rows {
        by_category_rows.push((
            row.try_get("category")?,
            row.try_get("item_count")?,
            row.try_get("stock_quantity")?,
            row.try_get("stock_value_vnd")?,
        ));
    }

    let low_rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{ITEM_SELECT} \
         WHERE i.center_id = $1::uuid AND i.deleted_at IS NULL \
           AND i.stock_quantity <= i.reorder_threshold \
         ORDER BY i.stock_quantity ASC, i.name ASC, i.id ASC \
         LIMIT $2"
    )))
    .bind(&caller.center_id)
    .bind(SUMMARY_LOW_STOCK_LIMIT)
    .fetch_all(&state.pool)
    .await?;
    let low_stock_items = low_rows
        .iter()
        .map(item_from_row)
        .collect::<Result<Vec<_>, _>>()?;

    let sale_row = sqlx::query(
        "SELECT \
            count(*) FILTER (WHERE status = 'completed') AS completed_count, \
            count(*) FILTER (WHERE status = 'cancelled') AS cancelled_count, \
            COALESCE(sum(total_vnd) FILTER (WHERE status = 'completed'), 0)::bigint \
                AS sales_total_vnd \
         FROM retail_sales \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    let sold_quantity = sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(sum(l.quantity), 0)::bigint \
         FROM retail_sale_lines l \
         JOIN retail_sales s ON s.id = l.sale_id \
         WHERE l.center_id = $1::uuid AND l.deleted_at IS NULL \
           AND s.deleted_at IS NULL AND s.status = 'completed'",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;

    Ok(Envelope::ok(RetailSummary {
        total_items: item_row.try_get("total_items")?,
        active_item_count: item_row.try_get("active_count")?,
        inactive_item_count: item_row.try_get("inactive_count")?,
        total_stock_quantity: item_row.try_get("stock_quantity")?,
        stock_value_vnd: item_row.try_get("stock_value_vnd")?,
        low_stock_count: item_row.try_get("low_stock_count")?,
        low_stock_items,
        by_category: zero_fill_categories(&by_category_rows),
        completed_sale_count: sale_row.try_get("completed_count")?,
        cancelled_sale_count: sale_row.try_get("cancelled_count")?,
        sales_total_vnd: sale_row.try_get("sales_total_vnd")?,
        sold_quantity,
        generated_at: item_row.try_get("generated_at")?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEM_A: &str = "11111111-1111-4111-8111-111111111111";
    const ITEM_B: &str = "22222222-2222-4222-8222-222222222222";

    #[test]
    fn sku_is_normalized_and_shape_checked() {
        assert_eq!(validate_sku(" book-01.a ").unwrap(), "BOOK-01.A");
        assert!(validate_sku("").is_err());
        assert!(validate_sku("book 01").is_err());
        assert!(validate_sku("sách-01").is_err());
        assert!(validate_sku(&"A".repeat(65)).is_err());
    }

    #[test]
    fn item_fields_are_bounded() {
        let item = validate_item_fields(
            "uni-m",
            " Uniform M ",
            Some("uniform".to_string()),
            Some(150_000),
            Some(5),
            None,
            None,
        )
        .unwrap();
        assert_eq!(item.sku, "UNI-M");
        assert_eq!(item.name, "Uniform M");
        assert!(item.active);
        assert!(validate_item_fields(
            "UNI-M",
            "Uniform",
            Some("toy".to_string()),
            None,
            None,
            None,
            None
        )
        .is_err());
        assert!(
            validate_item_fields("UNI-M", "Uniform", None, Some(-1), None, None, None).is_err()
        );
        assert!(validate_item_fields(
            "UNI-M",
            "Uniform",
            None,
            Some(MAX_UNIT_PRICE_VND + 1),
            None,
            None,
            None
        )
        .is_err());
    }

    #[test]
    fn stock_delta_never_goes_below_zero_or_past_ceiling() {
        assert_eq!(apply_stock_delta(10, -10), Some(0));
        assert_eq!(apply_stock_delta(10, -11), None);
        assert_eq!(apply_stock_delta(0, 5), Some(5));
        assert_eq!(apply_stock_delta(MAX_STOCK_QUANTITY, 1), None);
        assert!(is_low_stock(0, 0));
        assert!(is_low_stock(5, 5));
        assert!(!is_low_stock(6, 5));
        assert!(!is_low_stock(1, 0));
    }

    #[test]
    fn manual_movement_sign_and_reason_are_enforced() {
        let movement = |kind: &str, delta: i64, reason: &str| CreateRetailStockMovementRequest {
            kind: kind.to_string(),
            delta,
            reason: reason.to_string(),
        };
        assert!(validate_movement(movement("receipt", 20, "Delivery")).is_ok());
        assert!(validate_movement(movement("adjustment", -3, "Damaged")).is_ok());
        assert!(validate_movement(movement("receipt", -1, "Delivery")).is_err());
        assert!(validate_movement(movement("adjustment", 0, "Count")).is_err());
        assert!(validate_movement(movement("sale", -1, "By hand")).is_err());
        assert!(validate_movement(movement("receipt", 1, "  ")).is_err());
        assert!(validate_movement(movement("receipt", MAX_MOVEMENT_QUANTITY + 1, "Bulk")).is_err());
    }

    #[test]
    fn sale_lines_merge_duplicates_and_sort_by_item() {
        let lines = vec![
            RetailSaleLineRequest {
                item_id: ITEM_B.to_string(),
                quantity: 1,
            },
            RetailSaleLineRequest {
                item_id: ITEM_A.to_string(),
                quantity: 2,
            },
            RetailSaleLineRequest {
                item_id: ITEM_B.to_string(),
                quantity: 3,
            },
        ];
        assert_eq!(
            merge_sale_lines(lines).unwrap(),
            vec![(ITEM_A.to_string(), 2), (ITEM_B.to_string(), 4)]
        );
        assert!(merge_sale_lines(vec![]).is_err());
        assert!(merge_sale_lines(vec![RetailSaleLineRequest {
            item_id: "not-a-uuid".to_string(),
            quantity: 1,
        }])
        .is_err());
        assert!(merge_sale_lines(vec![RetailSaleLineRequest {
            item_id: ITEM_A.to_string(),
            quantity: 0,
        }])
        .is_err());
        assert!(merge_sale_lines(vec![
            RetailSaleLineRequest {
                item_id: ITEM_A.to_string(),
                quantity: MAX_LINE_QUANTITY,
            },
            RetailSaleLineRequest {
                item_id: ITEM_A.to_string(),
                quantity: 1,
            },
        ])
        .is_err());
    }

    #[test]
    fn sale_total_is_server_side_and_overflow_checked() {
        assert_eq!(
            sale_total_vnd(&[(150_000, 2), (80_000, 1)]).unwrap(),
            380_000
        );
        assert_eq!(sale_total_vnd(&[(0, 5)]).unwrap(), 0);
        assert!(sale_total_vnd(&[(i64::MAX, 2)]).is_err());
        assert!(sale_total_vnd(&[(i64::MAX, 1), (1, 1)]).is_err());
    }

    #[test]
    fn only_a_completed_sale_can_be_cancelled() {
        assert!(can_cancel_sale("completed"));
        assert!(!can_cancel_sale("cancelled"));
        assert!(!can_cancel_sale("unknown"));
    }

    #[test]
    fn category_summary_zero_fills() {
        let counts = zero_fill_categories(&[("book".to_string(), 3, 40, 6_000_000)]);
        assert_eq!(counts.len(), 4);
        assert_eq!(counts[0].category, "book");
        assert_eq!(counts[0].item_count, 3);
        assert_eq!(counts[0].stock_value_vnd, 6_000_000);
        assert_eq!(counts[1].category, "uniform");
        assert_eq!(counts[1].item_count, 0);
        assert_eq!(counts[3].category, "other");
    }
}
