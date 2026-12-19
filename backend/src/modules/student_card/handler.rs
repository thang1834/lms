//! HTTP handlers for student cards and access control
//! (phase 3, feature 60): managers issue per-center
//! cards to a STUDENT of the same center, suspend,
//! mark lost or replace them, and record entry/exit
//! checks by card code at a gate. Every check writes
//! one append-only event -- granted, or denied with a
//! reason (unknown card, suspended, lost, replaced,
//! expired or not yet valid) -- so a refused tap is
//! evidence, not a lost error. The summary rolls card
//! statuses and today's granted/denied traffic up for
//! the whole center.
//!
//! Boundary: backend only, no web UI in this slice. No
//! card printing, NFC/RFID hardware, turnstile, photo,
//! biometric or anti-passback rule yet; the gate label
//! is free text naming the door or desk. An access
//! event is not class attendance and never writes
//! attendance rows.
//!
//! Assumptions pending the owner's word: one live card
//! code per center (case-insensitive, stored
//! upper-cased; a lost/replaced code stays reserved),
//! at most one ACTIVE card per student, the lifecycle
//! `active`/`suspended`/`lost`/`replaced` with
//! `replaced` terminal and reached only through the
//! replace flow, issued/expiry dates inclusive judged
//! in `Asia/Ho_Chi_Minh`, denied checks recorded with
//! HTTP 201 like granted ones, and the role grants
//! below.
//!
//! RBAC: `access:read` and `access:manage` go to
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR` (the front desk issues cards and
//! staffs the gate), because card codes are credentials
//! and movement history is front-desk data. Every
//! handler additionally requires a matrix role plus a
//! center scope, so a custom role holding a permission
//! alone and a platform-level account reach nothing. A
//! card outside the caller's center answers
//! `STUDENT_CARD_NOT_FOUND`, never leaking existence.
//! Audit metadata carries ids, status, direction,
//! result and reason only -- never card codes, student
//! names, gate labels or notes.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that read cards, events and the summary.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that issue/update/replace cards and record checks.
const MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Card lifecycle states in display order.
const CARD_STATUSES: [&str; 4] = ["active", "suspended", "lost", "replaced"];
/// Access check directions.
const DIRECTIONS: [&str; 2] = ["entry", "exit"];
/// Access check results.
const RESULTS: [&str; 2] = ["granted", "denied"];
/// Access denial reasons (plus `granted` itself).
const REASONS: [&str; 7] = [
    "granted",
    "unknown_card",
    "card_suspended",
    "card_lost",
    "card_replaced",
    "card_expired",
    "card_not_yet_valid",
];

/// Whether a card may move `from` -> `to` through the
/// update endpoint. `replaced` is terminal and reached
/// only through the replace flow, so it never appears
/// as a target here; a lost card that turns up may go
/// straight back to `active`.
fn can_transition(from: &str, to: &str) -> bool {
    if from == "replaced" {
        return false;
    }
    if from == to {
        return true;
    }
    matches!(
        (from, to),
        ("active", "suspended" | "lost") | ("suspended", "active" | "lost") | ("lost", "active")
    )
}

/// The access decision for one presented card on one
/// calendar date (`YYYY-MM-DD`, lexicographic order is
/// chronological). Status is judged before dates, so a
/// suspended expired card reports `card_suspended`.
/// Issued and expiry dates are inclusive.
fn access_decision(
    status: &str,
    issued_on: &str,
    expires_on: Option<&str>,
    today: &str,
) -> (&'static str, &'static str) {
    match status {
        "suspended" => return ("denied", "card_suspended"),
        "lost" => return ("denied", "card_lost"),
        "replaced" => return ("denied", "card_replaced"),
        _ => {}
    }
    if today < issued_on {
        return ("denied", "card_not_yet_valid");
    }
    if let Some(expires_on) = expires_on {
        if today > expires_on {
            return ("denied", "card_expired");
        }
    }
    ("granted", "granted")
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Issue one student card. The card starts `active`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateStudentCardRequest {
    /// STUDENT of the caller's center receiving the card.
    pub student_user_id: String,
    /// Card code, 1-64 characters of letters, digits,
    /// `-`, `_` or `.`; stored upper-cased, one live
    /// code per center.
    pub card_code: String,
    /// Issued date `YYYY-MM-DD`; defaults to today in
    /// `Asia/Ho_Chi_Minh`.
    pub issued_on: Option<String>,
    /// Expiry date `YYYY-MM-DD`, not before the issued
    /// date; omitted means no expiry.
    pub expires_on: Option<String>,
    /// Optional manager note, 1-2000 characters.
    pub note: Option<String>,
}

/// Replace one card's editable fields. Code, student
/// and issued date never change; omitted `expiresOn`
/// clears the expiry and omitted `note` clears the
/// note. `replaced` cards are read-only.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStudentCardRequest {
    /// `active`, `suspended` or `lost`; defaults to the
    /// current status when omitted.
    pub status: Option<String>,
    /// Expiry date `YYYY-MM-DD`, not before the issued
    /// date; omitted clears the expiry.
    pub expires_on: Option<String>,
    /// Optional manager note, 1-2000 characters.
    pub note: Option<String>,
}

/// Issue a replacement card for the same student; the
/// old card becomes `replaced` in the same transaction.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReplaceStudentCardRequest {
    /// New card code, 1-64 characters of letters,
    /// digits, `-`, `_` or `.`; stored upper-cased.
    pub card_code: String,
    /// Issued date `YYYY-MM-DD`; defaults to today in
    /// `Asia/Ho_Chi_Minh`.
    pub issued_on: Option<String>,
    /// Expiry date `YYYY-MM-DD`; omitted means no
    /// expiry (the old expiry is not inherited).
    pub expires_on: Option<String>,
    /// Optional manager note, 1-2000 characters.
    pub note: Option<String>,
}

/// One student card.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StudentCard {
    pub id: String,
    pub student_user_id: String,
    pub student_name: Option<String>,
    pub card_code: String,
    /// `active`, `suspended`, `lost` or `replaced`.
    pub status: String,
    /// Issued date `YYYY-MM-DD`.
    pub issued_on: String,
    /// Expiry date `YYYY-MM-DD`, null for no expiry.
    pub expires_on: Option<String>,
    /// Expiry date is before today in `Asia/Ho_Chi_Minh`.
    pub expired: bool,
    /// The newer card that replaced this one, when
    /// `status` is `replaced`.
    pub replaced_by_card_id: Option<String>,
    /// Access checks recorded against this card.
    pub access_event_count: i64,
    /// Latest access check timestamp, when any.
    pub last_access_at: Option<String>,
    pub note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListStudentCardsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional status filter from the closed list.
    pub status: Option<String>,
    /// Optional student filter.
    pub student_id: Option<String>,
    /// Only cards past their expiry date (or only cards
    /// not past it, with `false`).
    pub expired: Option<bool>,
    /// Free-text search over card code and student name.
    pub q: Option<String>,
}

/// Record one entry/exit check by card code. The
/// decision is computed server-side and always logged.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateAccessEventRequest {
    /// Presented card code, 1-64 characters; matched
    /// case-insensitively within the center.
    pub card_code: String,
    /// `entry` or `exit`.
    pub direction: String,
    /// Optional door/desk label, 1-100 characters.
    pub gate_label: Option<String>,
}

/// One access log row, granted or denied.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AccessEvent {
    pub id: String,
    /// Null only for an unknown card code.
    pub card_id: Option<String>,
    /// Null only for an unknown card code.
    pub student_user_id: Option<String>,
    pub student_name: Option<String>,
    /// Code as presented, stored upper-cased.
    pub card_code: String,
    /// `entry` or `exit`.
    pub direction: String,
    /// `granted` or `denied`.
    pub result: String,
    /// `granted`, `unknown_card`, `card_suspended`,
    /// `card_lost`, `card_replaced`, `card_expired` or
    /// `card_not_yet_valid`.
    pub reason: String,
    pub gate_label: Option<String>,
    pub occurred_at: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListAccessEventsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional `entry`/`exit` filter.
    pub direction: Option<String>,
    /// Optional `granted`/`denied` filter.
    pub result: Option<String>,
    /// Optional reason filter from the closed list.
    pub reason: Option<String>,
    /// Optional student filter.
    pub student_id: Option<String>,
    /// Optional card filter.
    pub card_id: Option<String>,
    /// Optional calendar date `YYYY-MM-DD` in
    /// `Asia/Ho_Chi_Minh`.
    pub date: Option<String>,
}

/// Per-status card count.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StudentCardStatusCount {
    pub status: String,
    pub count: i64,
}

/// Whole-center card and access roll-up.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AccessSummary {
    /// Today in `Asia/Ho_Chi_Minh`, `YYYY-MM-DD`; the
    /// `today*` counters cover this date.
    pub date: String,
    pub total_cards: i64,
    /// Zero-filled counts for all four statuses.
    pub by_status: Vec<StudentCardStatusCount>,
    /// Active cards already past their expiry date.
    pub expired_active_count: i64,
    /// Students holding an active card.
    pub students_with_active_card: i64,
    /// Granted entries today.
    pub today_granted_entries: i64,
    /// Granted exits today.
    pub today_granted_exits: i64,
    /// Denied checks today, every reason.
    pub today_denied: i64,
    /// Denied unknown-card checks today.
    pub today_unknown_card: i64,
    /// Access checks recorded all time.
    pub total_access_events: i64,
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

fn validate_optional_text(
    message: &'static str,
    raw: Option<String>,
    max_chars: usize,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => {
            let value = value.trim();
            if value.chars().count() > max_chars {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(value.to_string()))
            }
        }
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

fn validate_optional_uuid(
    message: &'static str,
    raw: Option<String>,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => Ok(Some(validate_uuid(message, &value)?)),
    }
}

/// Card codes are stored upper-cased so `hv-01` and
/// `HV-01` are the same physical card.
fn validate_card_code(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim().to_uppercase();
    let valid = (1..=64).contains(&value.chars().count())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if valid {
        Ok(value)
    } else {
        Err(ApiError::validation(
            "cardCode must be 1-64 characters of letters, digits, '-', '_' or '.'.",
        ))
    }
}

/// A real calendar date in strict `YYYY-MM-DD` form,
/// leap years included.
fn validate_date(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    let parts: Vec<&str> = value.split('-').collect();
    let parsed = (|| {
        if parts.len() != 3 || parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
            return None;
        }
        let year: i64 = parts[0].parse().ok()?;
        let month: u32 = parts[1].parse().ok()?;
        let day: u32 = parts[2].parse().ok()?;
        if !(1..=12).contains(&month) || day == 0 {
            return None;
        }
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let days_in_month = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            _ if leap => 29,
            _ => 28,
        };
        (day <= days_in_month).then(|| value.to_string())
    })();
    parsed.ok_or_else(|| ApiError::validation(message))
}

fn validate_optional_date(
    message: &'static str,
    raw: Option<String>,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => Ok(Some(validate_date(message, &value)?)),
    }
}

/// Issued/expiry pair with the issued date defaulted by
/// the caller; expiry may equal the issued date (a
/// one-day card) but never precede it.
fn validate_card_dates(
    issued_on: String,
    expires_on: Option<String>,
) -> Result<(String, Option<String>), ApiError> {
    if let Some(expires_on) = &expires_on {
        if expires_on < &issued_on {
            return Err(ApiError::validation(
                "expiresOn must not be before issuedOn.",
            ));
        }
    }
    Ok((issued_on, expires_on))
}

/// Zero-fills the status roll-up so the summary renders
/// the same shape whether or not a status has cards.
fn zero_fill_statuses(rows: &[(String, i64)]) -> Vec<StudentCardStatusCount> {
    CARD_STATUSES
        .iter()
        .map(|status| StudentCardStatusCount {
            status: (*status).to_string(),
            count: rows
                .iter()
                .find(|(name, _)| name == status)
                .map_or(0, |(_, count)| *count),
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

fn card_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "STUDENT_CARD_NOT_FOUND",
        "Student card not found.",
    )
}

fn card_code_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "STUDENT_CARD_CODE_EXISTS",
        "A live card with this code already exists in this center.",
    )
}

fn active_card_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "STUDENT_CARD_ACTIVE_EXISTS",
        "This student already has an active card in this center.",
    )
}

fn card_invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "STUDENT_CARD_INVALID_TRANSITION",
        "This card cannot move to the requested status.",
    )
}

fn student_not_found() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "STUDENT_CARD_STUDENT_NOT_FOUND",
        "The named student was not found in this center.",
    )
}

/// Maps a live unique-index race to the same 409 the
/// pre-check returns, by index name.
fn map_card_unique_error(error: sqlx::Error) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            match db.constraint() {
                Some("student_cards_active_student_idx") => active_card_exists(),
                _ => card_code_exists(),
            }
        }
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
/// carries ids, status, direction, result and reason
/// only -- never card codes, names, gate labels or
/// notes.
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

/// Today in `Asia/Ho_Chi_Minh` as `YYYY-MM-DD`, from the
/// database clock so handlers and SQL agree.
async fn today_hcm(pool: &sqlx::PgPool) -> Result<String, ApiError> {
    let today = sqlx::query_scalar::<_, String>(
        "SELECT (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date::text",
    )
    .fetch_one(pool)
    .await?;
    Ok(today)
}

const CARD_SELECT: &str = "SELECT c.id::text AS id, \
    c.student_user_id::text AS student_user_id, \
    u.full_name AS student_name, c.card_code, c.status, \
    c.issued_on::text AS issued_on, \
    c.expires_on::text AS expires_on, \
    (c.expires_on IS NOT NULL AND c.expires_on \
        < (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date) AS expired, \
    c.replaced_by_card_id::text AS replaced_by_card_id, \
    (SELECT count(*) FROM access_events e \
       WHERE e.card_id = c.id AND e.deleted_at IS NULL) \
        AS access_event_count, \
    (SELECT max(e.occurred_at)::text FROM access_events e \
       WHERE e.card_id = c.id AND e.deleted_at IS NULL) \
        AS last_access_at, \
    c.note, c.created_at::text AS created_at, \
    c.updated_at::text AS updated_at \
    FROM student_cards c \
    LEFT JOIN users u ON u.id = c.student_user_id";

fn card_from_row(row: &sqlx::postgres::PgRow) -> Result<StudentCard, ApiError> {
    Ok(StudentCard {
        id: row.try_get("id")?,
        student_user_id: row.try_get("student_user_id")?,
        student_name: row.try_get("student_name")?,
        card_code: row.try_get("card_code")?,
        status: row.try_get("status")?,
        issued_on: row.try_get("issued_on")?,
        expires_on: row.try_get("expires_on")?,
        expired: row.try_get("expired")?,
        replaced_by_card_id: row.try_get("replaced_by_card_id")?,
        access_event_count: row.try_get("access_event_count")?,
        last_access_at: row.try_get("last_access_at")?,
        note: row.try_get("note")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_card(
    pool: &sqlx::PgPool,
    center_id: &str,
    card_id: &str,
) -> Result<StudentCard, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{CARD_SELECT} WHERE c.id = $1::uuid \
           AND c.center_id = $2::uuid AND c.deleted_at IS NULL"
    )))
    .bind(card_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => card_from_row(&row),
        None => Err(card_not_found()),
    }
}

const EVENT_SELECT: &str = "SELECT e.id::text AS id, \
    e.card_id::text AS card_id, \
    e.student_user_id::text AS student_user_id, \
    u.full_name AS student_name, e.card_code, \
    e.direction, e.result, e.reason, e.gate_label, \
    e.occurred_at::text AS occurred_at, \
    e.created_at::text AS created_at, \
    e.updated_at::text AS updated_at \
    FROM access_events e \
    LEFT JOIN users u ON u.id = e.student_user_id";

fn event_from_row(row: &sqlx::postgres::PgRow) -> Result<AccessEvent, ApiError> {
    Ok(AccessEvent {
        id: row.try_get("id")?,
        card_id: row.try_get("card_id")?,
        student_user_id: row.try_get("student_user_id")?,
        student_name: row.try_get("student_name")?,
        card_code: row.try_get("card_code")?,
        direction: row.try_get("direction")?,
        result: row.try_get("result")?,
        reason: row.try_get("reason")?,
        gate_label: row.try_get("gate_label")?,
        occurred_at: row.try_get("occurred_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_event(
    pool: &sqlx::PgPool,
    center_id: &str,
    event_id: &str,
) -> Result<AccessEvent, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{EVENT_SELECT} WHERE e.id = $1::uuid \
           AND e.center_id = $2::uuid AND e.deleted_at IS NULL"
    )))
    .bind(event_id)
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    event_from_row(&row)
}

/// The named card holder must be a STUDENT of this
/// center; anyone else (including another center's
/// student) answers the same 422.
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

/// Another live active card for this student, optionally
/// ignoring one card (the one being updated/replaced).
async fn other_active_card_exists(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    student_user_id: &str,
    except_card_id: Option<&str>,
) -> Result<bool, ApiError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM student_cards \
           WHERE center_id = $1::uuid \
             AND student_user_id = $2::uuid \
             AND status = 'active' AND deleted_at IS NULL \
             AND ($3::uuid IS NULL OR id <> $3))",
    )
    .bind(center_id)
    .bind(student_user_id)
    .bind(except_card_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(exists)
}

// ---------------------------------------------------------------------
// Endpoints: cards
// ---------------------------------------------------------------------

/// `POST /api/v1/student-cards` — issue one card.
#[utoipa::path(
    post,
    path = "/api/v1/student-cards",
    tag = "student-cards",
    description = "Issue one student card (phase 3, feature 60): studentUserId must be a STUDENT of the center (else 422 STUDENT_CARD_STUDENT_NOT_FOUND), cardCode 1-64 characters of letters/digits/-/_/. stored upper-cased (one live code per center, a duplicate answers 409 STUDENT_CARD_CODE_EXISTS), issuedOn defaults to today in Asia/Ho_Chi_Minh and expiresOn is optional and inclusive. The card starts active; a student who already holds an active card answers 409 STUDENT_CARD_ACTIVE_EXISTS. Requires permission access:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = CreateStudentCardRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Issued; the card", body = Envelope<StudentCard>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_student_card(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateStudentCardRequest>,
) -> Result<(StatusCode, Json<Envelope<StudentCard>>), ApiError> {
    let caller = authorize(&state, &headers, "access:manage", &MANAGER_ROLES).await?;
    let student_user_id = validate_uuid("studentUserId must be a UUID.", &request.student_user_id)?;
    let card_code = validate_card_code(&request.card_code)?;
    let issued_on = match validate_optional_date(
        "issuedOn must be a real date in YYYY-MM-DD form.",
        request.issued_on,
    )? {
        Some(issued_on) => issued_on,
        None => today_hcm(&state.pool).await?,
    };
    let expires_on = validate_optional_date(
        "expiresOn must be a real date in YYYY-MM-DD form.",
        request.expires_on,
    )?;
    let (issued_on, expires_on) = validate_card_dates(issued_on, expires_on)?;
    let note = validate_optional_text("note must be 1-2000 characters.", request.note, 2000)?;
    verify_student(&state.pool, &caller.center_id, &student_user_id).await?;

    let mut tx = state.pool.begin().await?;
    if other_active_card_exists(&mut tx, &caller.center_id, &student_user_id, None).await? {
        return Err(active_card_exists());
    }
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO student_cards \
             (center_id, student_user_id, card_code, status, \
              issued_on, expires_on, note, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, 'active', $4::date, \
                 $5::date, $6, $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&student_user_id)
    .bind(&card_code)
    .bind(&issued_on)
    .bind(expires_on.as_deref())
    .bind(note.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(map_card_unique_error)?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "access.card_issued",
        "student_card",
        &id,
        serde_json::json!({
            "studentUserId": student_user_id,
            "status": "active",
            "hasExpiry": expires_on.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_card(&state.pool, &caller.center_id, &id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/student-cards` — cards, newest issued
