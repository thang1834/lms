//! HTTP handlers for equipment and lab room
//! management (phase 6, feature 47). Staff keep a
//! center-wide register of physical equipment pinned
//! to a campus and optionally a room, lend an
//! `available` item to an active user of the same
//! center, and record the return condition; a
//! `damaged`/`broken` return sends the item to
//! `maintenance` instead of back to `available`.
//!
//! Boundary: no barcode/RFID scanning, depreciation
//! or purchase-order accounting, maintenance tickets,
//! reservation calendar or student self-service loans
//! in this slice.
//!
//! Assumptions pending the owner's word: the category
//! (`computer`, `projector`, `audio`, `network`,
//! `furniture`, `lab_kit`, `other`) and status
//! (`available`, `in_use`, `maintenance`, `broken`,
//! `retired`) allowlists, only `available` items can
//! be lent, codes are unique per center among live
//! rows (case-sensitive), `in_use` is set only by the
//! loan flow, and a loan is due within 180 days.
//!
//! RBAC: `equipment:read` for `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER`, `CLASS_COORDINATOR`, `TEACHER`
//! and `TA`; `equipment:manage` and `equipment:loan`
//! for `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`. Every handler also requires a
//! matrix role plus a center scope. Audit metadata
//! carries code/category/status only -- never the
//! serial number, condition note or loan purpose.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that may read the register, loans and summary.
const READER_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
];
/// Roles that may manage the register and lend/return.
const MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

const CATEGORIES: [&str; 7] = [
    "computer",
    "projector",
    "audio",
    "network",
    "furniture",
    "lab_kit",
    "other",
];
const STATUSES: [&str; 5] = ["available", "in_use", "maintenance", "broken", "retired"];
const RETURN_CONDITIONS: [&str; 4] = ["good", "worn", "damaged", "broken"];

// ---------------------------------------------------------------------
// Pure validation and state-transition helpers
// ---------------------------------------------------------------------

/// Equipment codes: 2-64 chars of letters, digits,
/// `-`, `_` or `.`, starting alphanumeric (they end up
/// on printed labels, so keep them shell/URL safe).
fn valid_code(raw: &str) -> bool {
    let code = raw.trim();
    (2..=64).contains(&code.chars().count())
        && code
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric())
        && code
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
}

/// Real calendar date in strict `YYYY-MM-DD` form.
fn valid_date(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split('-').collect();
    if parts.len() != 3
        || parts[0].len() != 4
        || parts[1].len() != 2
        || parts[2].len() != 2
        || !parts
            .iter()
            .all(|part| part.chars().all(|ch| ch.is_ascii_digit()))
    {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        parts[0].parse::<i64>(),
        parts[1].parse::<u32>(),
        parts[2].parse::<u32>(),
    ) else {
        return false;
    };
    if !(1900..=2200).contains(&year) || !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        _ => 28,
    };
    day <= days_in_month
}

/// RFC 3339-ish timestamp shape (`YYYY-MM-DDTHH:MM`
/// with optional seconds/fraction and `Z` or
/// `±HH:MM` offset). The value itself is compared in
/// SQL; this only keeps uncastable text out of it.
fn valid_timestamp(raw: &str) -> bool {
    if !raw.is_ascii() {
        return false;
    }
    let Some((date, time)) = raw.trim().split_once('T') else {
        return false;
    };
    if !valid_date(date) {
        return false;
    }
    let (clock, offset_ok) = if let Some(clock) = time.strip_suffix('Z') {
        (clock, true)
    } else if time.len() > 6 {
        let (clock, offset) = time.split_at(time.len() - 6);
        let sign_ok = offset.starts_with('+') || offset.starts_with('-');
        let digits_ok = offset[1..3].chars().all(|ch| ch.is_ascii_digit())
            && offset[3..].starts_with(':')
            && offset[4..].chars().all(|ch| ch.is_ascii_digit());
        (clock, sign_ok && digits_ok)
    } else {
        (time, false)
    };
    if !offset_ok {
        return false;
    }
    let (clock, fraction_ok) = match clock.split_once('.') {
        Some((clock, fraction)) => (
            clock,
            !fraction.is_empty() && fraction.chars().all(|ch| ch.is_ascii_digit()),
        ),
        None => (clock, true),
    };
    if !fraction_ok {
        return false;
    }
    let parts: Vec<&str> = clock.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return false;
    }
    let mut numbers = [0_u32; 3];
    for (slot, part) in numbers.iter_mut().zip(&parts) {
        if part.len() != 2 || !part.chars().all(|ch| ch.is_ascii_digit()) {
            return false;
        }
        let Ok(value) = part.parse::<u32>() else {
            return false;
        };
        *slot = value;
    }
    numbers[0] < 24 && numbers[1] < 60 && numbers[2] < 60
}

/// Canonical UUID text form, so a malformed id answers
/// the same `*_NOT_FOUND` as a foreign one instead of
/// failing the SQL cast.
fn valid_uuid(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.chars().all(|ch| ch.is_ascii_hexdigit()))
}

/// Only an `available` item can be lent.
fn loanable(status: &str) -> bool {
    status == "available"
}

/// Item status after a return in the given condition:
/// `damaged`/`broken` needs workshop time first.
fn status_after_return(condition: &str) -> &'static str {
    match condition {
        "damaged" | "broken" => "maintenance",
        _ => "available",
    }
}

/// A loan is overdue while it is still open past its
/// due instant (unix seconds; the SQL list/summary
/// queries apply the same rule against `now()`).
#[cfg(test)]
fn is_overdue(due_at_unix: i64, returned_at_unix: Option<i64>, now_unix: i64) -> bool {
    returned_at_unix.is_none() && due_at_unix < now_unix
}

/// Escapes LIKE wildcards in a search keyword.
fn escape_like(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create or replace one equipment register entry.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertEquipmentRequest {
    /// Campus the item belongs to (same center).
    pub campus_id: String,
    /// Optional room inside that campus.
    pub room_id: Option<String>,
    /// Label code, unique among live items of the center.
    pub code: String,
    pub name: String,
    /// `computer`, `projector`, `audio`, `network`,
    /// `furniture`, `lab_kit` or `other`.
    pub category: String,
    pub serial_number: Option<String>,
    /// `available` (default), `maintenance`, `broken`
    /// or `retired`; `in_use` is set by lending only.
    pub status: Option<String>,
    pub condition_note: Option<String>,
    /// `YYYY-MM-DD`.
    pub purchased_at: Option<String>,
    /// `YYYY-MM-DD`, not before `purchasedAt`.
    pub warranty_until: Option<String>,
}

/// One equipment register entry with its location.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EquipmentItem {
    pub id: String,
    pub campus_id: String,
    pub campus_name: String,
    pub room_id: Option<String>,
    pub room_name: Option<String>,
    pub code: String,
    pub name: String,
    pub category: String,
    pub serial_number: Option<String>,
    pub status: String,
    pub condition_note: Option<String>,
    pub purchased_at: Option<String>,
    pub warranty_until: Option<String>,
    /// True while a loan of this item is still open.
    pub on_loan: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListEquipmentQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub category: Option<String>,
    pub campus_id: Option<String>,
    /// Matches code, name or serial number.
    pub search: Option<String>,
}

/// Lend one item to a user of the same center.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateLoanRequest {
    pub borrower_user_id: String,
    pub purpose: Option<String>,
    /// RFC 3339 timestamp in the future (max 180 days).
    pub due_at: String,
}

/// Record the return of one open loan.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReturnLoanRequest {
    /// `good`, `worn`, `damaged` or `broken`.
    pub return_condition: String,
}

/// One equipment loan with item and borrower context.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EquipmentLoan {
    pub id: String,
    pub equipment_id: String,
    pub equipment_code: String,
    pub equipment_name: String,
    pub borrower_user_id: String,
    pub borrower_name: String,
    pub purpose: Option<String>,
    pub borrowed_at: String,
    pub due_at: String,
    pub returned_at: Option<String>,
    pub return_condition: Option<String>,
    /// Open and past `dueAt`.
    pub overdue: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListLoansQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `true` only open loans, `false` only returned.
    pub open: Option<bool>,
    /// `true` only overdue, `false` only not overdue.
    pub overdue: Option<bool>,
}

/// Register counts by status plus loan pressure.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EquipmentSummary {
    pub total: i64,
    pub available: i64,
    pub in_use: i64,
    pub maintenance: i64,
    pub broken: i64,
    pub retired: i64,
    pub open_loans: i64,
    pub overdue_loans: i64,
}

// ---------------------------------------------------------------------
// Authorization and scope helpers
// ---------------------------------------------------------------------

struct Caller {
    authorized: Authorized,
    center_id: String,
}

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn equipment_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "EQUIPMENT_NOT_FOUND",
        "The requested equipment does not exist.",
    )
}

fn loan_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "LOAN_NOT_FOUND",
        "The requested equipment loan does not exist.",
    )
}

fn code_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "EQUIPMENT_CODE_ALREADY_EXISTS",
        "Another live equipment item of this center already uses this code.",
    )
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

const ITEM_COLUMNS: &str = "e.id::text AS id, \
     e.campus_id::text AS campus_id, ca.name AS campus_name, \
     e.room_id::text AS room_id, ro.name AS room_name, \
     e.code, e.name, e.category, e.serial_number, e.status, \
     e.condition_note, e.purchased_at::text AS purchased_at, \
     e.warranty_until::text AS warranty_until, \
     EXISTS (SELECT 1 FROM equipment_loans l \
             WHERE l.equipment_id = e.id \
               AND l.returned_at IS NULL \
               AND l.deleted_at IS NULL) AS on_loan, \
     e.created_at::text AS created_at, \
     e.updated_at::text AS updated_at";

const ITEM_FROM: &str = "FROM equipment_items e \
     JOIN campuses ca ON ca.id = e.campus_id \
     LEFT JOIN rooms ro ON ro.id = e.room_id";