/// first.
#[utoipa::path(
    get,
    path = "/api/v1/student-cards",
    tag = "student-cards",
    description = "List student cards of the caller's center (phase 3, feature 60), newest issued first, paginated page/perPage (default 20, max 100), with optional status (active/suspended/lost/replaced), studentId and expired filters and a free-text q search over card code and student name. Each card carries its access-event count and latest access time. Requires permission access:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(ListStudentCardsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of cards with pagination meta", body = Envelope<Vec<StudentCard>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_student_cards(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListStudentCardsQuery>,
) -> Result<Json<Envelope<Vec<StudentCard>>>, ApiError> {
    let caller = authorize(&state, &headers, "access:read", &READER_ROLES).await?;
    let status = validate_optional_choice(
        "status must be active, suspended, lost or replaced.",
        query.status,
        &CARD_STATUSES,
    )?;
    let student_id = validate_optional_uuid("studentId must be a UUID.", query.student_id)?;
    let search = validate_optional_text("q must be at most 200 characters.", query.q, 200)?
        .map(|text| format!("%{}%", text.to_lowercase()));
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM student_cards c \
         LEFT JOIN users u ON u.id = c.student_user_id \
         WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
           AND ($2::text IS NULL OR c.status = $2) \
           AND ($3::uuid IS NULL OR c.student_user_id = $3) \
           AND ($4::boolean IS NULL OR (c.expires_on IS NOT NULL \
                AND c.expires_on < (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date) = $4) \
           AND ($5::text IS NULL \
                OR lower(c.card_code) LIKE $5 \
                OR lower(COALESCE(u.full_name, '')) LIKE $5)",
    )
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(student_id.as_deref())
    .bind(query.expired)
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{CARD_SELECT} \
         WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
           AND ($2::text IS NULL OR c.status = $2) \
           AND ($3::uuid IS NULL OR c.student_user_id = $3) \
           AND ($4::boolean IS NULL OR (c.expires_on IS NOT NULL \
                AND c.expires_on < (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date) = $4) \
           AND ($5::text IS NULL \
                OR lower(c.card_code) LIKE $5 \
                OR lower(COALESCE(u.full_name, '')) LIKE $5) \
         ORDER BY c.issued_on DESC, c.created_at DESC, c.id DESC \
         LIMIT $6 OFFSET $7"
    )))
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(student_id.as_deref())
    .bind(query.expired)
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let cards = rows
        .iter()
        .map(card_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(cards, page_meta(page, per_page, total)))
}