fn item_from_row(row: &sqlx::postgres::PgRow) -> Result<EquipmentItem, ApiError> {
    Ok(EquipmentItem {
        id: row.try_get("id")?,
        campus_id: row.try_get("campus_id")?,
        campus_name: row.try_get("campus_name")?,
        room_id: row.try_get("room_id")?,
        room_name: row.try_get("room_name")?,
        code: row.try_get("code")?,
        name: row.try_get("name")?,
        category: row.try_get("category")?,
        serial_number: row.try_get("serial_number")?,
        status: row.try_get("status")?,
        condition_note: row.try_get("condition_note")?,
        purchased_at: row.try_get("purchased_at")?,
        warranty_until: row.try_get("warranty_until")?,
        on_loan: row.try_get("on_loan")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const LOAN_COLUMNS: &str = "l.id::text AS id, \
     l.equipment_id::text AS equipment_id, \
     e.code AS equipment_code, e.name AS equipment_name, \
     l.borrower_user_id::text AS borrower_user_id, \
     u.full_name AS borrower_name, l.purpose, \
     l.borrowed_at::text AS borrowed_at, \
     l.due_at::text AS due_at, \
     l.returned_at::text AS returned_at, \
     l.return_condition, \
     (l.returned_at IS NULL AND l.due_at < now()) AS overdue, \
     l.created_at::text AS created_at, \
     l.updated_at::text AS updated_at";

const LOAN_FROM: &str = "FROM equipment_loans l \
     JOIN equipment_items e ON e.id = l.equipment_id \
     JOIN users u ON u.id = l.borrower_user_id";

fn loan_from_row(row: &sqlx::postgres::PgRow) -> Result<EquipmentLoan, ApiError> {
    Ok(EquipmentLoan {
        id: row.try_get("id")?,
        equipment_id: row.try_get("equipment_id")?,
        equipment_code: row.try_get("equipment_code")?,
        equipment_name: row.try_get("equipment_name")?,
        borrower_user_id: row.try_get("borrower_user_id")?,
        borrower_name: row.try_get("borrower_name")?,
        purpose: row.try_get("purpose")?,
        borrowed_at: row.try_get("borrowed_at")?,
        due_at: row.try_get("due_at")?,
        returned_at: row.try_get("returned_at")?,
        return_condition: row.try_get("return_condition")?,
        overdue: row.try_get("overdue")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_item(
    state: &AppState,
    caller: &Caller,
    item_id: &str,
) -> Result<EquipmentItem, ApiError> {
    if !valid_uuid(item_id) {
        return Err(equipment_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} {ITEM_FROM} \
         WHERE e.id = $1::uuid AND e.center_id = $2::uuid \
           AND e.deleted_at IS NULL"
    )))
    .bind(item_id)
    .bind(&caller.center_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(equipment_not_found)?;
    item_from_row(&row)
}

async fn fetch_loan(
    state: &AppState,
    caller: &Caller,
    loan_id: &str,
) -> Result<EquipmentLoan, ApiError> {
    if !valid_uuid(loan_id) {
        return Err(loan_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {LOAN_COLUMNS} {LOAN_FROM} \
         WHERE l.id = $1::uuid AND l.center_id = $2::uuid \
           AND l.deleted_at IS NULL"
    )))
    .bind(loan_id)
    .bind(&caller.center_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(loan_not_found)?;
    loan_from_row(&row)
}

/// Audit one write inside its transaction. Metadata is
/// code/category/status only -- never the serial
/// number, condition note or loan purpose.
struct AuditEntry<'a> {
    action: &'a str,
    entity: &'a str,
    entity_id: &'a str,
    code: &'a str,
    category: &'a str,
    status: &'a str,
}

async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    entry: AuditEntry<'_>,
) -> Result<(), ApiError> {
    let metadata = serde_json::json!({
        "code": entry.code,
        "category": entry.category,
        "status": entry.status,
    });
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::jsonb)",
    )
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(entry.action)
    .bind(entry.entity)
    .bind(entry.entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn clean_required(
    value: &str,
    max_chars: usize,
    message: &'static str,
) -> Result<String, ApiError> {
    let trimmed = value.trim().to_string();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        Err(ApiError::validation(message))
    } else {
        Ok(trimmed)
    }
}

fn clean_optional(
    value: Option<String>,
    max_chars: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.chars().count() > max_chars {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(trimmed))
            }
        }
    }
}

/// Validated register fields, ready to bind.
struct CleanedItem {
    campus_id: String,
    room_id: Option<String>,
    code: String,
    name: String,
    category: String,
    serial_number: Option<String>,
    status: String,
    condition_note: Option<String>,
    purchased_at: Option<String>,
    warranty_until: Option<String>,
}

fn clean_item(request: UpsertEquipmentRequest) -> Result<CleanedItem, ApiError> {
    if !valid_uuid(request.campus_id.trim()) {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "CAMPUS_NOT_FOUND",
            "The requested campus does not exist.",
        ));
    }
    let room_id = clean_optional(request.room_id, 64, "roomId is invalid.")?;
    if room_id.as_deref().is_some_and(|room| !valid_uuid(room)) {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "ROOM_NOT_FOUND",
            "The requested room does not exist.",
        ));
    }
    if !valid_code(&request.code) {
        return Err(ApiError::validation(
            "code must be 2-64 characters of letters, digits, '-', '_' or '.', starting alphanumeric.",
        ));
    }
    if !CATEGORIES.contains(&request.category.as_str()) {
        return Err(ApiError::validation(
            "category must be computer, projector, audio, network, furniture, lab_kit or other.",
        ));
    }
    let status = request.status.unwrap_or_else(|| "available".to_string());
    if !STATUSES.contains(&status.as_str()) {
        return Err(ApiError::validation(
            "status must be available, in_use, maintenance, broken or retired.",
        ));
    }
    let purchased_at = clean_optional(request.purchased_at, 10, "purchasedAt is invalid.")?;
    let warranty_until = clean_optional(request.warranty_until, 10, "warrantyUntil is invalid.")?;
    if purchased_at
        .as_deref()
        .is_some_and(|date| !valid_date(date))
    {
        return Err(ApiError::validation(
            "purchasedAt must be a real YYYY-MM-DD date.",
        ));
    }
    if warranty_until
        .as_deref()
        .is_some_and(|date| !valid_date(date))
    {
        return Err(ApiError::validation(
            "warrantyUntil must be a real YYYY-MM-DD date.",
        ));
    }
    if let (Some(purchased), Some(warranty)) = (&purchased_at, &warranty_until) {
        if warranty < purchased {
            return Err(ApiError::validation(
                "warrantyUntil must not be before purchasedAt.",
            ));
        }
    }
    Ok(CleanedItem {
        campus_id: request.campus_id.trim().to_string(),
        room_id,
        code: request.code.trim().to_string(),
        name: clean_required(&request.name, 200, "name must be 1-200 characters.")?,
        category: request.category,
        serial_number: clean_optional(
            request.serial_number,
            128,
            "serialNumber must be at most 128 characters.",
        )?,
        status,
        condition_note: clean_optional(
            request.condition_note,
            500,
            "conditionNote must be at most 500 characters.",
        )?,
        purchased_at,
        warranty_until,
    })
}

/// The campus (and optional room inside it) must be
/// live rows of the caller's center; foreign or
/// deleted ids answer the same not-found codes as the
/// campus module.
async fn check_location(
    state: &AppState,
    caller: &Caller,
    item: &CleanedItem,
) -> Result<(), ApiError> {
    let campus_found = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM campuses \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL)",
    )
    .bind(&item.campus_id)
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    if !campus_found {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "CAMPUS_NOT_FOUND",
            "The requested campus does not exist.",
        ));
    }
    if let Some(room_id) = &item.room_id {
        let room_campus = sqlx::query_scalar::<_, String>(
            "SELECT campus_id::text FROM rooms \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL",
        )
        .bind(room_id)
        .bind(&caller.center_id)
        .fetch_optional(&state.pool)
        .await?;
        match room_campus {
            None => {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "ROOM_NOT_FOUND",
                    "The requested room does not exist.",
                ));
            }
            Some(campus_id) if campus_id != item.campus_id => {
                return Err(ApiError::validation(
                    "roomId must belong to the selected campus.",
                ));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

fn map_unique_code(error: sqlx::Error) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => code_already_exists(),
        other => ApiError::from(other),
    }
}