/// `GET /api/v1/student-cards/{id}` — one card.
#[utoipa::path(
    get,
    path = "/api/v1/student-cards/{id}",
    tag = "student-cards",
    description = "Read one student card of the caller's center (phase 3, feature 60) with its expired flag, access-event count and latest access time. A card of another center answers 404 STUDENT_CARD_NOT_FOUND. Requires permission access:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The card", body = Envelope<StudentCard>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_student_card(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<StudentCard>>, ApiError> {
    let caller = authorize(&state, &headers, "access:read", &READER_ROLES).await?;
    let card_id = validate_uuid("card id must be a UUID.", &id)?;
    let card = fetch_card(&state.pool, &caller.center_id, &card_id).await?;
    Ok(Envelope::ok(card))
}

/// `PUT /api/v1/student-cards/{id}` — status, expiry
/// and note; code/student/issued date never change.
#[utoipa::path(
    put,
    path = "/api/v1/student-cards/{id}",
    tag = "student-cards",
    description = "Update one student card (phase 3, feature 60): status active/suspended/lost (active may suspend or be marked lost, suspended may reactivate or be marked lost, a found lost card may reactivate; replaced is terminal, read-only and reached only through the replace flow -- anything else answers 422 STUDENT_CARD_INVALID_TRANSITION), expiresOn (omitted clears the expiry, never before the issued date) and note (omitted clears it). Reactivating while the student holds another active card answers 409 STUDENT_CARD_ACTIVE_EXISTS; another center's card answers 404 STUDENT_CARD_NOT_FOUND. Requires permission access:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = UpdateStudentCardRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated; the card", body = Envelope<StudentCard>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_student_card(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<UpdateStudentCardRequest>,
) -> Result<Json<Envelope<StudentCard>>, ApiError> {
    let caller = authorize(&state, &headers, "access:manage", &MANAGER_ROLES).await?;
    let card_id = validate_uuid("card id must be a UUID.", &id)?;
    let requested_status = validate_optional_choice(
        "status must be active, suspended or lost.",
        request.status,
        &CARD_STATUSES[..3],
    )?;
    let expires_on = validate_optional_date(
        "expiresOn must be a real date in YYYY-MM-DD form.",
        request.expires_on,
    )?;
    let note = validate_optional_text("note must be 1-2000 characters.", request.note, 2000)?;

    let mut tx = state.pool.begin().await?;
    // Lock the card row so the transition check cannot
    // race a replace or another update.
    let row = sqlx::query(
        "SELECT student_user_id::text AS student_user_id, status, \
                issued_on::text AS issued_on \
         FROM student_cards \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&card_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(card_not_found());
    };
    let student_user_id: String = row.try_get("student_user_id")?;
    let current_status: String = row.try_get("status")?;
    let issued_on: String = row.try_get("issued_on")?;
    let next_status = requested_status.unwrap_or_else(|| current_status.clone());
    if !can_transition(&current_status, &next_status) {
        return Err(card_invalid_transition());
    }
    let (_, expires_on) = validate_card_dates(issued_on, expires_on)?;
    if next_status == "active"
        && current_status != "active"
        && other_active_card_exists(&mut tx, &caller.center_id, &student_user_id, Some(&card_id))
            .await?
    {
        return Err(active_card_exists());
    }
    sqlx::query(
        "UPDATE student_cards \
         SET status = $3, expires_on = $4::date, note = $5, \
             updated_by = $6::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&card_id)
    .bind(&caller.center_id)
    .bind(&next_status)
    .bind(expires_on.as_deref())
    .bind(note.as_deref())
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await
    .map_err(map_card_unique_error)?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "access.card_updated",
        "student_card",
        &card_id,
        serde_json::json!({
            "studentUserId": student_user_id,
            "fromStatus": current_status,
            "toStatus": next_status,
            "hasExpiry": expires_on.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_card(&state.pool, &caller.center_id, &card_id).await?;
    Ok(Envelope::ok(updated))
}

/// `POST /api/v1/student-cards/{id}/replace` — issue a
/// replacement and retire the old card atomically.
#[utoipa::path(
    post,
    path = "/api/v1/student-cards/{id}/replace",
    tag = "student-cards",
    description = "Replace one student card (phase 3, feature 60): issues a new active card for the same student with a fresh cardCode (one live code per center, a duplicate answers 409 STUDENT_CARD_CODE_EXISTS; issuedOn defaults to today in Asia/Ho_Chi_Minh, expiresOn omitted means no expiry and the old expiry is not inherited) and marks the old card replaced with a link to its replacement, all in one transaction under the old card's row lock. Replacing an already replaced card answers 422 STUDENT_CARD_INVALID_TRANSITION; replacing a suspended/lost card while the student holds another active card answers 409 STUDENT_CARD_ACTIVE_EXISTS; another center's card answers 404 STUDENT_CARD_NOT_FOUND. The old code stays reserved and its later checks are denied as card_replaced. Requires permission access:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = ReplaceStudentCardRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Issued; the replacement card", body = Envelope<StudentCard>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn replace_student_card(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<ReplaceStudentCardRequest>,
) -> Result<(StatusCode, Json<Envelope<StudentCard>>), ApiError> {
    let caller = authorize(&state, &headers, "access:manage", &MANAGER_ROLES).await?;
    let card_id = validate_uuid("card id must be a UUID.", &id)?;
    let card_code = validate_card_code(&request.card_code)?;
    let issued_on = match validate_optional_date(
        "issuedOn must be a real date in YYYY-MM-DD form.",
        request.issued_on,
    )? {
        Some(issued_on) => issued_on,
        None => today_hcm(&state.pool).await?,
    };
    let expires_on = validate_optional_date(
        "expiresOn must be a real date in YYYY-MM-DD form.",
        request.expires_on,
    )?;
    let (issued_on, expires_on) = validate_card_dates(issued_on, expires_on)?;
    let note = validate_optional_text("note must be 1-2000 characters.", request.note, 2000)?;

    let mut tx = state.pool.begin().await?;
    let row = sqlx::query(
        "SELECT student_user_id::text AS student_user_id, status \
         FROM student_cards \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&card_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(card_not_found());
    };
    let student_user_id: String = row.try_get("student_user_id")?;
    let current_status: String = row.try_get("status")?;
    if current_status == "replaced" {
        return Err(card_invalid_transition());
    }
    if other_active_card_exists(&mut tx, &caller.center_id, &student_user_id, Some(&card_id))
        .await?
    {
        return Err(active_card_exists());
    }
    // Retire the old card first so the one-active-card
    // index never sees two active cards; the link to
    // the replacement is filled in below, still inside
    // this transaction (the CHECK pairing status and
    // link is checked at commit only through the final
    // row state, so stage it via suspended when the
    // old card is active).
    if current_status == "active" {
        sqlx::query(
            "UPDATE student_cards \
             SET status = 'suspended', updated_at = now() \
             WHERE id = $1::uuid AND center_id = $2::uuid",
        )
        .bind(&card_id)
        .bind(&caller.center_id)
        .execute(&mut *tx)
        .await?;
    }
    let new_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO student_cards \
             (center_id, student_user_id, card_code, status, \
              issued_on, expires_on, note, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, 'active', $4::date, \
                 $5::date, $6, $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&student_user_id)
    .bind(&card_code)
    .bind(&issued_on)
    .bind(expires_on.as_deref())
    .bind(note.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(map_card_unique_error)?;
    sqlx::query(
        "UPDATE student_cards \
         SET status = 'replaced', replaced_by_card_id = $3::uuid, \
             updated_by = $4::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&card_id)
    .bind(&caller.center_id)
    .bind(&new_id)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "access.card_replaced",
        "student_card",
        &card_id,
        serde_json::json!({
            "studentUserId": student_user_id,
            "fromStatus": current_status,
            "replacementCardId": new_id,
        }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_card(&state.pool, &caller.center_id, &new_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

// ---------------------------------------------------------------------
// Endpoints: access events
// ---------------------------------------------------------------------

/// `POST /api/v1/access-events` — check one presented
/// card and log the decision, granted or denied.
#[utoipa::path(
    post,
    path = "/api/v1/access-events",
    tag = "student-cards",
    description = "Record one entry/exit access check by card code (phase 3, feature 60): direction entry/exit, optional gateLabel naming the door or desk. The decision is computed server-side in Asia/Ho_Chi_Minh (issued/expiry dates inclusive, status judged before dates) and always written to the append-only log with HTTP 201 -- granted, or denied with reason unknown_card, card_suspended, card_lost, card_replaced, card_expired or card_not_yet_valid; an unknown code keeps only the attempted code snapshot and never leaks another center's cards. The event is not class attendance. Requires permission access:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = CreateAccessEventRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded; the access event with its granted/denied decision", body = Envelope<AccessEvent>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_access_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateAccessEventRequest>,
) -> Result<(StatusCode, Json<Envelope<AccessEvent>>), ApiError> {
    let caller = authorize(&state, &headers, "access:manage", &MANAGER_ROLES).await?;
    let card_code = validate_card_code(&request.card_code)?;
    let direction = validate_choice(
        "direction must be entry or exit.",
        Some(request.direction),
        &DIRECTIONS,
        "entry",
    )?;
    let gate_label = validate_optional_text(
        "gateLabel must be 1-100 characters.",
        request.gate_label,
        100,
    )?;

    let mut tx = state.pool.begin().await?;
    // Lock the presented card (when known) so the
    // decision cannot race a suspend/replace.
    let card_row = sqlx::query(
        "SELECT id::text AS id, \
                student_user_id::text AS student_user_id, status, \
                issued_on::text AS issued_on, \
                expires_on::text AS expires_on, \
                (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date::text AS today \
         FROM student_cards \
         WHERE center_id = $1::uuid AND lower(card_code) = lower($2) \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&caller.center_id)
    .bind(&card_code)
    .fetch_optional(&mut *tx)
    .await?;
    let (card_id, student_user_id, result, reason) = match &card_row {
        Some(row) => {
            let status: String = row.try_get("status")?;
            let issued_on: String = row.try_get("issued_on")?;
            let expires_on: Option<String> = row.try_get("expires_on")?;
            let today: String = row.try_get("today")?;
            let (result, reason) =
                access_decision(&status, &issued_on, expires_on.as_deref(), &today);
            (
                Some(row.try_get::<String, _>("id")?),
                Some(row.try_get::<String, _>("student_user_id")?),
                result,
                reason,
            )
        }
        None => (None, None, "denied", "unknown_card"),
    };
    let event_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO access_events \
             (center_id, card_id, student_user_id, card_code, \
              direction, result, reason, gate_label, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, $7, $8, \
                 $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(card_id.as_deref())
    .bind(student_user_id.as_deref())
    .bind(&card_code)
    .bind(&direction)
    .bind(result)
    .bind(reason)
    .bind(gate_label.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "access.check_recorded",
        "access_event",
        &event_id,
        serde_json::json!({
            "cardId": card_id,
            "studentUserId": student_user_id,
            "direction": direction,
            "result": result,
            "reason": reason,
        }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_event(&state.pool, &caller.center_id, &event_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// Shared event-list query for the center log and one
/// card's log.
#[expect(
    clippy::too_many_arguments,
    reason = "one paginated log query, filters grouped by the caller"
)]
async fn list_events(
    pool: &sqlx::PgPool,
    center_id: &str,
    direction: Option<&str>,
    result: Option<&str>,
    reason: Option<&str>,
    student_id: Option<&str>,
    card_id: Option<&str>,
    date: Option<&str>,
    page: i64,
    per_page: i64,
) -> Result<Json<Envelope<Vec<AccessEvent>>>, ApiError> {
    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM access_events e \
         WHERE e.center_id = $1::uuid AND e.deleted_at IS NULL \
           AND ($2::text IS NULL OR e.direction = $2) \
           AND ($3::text IS NULL OR e.result = $3) \
           AND ($4::text IS NULL OR e.reason = $4) \
           AND ($5::uuid IS NULL OR e.student_user_id = $5) \
           AND ($6::uuid IS NULL OR e.card_id = $6) \
           AND ($7::date IS NULL OR (e.occurred_at \
                AT TIME ZONE 'Asia/Ho_Chi_Minh')::date = $7)",
    )
    .bind(center_id)
    .bind(direction)
    .bind(result)
    .bind(reason)
    .bind(student_id)
    .bind(card_id)
    .bind(date)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{EVENT_SELECT} \
         WHERE e.center_id = $1::uuid AND e.deleted_at IS NULL \
           AND ($2::text IS NULL OR e.direction = $2) \
           AND ($3::text IS NULL OR e.result = $3) \
           AND ($4::text IS NULL OR e.reason = $4) \
           AND ($5::uuid IS NULL OR e.student_user_id = $5) \
           AND ($6::uuid IS NULL OR e.card_id = $6) \
           AND ($7::date IS NULL OR (e.occurred_at \
                AT TIME ZONE 'Asia/Ho_Chi_Minh')::date = $7) \
         ORDER BY e.occurred_at DESC, e.id DESC \
         LIMIT $8 OFFSET $9"
    )))
    .bind(center_id)
    .bind(direction)
    .bind(result)
    .bind(reason)
    .bind(student_id)
    .bind(card_id)
    .bind(date)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(pool)
    .await?;
    let events = rows
        .iter()
        .map(event_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(events, page_meta(page, per_page, total)))
}

struct ValidatedEventQuery {
    direction: Option<String>,
    result: Option<String>,
    reason: Option<String>,
    student_id: Option<String>,
    card_id: Option<String>,
    date: Option<String>,
    page: i64,
    per_page: i64,
}

fn validate_event_query(query: ListAccessEventsQuery) -> Result<ValidatedEventQuery, ApiError> {
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    Ok(ValidatedEventQuery {
        direction: validate_optional_choice(
            "direction must be entry or exit.",
            query.direction,
            &DIRECTIONS,
        )?,
        result: validate_optional_choice(
            "result must be granted or denied.",
            query.result,
            &RESULTS,
        )?,
        reason: validate_optional_choice(
            "reason must be granted, unknown_card, card_suspended, card_lost, \
             card_replaced, card_expired or card_not_yet_valid.",
            query.reason,
            &REASONS,
        )?,
        student_id: validate_optional_uuid("studentId must be a UUID.", query.student_id)?,
        card_id: validate_optional_uuid("cardId must be a UUID.", query.card_id)?,
        date: validate_optional_date("date must be a real date in YYYY-MM-DD form.", query.date)?,
        page,
        per_page,
    })
}

/// `GET /api/v1/access-events` — the center log,
/// newest first.
#[utoipa::path(
    get,
    path = "/api/v1/access-events",
    tag = "student-cards",
    description = "List access events of the caller's center (phase 3, feature 60), newest first, paginated page/perPage (default 20, max 100), with optional direction, result, reason, studentId, cardId and date (Asia/Ho_Chi_Minh) filters; denied and unknown-card attempts are included. Requires permission access:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(ListAccessEventsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of access events with pagination meta", body = Envelope<Vec<AccessEvent>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_access_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListAccessEventsQuery>,
) -> Result<Json<Envelope<Vec<AccessEvent>>>, ApiError> {
    let caller = authorize(&state, &headers, "access:read", &READER_ROLES).await?;
    let query = validate_event_query(query)?;
    list_events(
        &state.pool,
        &caller.center_id,
        query.direction.as_deref(),
        query.result.as_deref(),
        query.reason.as_deref(),
        query.student_id.as_deref(),
        query.card_id.as_deref(),
        query.date.as_deref(),
        query.page,
        query.per_page,
    )
    .await
}

/// `GET /api/v1/student-cards/{id}/access-events` — one
/// card's log, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/student-cards/{id}/access-events",
    tag = "student-cards",
    description = "List one card's access events (phase 3, feature 60), newest first, paginated page/perPage (default 20, max 100), with the same direction/result/reason/date filters as the center log. Another center's card answers 404 STUDENT_CARD_NOT_FOUND. Requires permission access:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(ListAccessEventsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of access events with pagination meta", body = Envelope<Vec<AccessEvent>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_student_card_access_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<ListAccessEventsQuery>,
) -> Result<Json<Envelope<Vec<AccessEvent>>>, ApiError> {
    let caller = authorize(&state, &headers, "access:read", &READER_ROLES).await?;
    let card_id = validate_uuid("card id must be a UUID.", &id)?;
    fetch_card(&state.pool, &caller.center_id, &card_id).await?;
    let query = validate_event_query(query)?;
    list_events(
        &state.pool,
        &caller.center_id,
        query.direction.as_deref(),
        query.result.as_deref(),
        query.reason.as_deref(),
        query.student_id.as_deref(),
        Some(&card_id),
        query.date.as_deref(),
        query.page,
        query.per_page,
    )
    .await
}

// ---------------------------------------------------------------------
// Endpoints: summary
// ---------------------------------------------------------------------

/// `GET /api/v1/student-cards/summary` — the
/// whole-center roll-up.
#[utoipa::path(
    get,
    path = "/api/v1/student-cards/summary",
    tag = "student-cards",
    description = "Whole-center student-card and access summary (phase 3, feature 60): total cards with zero-filled counts for all four statuses, active cards already past expiry, students holding an active card, and today's (Asia/Ho_Chi_Minh) granted entries, granted exits, denied checks and unknown-card attempts plus the all-time event count. Requires permission access:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The access summary", body = Envelope<AccessSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn access_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<AccessSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "access:read", &READER_ROLES).await?;

    let card_row = sqlx::query(
        "SELECT count(*) AS total_cards, \
                count(*) FILTER (WHERE status = 'active' \
                    AND expires_on IS NOT NULL \
                    AND expires_on < (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date) \
                    AS expired_active_count, \
                count(DISTINCT student_user_id) \
                    FILTER (WHERE status = 'active') \
                    AS students_with_active_card, \
                (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date::text AS today, \
                now()::text AS generated_at \
         FROM student_cards \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    let status_rows = sqlx::query(
        "SELECT status, count(*) AS count FROM student_cards \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
         GROUP BY status",
    )
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?;
    let mut by_status_rows: Vec<(String, i64)> = Vec::new();
    for row in &status_rows {
        by_status_rows.push((row.try_get("status")?, row.try_get("count")?));
    }
    let event_row = sqlx::query(
        "SELECT count(*) AS total_events, \
                count(*) FILTER (WHERE today AND result = 'granted' \
                    AND direction = 'entry') AS today_entries, \
                count(*) FILTER (WHERE today AND result = 'granted' \
                    AND direction = 'exit') AS today_exits, \
                count(*) FILTER (WHERE today AND result = 'denied') \
                    AS today_denied, \
                count(*) FILTER (WHERE today AND reason = 'unknown_card') \
                    AS today_unknown \
         FROM (SELECT result, direction, reason, \
                      (occurred_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date \
                          = (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date \
                          AS today \
               FROM access_events \
               WHERE center_id = $1::uuid AND deleted_at IS NULL) events",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;

    Ok(Envelope::ok(AccessSummary {
        date: card_row.try_get("today")?,
        total_cards: card_row.try_get("total_cards")?,
        by_status: zero_fill_statuses(&by_status_rows),
        expired_active_count: card_row.try_get("expired_active_count")?,
        students_with_active_card: card_row.try_get("students_with_active_card")?,
        today_granted_entries: event_row.try_get("today_entries")?,
        today_granted_exits: event_row.try_get("today_exits")?,
        today_denied: event_row.try_get("today_denied")?,
        today_unknown_card: event_row.try_get("today_unknown")?,
        total_access_events: event_row.try_get("total_events")?,
        generated_at: card_row.try_get("generated_at")?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_code_is_normalized_and_shape_checked() {
        assert_eq!(validate_card_code(" hv-01.a ").unwrap(), "HV-01.A");
        assert!(validate_card_code("").is_err());
        assert!(validate_card_code("hv 01").is_err());
        assert!(validate_card_code("thẻ-01").is_err());
        assert!(validate_card_code(&"A".repeat(65)).is_err());
    }

    #[test]
    fn dates_are_real_calendar_dates() {
        assert_eq!(validate_date("x", "2028-02-29").unwrap(), "2028-02-29");
        assert!(validate_date("x", "2026-02-29").is_err());
        assert!(validate_date("x", "2026-13-01").is_err());
        assert!(validate_date("x", "2026-04-31").is_err());
        assert!(validate_date("x", "19/12/2026").is_err());
        assert!(validate_date("x", "2026-1-01").is_err());
        assert!(
            validate_card_dates("2026-12-19".to_string(), Some("2026-12-19".to_string())).is_ok()
        );
        assert!(
            validate_card_dates("2026-12-19".to_string(), Some("2026-12-18".to_string())).is_err()
        );
        assert!(validate_card_dates("2026-12-19".to_string(), None).is_ok());
    }

    #[test]
    fn card_lifecycle_transitions_are_closed() {
        assert!(can_transition("active", "suspended"));
        assert!(can_transition("active", "lost"));
        assert!(can_transition("active", "active"));
        assert!(can_transition("suspended", "active"));
        assert!(can_transition("suspended", "lost"));
        assert!(can_transition("lost", "active"));
        assert!(!can_transition("lost", "suspended"));
        assert!(!can_transition("active", "replaced"));
        assert!(!can_transition("replaced", "active"));
        assert!(!can_transition("replaced", "replaced"));
    }

    #[test]
    fn access_decision_judges_status_before_dates() {
        let today = "2026-12-19";
        assert_eq!(
            access_decision("active", "2026-01-01", None, today),
            ("granted", "granted")
        );
        // Issued and expiry dates are inclusive.
        assert_eq!(
            access_decision("active", today, Some(today), today),
            ("granted", "granted")
        );
        assert_eq!(
            access_decision("active", "2026-12-20", None, today),
            ("denied", "card_not_yet_valid")
        );
        assert_eq!(
            access_decision("active", "2026-01-01", Some("2026-12-18"), today),
            ("denied", "card_expired")
        );
        assert_eq!(
            access_decision("suspended", "2026-01-01", Some("2026-12-18"), today),
            ("denied", "card_suspended")
        );
        assert_eq!(
            access_decision("lost", "2026-01-01", None, today),
            ("denied", "card_lost")
        );
        assert_eq!(
            access_decision("replaced", "2026-01-01", None, today),
            ("denied", "card_replaced")
        );
    }

    #[test]
    fn status_summary_zero_fills() {
        let counts = zero_fill_statuses(&[("active".to_string(), 12), ("lost".to_string(), 2)]);
        assert_eq!(counts.len(), 4);
        assert_eq!(counts[0].status, "active");
        assert_eq!(counts[0].count, 12);
        assert_eq!(counts[1].status, "suspended");
        assert_eq!(counts[1].count, 0);
        assert_eq!(counts[3].status, "replaced");
    }

    #[test]
    fn event_query_filters_are_closed_lists() {
        let query = |direction: Option<&str>, reason: Option<&str>, date: Option<&str>| {
            ListAccessEventsQuery {
                page: None,
                per_page: None,
                direction: direction.map(str::to_string),
                result: None,
                reason: reason.map(str::to_string),
                student_id: None,
                card_id: None,
                date: date.map(str::to_string),
            }
        };
        assert!(validate_event_query(query(Some("entry"), Some("unknown_card"), None)).is_ok());
        assert!(validate_event_query(query(Some("sideways"), None, None)).is_err());
        assert!(validate_event_query(query(None, Some("blocked"), None)).is_err());
        assert!(validate_event_query(query(None, None, Some("2026-02-30"))).is_err());
    }
}