// ---------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/equipment` — the center register,
/// newest first.
#[utoipa::path(
    get,
    path = "/api/v1/equipment",
    tag = "equipment",
    description = "List equipment and lab items of the caller's center (feature 47), newest first, optionally filtered by status, category or campus and searched by code, name or serial number. Requires permission equipment:read.",
    params(ListEquipmentQuery),
    responses((status = 200, description = "Equipment page", body = Envelope<Vec<EquipmentItem>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_equipment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListEquipmentQuery>,
) -> Result<Json<Envelope<Vec<EquipmentItem>>>, ApiError> {
    let caller = authorize(&state, &headers, "equipment:read", &READER_ROLES).await?;
    if query
        .status
        .as_deref()
        .is_some_and(|status| !STATUSES.contains(&status))
    {
        return Err(ApiError::validation(
            "status must be available, in_use, maintenance, broken or retired.",
        ));
    }
    if query
        .category
        .as_deref()
        .is_some_and(|category| !CATEGORIES.contains(&category))
    {
        return Err(ApiError::validation(
            "category must be computer, projector, audio, network, furniture, lab_kit or other.",
        ));
    }
    if query
        .campus_id
        .as_deref()
        .is_some_and(|campus| !valid_uuid(campus))
    {
        return Err(ApiError::validation("campusId is invalid."));
    }
    let search = clean_optional(query.search, 100, "search must be at most 100 characters.")?
        .map(|keyword| format!("%{}%", escape_like(&keyword)));
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let offset = (page - 1) * per_page;
    let filter = "e.center_id = $1::uuid AND e.deleted_at IS NULL \
         AND ($2::text IS NULL OR e.status = $2) \
         AND ($3::text IS NULL OR e.category = $3) \
         AND ($4::uuid IS NULL OR e.campus_id = $4::uuid) \
         AND ($5::text IS NULL OR e.code ILIKE $5 \
              OR e.name ILIKE $5 OR e.serial_number ILIKE $5)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM equipment_items e WHERE {filter}"
    )))
    .bind(&caller.center_id)
    .bind(&query.status)
    .bind(&query.category)
    .bind(&query.campus_id)
    .bind(&search)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} {ITEM_FROM} WHERE {filter} \
         ORDER BY e.created_at DESC, e.id LIMIT $6 OFFSET $7"
    )))
    .bind(&caller.center_id)
    .bind(&query.status)
    .bind(&query.category)
    .bind(&query.campus_id)
    .bind(&search)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;
    let items = rows
        .iter()
        .map(item_from_row)
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// `POST /api/v1/equipment` — add one register entry.
#[utoipa::path(
    post,
    path = "/api/v1/equipment",
    tag = "equipment",
    description = "Add an equipment item to the caller's center register at a campus (optional room inside it). The code is unique among live items of the center; in_use cannot be set directly, only by lending. Audit-logged with code/category/status. Requires permission equipment:manage.",
    request_body = UpsertEquipmentRequest,
    responses((status = 201, description = "Created equipment item", body = Envelope<EquipmentItem>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_equipment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpsertEquipmentRequest>,
) -> Result<(StatusCode, Json<Envelope<EquipmentItem>>), ApiError> {
    let caller = authorize(&state, &headers, "equipment:manage", &MANAGER_ROLES).await?;
    let item = clean_item(request)?;
    if item.status == "in_use" {
        return Err(ApiError::validation(
            "status in_use is set by lending, not directly.",
        ));
    }
    check_location(&state, &caller, &item).await?;
    let mut tx = state.pool.begin().await?;
    let item_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO equipment_items \
             (center_id, campus_id, room_id, code, name, category, \
              serial_number, status, condition_note, purchased_at, \
              warranty_until, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, $7, $8, \
                 $9, $10::date, $11::date, $12::uuid, $12::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&item.campus_id)
    .bind(&item.room_id)
    .bind(&item.code)
    .bind(&item.name)
    .bind(&item.category)
    .bind(&item.serial_number)
    .bind(&item.status)
    .bind(&item.condition_note)
    .bind(&item.purchased_at)
    .bind(&item.warranty_until)
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(map_unique_code)?;
    audit_tx(
        &mut tx,
        &caller,
        AuditEntry {
            action: "equipment.created",
            entity: "equipment_item",
            entity_id: &item_id,
            code: &item.code,
            category: &item.category,
            status: &item.status,
        },
    )
    .await?;
    tx.commit().await?;
    let created = fetch_item(&state, &caller, &item_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/equipment/{id}` — one register entry.
#[utoipa::path(
    get,
    path = "/api/v1/equipment/{id}",
    tag = "equipment",
    description = "Get one equipment item of the caller's center; items of another center or deleted answer EQUIPMENT_NOT_FOUND. Requires permission equipment:read.",
    params(("id" = String, Path, description = "Equipment item id")),
    responses((status = 200, description = "Equipment item", body = Envelope<EquipmentItem>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_equipment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item_id): Path<String>,
) -> Result<Json<Envelope<EquipmentItem>>, ApiError> {
    let caller = authorize(&state, &headers, "equipment:read", &READER_ROLES).await?;
    Ok(Envelope::ok(fetch_item(&state, &caller, &item_id).await?))
}

/// `PUT /api/v1/equipment/{id}` — replace one entry.
#[utoipa::path(
    put,
    path = "/api/v1/equipment/{id}",
    tag = "equipment",
    description = "Replace one equipment item of the caller's center. While a loan is open the status cannot change (409 EQUIPMENT_ON_LOAN) and in_use cannot be set directly. Audit-logged with code/category/status. Requires permission equipment:manage.",
    params(("id" = String, Path, description = "Equipment item id")),
    request_body = UpsertEquipmentRequest,
    responses((status = 200, description = "Equipment item", body = Envelope<EquipmentItem>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_equipment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item_id): Path<String>,
    Json(request): Json<UpsertEquipmentRequest>,
) -> Result<Json<Envelope<EquipmentItem>>, ApiError> {
    let caller = authorize(&state, &headers, "equipment:manage", &MANAGER_ROLES).await?;
    let item = clean_item(request)?;
    check_location(&state, &caller, &item).await?;
    if !valid_uuid(&item_id) {
        return Err(equipment_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let current = sqlx::query(
        "SELECT status FROM equipment_items \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&item_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(equipment_not_found)?;
    let current_status: String = current.try_get("status")?;
    if item.status == "in_use" && current_status != "in_use" {
        return Err(ApiError::validation(
            "status in_use is set by lending, not directly.",
        ));
    }
    if item.status != current_status {
        let open_loan = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM equipment_loans \
             WHERE equipment_id = $1::uuid \
               AND returned_at IS NULL AND deleted_at IS NULL)",
        )
        .bind(&item_id)
        .fetch_one(&mut *tx)
        .await?;
        if open_loan {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "EQUIPMENT_ON_LOAN",
                "This equipment is on loan; record the return before changing its status.",
            ));
        }
    }
    sqlx::query(
        "UPDATE equipment_items SET \
             campus_id = $3::uuid, room_id = $4::uuid, code = $5, \
             name = $6, category = $7, serial_number = $8, \
             status = $9, condition_note = $10, \
             purchased_at = $11::date, warranty_until = $12::date, \
             updated_at = now(), updated_by = $13::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&item_id)
    .bind(&caller.center_id)
    .bind(&item.campus_id)
    .bind(&item.room_id)
    .bind(&item.code)
    .bind(&item.name)
    .bind(&item.category)
    .bind(&item.serial_number)
    .bind(&item.status)
    .bind(&item.condition_note)
    .bind(&item.purchased_at)
    .bind(&item.warranty_until)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await
    .map_err(map_unique_code)?;
    audit_tx(
        &mut tx,
        &caller,
        AuditEntry {
            action: "equipment.updated",
            entity: "equipment_item",
            entity_id: &item_id,
            code: &item.code,
            category: &item.category,
            status: &item.status,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(fetch_item(&state, &caller, &item_id).await?))
}

/// `DELETE /api/v1/equipment/{id}` — soft-delete one
/// entry (blocked while a loan is open).
#[utoipa::path(
    delete,
    path = "/api/v1/equipment/{id}",
    tag = "equipment",
    description = "Soft-delete one equipment item of the caller's center; an item with an open loan is refused with 409 EQUIPMENT_ON_LOAN. Audit-logged with code/category/status. Requires permission equipment:manage.",
    params(("id" = String, Path, description = "Equipment item id")),
    responses((status = 204, description = "Equipment item removed"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_equipment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = authorize(&state, &headers, "equipment:manage", &MANAGER_ROLES).await?;
    if !valid_uuid(&item_id) {
        return Err(equipment_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let current = sqlx::query(
        "SELECT code, category, status FROM equipment_items \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&item_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(equipment_not_found)?;
    let open_loan = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM equipment_loans \
         WHERE equipment_id = $1::uuid \
           AND returned_at IS NULL AND deleted_at IS NULL)",
    )
    .bind(&item_id)
    .fetch_one(&mut *tx)
    .await?;
    if open_loan {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "EQUIPMENT_ON_LOAN",
            "This equipment is on loan; record the return before removing it.",
        ));
    }
    sqlx::query(
        "UPDATE equipment_items SET \
             deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&item_id)
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    let code: String = current.try_get("code")?;
    let category: String = current.try_get("category")?;
    let status: String = current.try_get("status")?;
    audit_tx(
        &mut tx,
        &caller,
        AuditEntry {
            action: "equipment.deleted",
            entity: "equipment_item",
            entity_id: &item_id,
            code: &code,
            category: &category,
            status: &status,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/equipment/{id}/loans` — lend one item.
#[utoipa::path(
    post,
    path = "/api/v1/equipment/{id}/loans",
    tag = "equipment",
    description = "Lend one available equipment item to an active user of the same center until a future dueAt (max 180 days); the item flips to in_use in the same transaction and only one loan per item can be open. Audit-logged with code/category/status. Requires permission equipment:loan.",
    params(("id" = String, Path, description = "Equipment item id")),
    request_body = CreateLoanRequest,
    responses((status = 201, description = "Created loan", body = Envelope<EquipmentLoan>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_loan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item_id): Path<String>,
    Json(request): Json<CreateLoanRequest>,
) -> Result<(StatusCode, Json<Envelope<EquipmentLoan>>), ApiError> {
    let caller = authorize(&state, &headers, "equipment:loan", &MANAGER_ROLES).await?;
    if !valid_uuid(&item_id) {
        return Err(equipment_not_found());
    }
    if !valid_timestamp(&request.due_at) {
        return Err(ApiError::validation(
            "dueAt must be an RFC 3339 timestamp with offset.",
        ));
    }
    let purpose = clean_optional(
        request.purpose,
        500,
        "purpose must be at most 500 characters.",
    )?;
    let mut tx = state.pool.begin().await?;
    let item = sqlx::query(
        "SELECT code, category, status FROM equipment_items \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&item_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(equipment_not_found)?;
    let code: String = item.try_get("code")?;
    let category: String = item.try_get("category")?;
    let status: String = item.try_get("status")?;
    if !loanable(&status) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "EQUIPMENT_NOT_AVAILABLE",
            "Only an available item can be lent.",
        ));
    }
    let borrower_ok = valid_uuid(request.borrower_user_id.trim())
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM users \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND status = 'active')",
        )
        .bind(request.borrower_user_id.trim())
        .bind(&caller.center_id)
        .fetch_one(&mut *tx)
        .await?;
    if !borrower_ok {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "USER_NOT_FOUND",
            "The borrower must be an active user of this center.",
        ));
    }
    let due_ok = sqlx::query_scalar::<_, bool>(
        "SELECT $1::timestamptz > now() \
            AND $1::timestamptz <= now() + interval '180 days'",
    )
    .bind(request.due_at.trim())
    .fetch_one(&mut *tx)
    .await?;
    if !due_ok {
        return Err(ApiError::validation(
            "dueAt must be in the future and within 180 days.",
        ));
    }
    let loan_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO equipment_loans \
             (center_id, equipment_id, borrower_user_id, purpose, \
              due_at, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5::timestamptz, \
                 $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&item_id)
    .bind(request.borrower_user_id.trim())
    .bind(&purpose)
    .bind(request.due_at.trim())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "EQUIPMENT_NOT_AVAILABLE",
            "Only an available item can be lent.",
        ),
        other => ApiError::from(other),
    })?;
    sqlx::query(
        "UPDATE equipment_items SET status = 'in_use', \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(&item_id)
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller,
        AuditEntry {
            action: "equipment.loaned",
            entity: "equipment_loan",
            entity_id: &loan_id,
            code: &code,
            category: &category,
            status: "in_use",
        },
    )
    .await?;
    tx.commit().await?;
    let created = fetch_loan(&state, &caller, &loan_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `POST /api/v1/equipment/loans/{loanId}/return` —
/// record the return of one open loan.
#[utoipa::path(
    post,
    path = "/api/v1/equipment/loans/{loanId}/return",
    tag = "equipment",
    description = "Record the return of one open equipment loan with its condition (good, worn, damaged or broken); the item goes back to available, or to maintenance when damaged/broken, in the same transaction. Audit-logged with code/category/status. Requires permission equipment:loan.",
    params(("loanId" = String, Path, description = "Equipment loan id")),
    request_body = ReturnLoanRequest,
    responses((status = 200, description = "Returned loan", body = Envelope<EquipmentLoan>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn return_loan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(loan_id): Path<String>,
    Json(request): Json<ReturnLoanRequest>,
) -> Result<Json<Envelope<EquipmentLoan>>, ApiError> {
    let caller = authorize(&state, &headers, "equipment:loan", &MANAGER_ROLES).await?;
    if !RETURN_CONDITIONS.contains(&request.return_condition.as_str()) {
        return Err(ApiError::validation(
            "returnCondition must be good, worn, damaged or broken.",
        ));
    }
    if !valid_uuid(&loan_id) {
        return Err(loan_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let loan = sqlx::query(
        "SELECT l.equipment_id::text AS equipment_id, \
                l.returned_at::text AS returned_at, \
                e.code, e.category \
         FROM equipment_loans l \
         JOIN equipment_items e ON e.id = l.equipment_id \
         WHERE l.id = $1::uuid AND l.center_id = $2::uuid \
           AND l.deleted_at IS NULL FOR UPDATE OF l, e",
    )
    .bind(&loan_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(loan_not_found)?;
    let returned_at: Option<String> = loan.try_get("returned_at")?;
    if returned_at.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "EQUIPMENT_LOAN_ALREADY_RETURNED",
            "This loan was already returned.",
        ));
    }
    let equipment_id: String = loan.try_get("equipment_id")?;
    let code: String = loan.try_get("code")?;
    let category: String = loan.try_get("category")?;
    let next_status = status_after_return(&request.return_condition);
    sqlx::query(
        "UPDATE equipment_loans SET \
             returned_at = now(), return_condition = $3, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND returned_at IS NULL AND deleted_at IS NULL",
    )
    .bind(&loan_id)
    .bind(&caller.center_id)
    .bind(&request.return_condition)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE equipment_items SET status = $3, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&equipment_id)
    .bind(&caller.center_id)
    .bind(next_status)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller,
        AuditEntry {
            action: "equipment.returned",
            entity: "equipment_loan",
            entity_id: &loan_id,
            code: &code,
            category: &category,
            status: next_status,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(fetch_loan(&state, &caller, &loan_id).await?))
}

/// `GET /api/v1/equipment/loans` — the loan ledger,
/// newest first.
#[utoipa::path(
    get,
    path = "/api/v1/equipment/loans",
    tag = "equipment",
    description = "List equipment loans of the caller's center, newest first, optionally filtered to open/returned and overdue/not-overdue. Requires permission equipment:read.",
    params(ListLoansQuery),
    responses((status = 200, description = "Loan page", body = Envelope<Vec<EquipmentLoan>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_loans(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListLoansQuery>,
) -> Result<Json<Envelope<Vec<EquipmentLoan>>>, ApiError> {
    let caller = authorize(&state, &headers, "equipment:read", &READER_ROLES).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let offset = (page - 1) * per_page;
    let filter = "l.center_id = $1::uuid AND l.deleted_at IS NULL \
         AND ($2::boolean IS NULL \
              OR (l.returned_at IS NULL) = $2) \
         AND ($3::boolean IS NULL \
              OR (l.returned_at IS NULL AND l.due_at < now()) = $3)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM equipment_loans l WHERE {filter}"
    )))
    .bind(&caller.center_id)
    .bind(query.open)
    .bind(query.overdue)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {LOAN_COLUMNS} {LOAN_FROM} WHERE {filter} \
         ORDER BY l.created_at DESC, l.id LIMIT $4 OFFSET $5"
    )))
    .bind(&caller.center_id)
    .bind(query.open)
    .bind(query.overdue)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;
    let loans = rows
        .iter()
        .map(loan_from_row)
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(Envelope::paged(loans, page_meta(page, per_page, total)))
}

/// `GET /api/v1/equipment/summary` — counts by status
/// plus open/overdue loans.
#[utoipa::path(
    get,
    path = "/api/v1/equipment/summary",
    tag = "equipment",
    description = "Equipment summary of the caller's center: live items counted by status plus open and overdue loan counts. Requires permission equipment:read.",
    responses((status = 200, description = "Equipment summary", body = Envelope<EquipmentSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn equipment_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<EquipmentSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "equipment:read", &READER_ROLES).await?;
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM equipment_items \
            WHERE center_id = $1::uuid AND deleted_at IS NULL) AS total, \
           (SELECT count(*) FROM equipment_items \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'available') AS available, \
           (SELECT count(*) FROM equipment_items \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'in_use') AS in_use, \
           (SELECT count(*) FROM equipment_items \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'maintenance') AS maintenance, \
           (SELECT count(*) FROM equipment_items \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'broken') AS broken, \
           (SELECT count(*) FROM equipment_items \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND status = 'retired') AS retired, \
           (SELECT count(*) FROM equipment_loans \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND returned_at IS NULL) AS open_loans, \
           (SELECT count(*) FROM equipment_loans \
            WHERE center_id = $1::uuid AND deleted_at IS NULL \
              AND returned_at IS NULL AND due_at < now()) \
               AS overdue_loans",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    Ok(Envelope::ok(EquipmentSummary {
        total: row.try_get("total")?,
        available: row.try_get("available")?,
        in_use: row.try_get("in_use")?,
        maintenance: row.try_get("maintenance")?,
        broken: row.try_get("broken")?,
        retired: row.try_get("retired")?,
        open_loans: row.try_get("open_loans")?,
        overdue_loans: row.try_get("overdue_loans")?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_validation() {
        assert!(valid_code("PC-01"));
        assert!(valid_code("lab_kit.2"));
        assert!(!valid_code("A"));
        assert!(!valid_code("-PC01"));
        assert!(!valid_code("PC 01"));
        assert!(!valid_code("PC/01"));
        assert!(!valid_code(&"x".repeat(65)));
    }

    #[test]
    fn category_and_status_allowlists() {
        for category in CATEGORIES {
            assert!(CATEGORIES.contains(&category));
        }
        assert!(!CATEGORIES.contains(&"vehicle"));
        assert!(!STATUSES.contains(&"lost"));
        assert!(loanable("available"));
        for status in ["in_use", "maintenance", "broken", "retired"] {
            assert!(!loanable(status), "{status} must not be loanable");
        }
    }

    #[test]
    fn date_and_due_validation() {
        assert!(valid_date("2026-02-28"));
        assert!(valid_date("2024-02-29"));
        assert!(!valid_date("2026-02-29"));
        assert!(!valid_date("2026-13-01"));
        assert!(!valid_date("20/12/2026"));
        assert!(valid_timestamp("2026-12-27T17:00:00+07:00"));
        assert!(valid_timestamp("2026-12-27T10:00Z"));
        assert!(!valid_timestamp("2026-12-27 17:00:00"));
        assert!(!valid_timestamp("2026-12-27T25:00:00+07:00"));
        assert!(!valid_timestamp("tomorrow"));
    }

    #[test]
    fn return_condition_transitions() {
        assert_eq!(status_after_return("good"), "available");
        assert_eq!(status_after_return("worn"), "available");
        assert_eq!(status_after_return("damaged"), "maintenance");
        assert_eq!(status_after_return("broken"), "maintenance");
    }

    #[test]
    fn overdue_only_while_open() {
        assert!(is_overdue(100, None, 101));
        assert!(!is_overdue(100, None, 100));
        assert!(!is_overdue(100, None, 99));
        assert!(!is_overdue(100, Some(150), 200));
    }

    #[test]
    fn pagination_clamps_to_contract() {
        assert_eq!(normalize_pagination(None, None), (1, 20));
        assert_eq!(normalize_pagination(Some(0), Some(500)), (1, 100));
        assert_eq!(normalize_pagination(Some(3), Some(50)), (3, 50));
        assert_eq!(normalize_pagination(Some(-2), Some(0)), (1, 1));
    }

    #[test]
    fn uuid_shape_gates_not_found() {
        assert!(valid_uuid("123e4567-e89b-12d3-a456-426614174000"));
        assert!(!valid_uuid("not-a-uuid"));
        assert!(!valid_uuid("123e4567e89b12d3a456426614174000"));
    }
}
