//! HTTP handlers for the course store checkout and `VietQR`
//! payment (phase 8, issue #12, FR-CRS-01..04, FR-DISC-02).
//!
//! A student enrolls into a free published course in one
//! click (`POST /courses/{id}/enroll`), or checks out a
//! paid published course (`POST /courses/{id}/checkout`):
//! the server prices the order from the listed tuition
//! (client-sent amounts are never trusted), optionally
//! redeems one discount code in the same transaction
//! (migration 0048, redemption reference = order code, so
//! the last use of a code cannot be spent twice), snapshots
//! the amounts and the beneficiary bank account, and
//! returns a dynamic `VietQR` `Napas247` payload whose amount
//! is the exact final amount and whose transfer content
//! carries the unique order code (`LMS CRS...`). A parent
//! acts for a linked child, front-desk staff
//! (`SUPER_ADMIN`/`CLASS_COORDINATOR`) name the student.
//! One live pending order per student and course plus an
//! optional `Idempotency-Key` stop a double click from
//! creating two orders; a checkout that finds a pending
//! order returns that order instead. A 100% discount
//! settles the order immediately and activates access
//! without a transfer.
//!
//! `POST /webhooks/payment` is the Casso balance-change
//! webhook (ADR-0011): no user session, authenticated by
//! the configured shared secret (`Secure-Token` header, or
//! an HMAC-SHA256 `X-Signature` over the raw body), checked
//! in constant time before any JSON parsing. Each provider
//! transaction is recorded once in the immutable
//! `payment_webhook_events` log (unique provider
//! transaction id), so a replay answers idempotent success
//! without activating twice. Activation requires the exact
//! final amount, the order code in the transfer content
//! and a still-payable order; a wrong amount, an expired
//! order or an unknown code is recorded for reconciliation
//! and never activates. The order row is locked and the
//! `pending -> paid` transition is conditional inside one
//! transaction with the course enrollment insert and the
//! audit entry (external-integrations.md 2.2/2.3).
//!
//! Explicit assumptions pending the owner's decision: one
//! beneficiary bank account per deployment from the
//! environment (not per center yet), a 30-minute default
//! order TTL applied lazily on read/checkout/webhook (no
//! background expiry job yet), a discount use spent on an
//! order that expires unpaid is not restored automatically,
//! the Casso payload shape follows its documented v2
//! webhook (`{ error, data: [...] }`), a present
//! `bank_sub_acc_id` must equal the configured account
//! (virtual accounts are not supported yet), and refunds,
//! receipt email and in-app welcome notifications are later
//! slices. Without payment configuration, paid checkout
//! and the webhook answer `503 PAYMENT_NOT_CONFIGURED` and
//! free enrollment still works.
//!
//! Scope mirrors the earlier slices: the caller's
//! `center_id` scopes every row, platform accounts are
//! refused, and an order or course outside the caller's
//! scope answers the same not-found as a missing one.
//! `TEACHER`, `TA`, `EXAMINER` and `PLATFORM_ADMIN` receive
//! neither `payments:create` nor `payments:read` (RBAC
//! matrix 3.7).

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::auth::token::constant_time_eq;
use crate::modules::discounts::handler::{
    evaluate_discount, normalize_code, rejection_error, stored_from_row, verify_student,
    STORED_COLUMNS,
};
use crate::modules::teacher::handler::{
    audit_tx, caller_roles, has_role, permission_denied, require_center,
};

/// Roles that enroll or check out (RBAC matrix 3.7,
/// `payments:create`): front desk naming the student, the
/// student themself, or a parent for a linked child.
pub(crate) const CREATE_ROLES: [&str; 4] =
    ["SUPER_ADMIN", "CLASS_COORDINATOR", "STUDENT", "PARENT"];
/// Roles that read orders and course enrollments
/// (`payments:read` adds the academic manager).
pub(crate) const READ_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "STUDENT",
    "PARENT",
];
/// Staff roles that read every order of the center and name
/// any student; everyone else is narrowed to themself or a
/// linked child.
pub(crate) const STAFF_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Staff roles that may create an order for a named student.
const CREATE_STAFF_ROLES: [&str; 2] = ["SUPER_ADMIN", "CLASS_COORDINATOR"];

pub(crate) const ORDER_STATUSES: [&str; 4] = ["pending", "paid", "expired", "cancelled"];
pub(crate) const MAX_IDEMPOTENCY_KEY_CHARS: usize = 100;
/// Crockford-style base32 alphabet (no I, L, O, U), shared
/// with certificate codes: unambiguous in transfer content.
const CODE_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// Random suffix length of an order code; 10 base32
/// characters carry 50 bits of entropy, so order codes in
/// transfer content cannot be probed by enumeration.
const ORDER_CODE_SUFFIX_CHARS: usize = 10;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Enroll into a free course. A student omits `studentId`
/// (or names themself), a parent names a linked child,
/// front-desk staff name the student.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EnrollCourseRequest {
    pub student_id: Option<String>,
}

/// Check out a paid course. Amounts are computed by the
/// server from the listed tuition and the optional
/// `discountCode`; the client never states a price.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutCourseRequest {
    pub student_id: Option<String>,
    /// Optional discount code; one code per order, redeemed
    /// atomically with order creation.
    pub discount_code: Option<String>,
}

/// One course enrollment: access to a course granted by a
/// free one-click enrollment (`source = free`, `orderId`
/// null) or by a paid order (`source = paid`).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CourseEnrollment {
    pub id: String,
    pub course_id: String,
    pub course_code: String,
    pub course_name: String,
    pub student_id: String,
    pub student_name: String,
    /// `free` or `paid`.
    pub source: String,
    pub order_id: Option<String>,
    /// `active`, `withdrawn` or `completed`.
    pub status: String,
    pub enrolled_at: String,
    pub created_at: String,
}

/// One course order with its server-computed amount
/// snapshot. While `pending`, `vietqrPayload` is the
/// dynamic `Napas247` EMV payload (exact `finalAmountVnd`,
/// transfer content carrying the order code) and the bank
/// fields name the beneficiary account to transfer to.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CourseOrder {
    pub id: String,
    /// Unique order code, also inside `transferContent`.
    pub order_code: String,
    pub course_id: String,
    pub course_code: String,
    pub course_name: String,
    pub student_id: String,
    pub student_name: String,
    /// `pending`, `paid`, `expired` or `cancelled`.
    pub status: String,
    pub list_amount_vnd: i64,
    pub discount_code: Option<String>,
    pub discount_amount_vnd: i64,
    pub final_amount_vnd: i64,
    pub transfer_content: String,
    pub bank_bin: Option<String>,
    pub bank_account_number: Option<String>,
    pub bank_account_name: Option<String>,
    /// Dynamic `VietQR` payload while pending; null once the
    /// order is paid, expired or settled by a 100% discount.
    pub vietqr_payload: Option<String>,
    pub expires_at: String,
    pub paid_at: Option<String>,
    pub created_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCourseOrdersQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `pending`, `paid`, `expired` or `cancelled`.
    pub status: Option<String>,
    /// Staff only: narrow to one student of the center. A
    /// student always sees only their own orders, a parent
    /// only linked children's.
    pub student_id: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCourseEnrollmentsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Staff only: narrow to one student of the center.
    pub student_id: Option<String>,
}

/// Outcome of one provider transaction inside a webhook
/// delivery. `matched` activated the order; every other
/// outcome was recorded for reconciliation and activated
/// nothing. `duplicate` means the transaction was already
/// recorded and this delivery changed nothing.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PaymentWebhookResult {
    pub provider_transaction_id: String,
    pub outcome: String,
    pub order_code: Option<String>,
}

/// Acknowledgement of one webhook delivery; always 200
/// after authentication so the provider stops retrying,
/// with per-transaction outcomes for reconciliation.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PaymentWebhookAck {
    pub received: usize,
    pub results: Vec<PaymentWebhookResult>,
}

// ---------------------------------------------------------------------
// Pure helpers: order codes, VietQR payload, webhook parsing
// ---------------------------------------------------------------------

/// Builds an order code `CRS` + 10 base32 characters from
/// entropy bytes (256 is a multiple of 32, so the mapping
/// is unbiased), mirroring certificate codes.
#[cfg(test)]
fn order_code(entropy: &[u8; ORDER_CODE_SUFFIX_CHARS]) -> String {
    prefixed_order_code("CRS", entropy)
}

/// Builds an order code with the given three-letter prefix
/// (`CRS` course orders, `PCK` practice-pack orders,
/// feature 99) plus 10 base32 characters from entropy
/// bytes; the prefix is how the payment webhook tells the
/// two order kinds apart from transfer content alone.
pub(crate) fn prefixed_order_code(prefix: &str, entropy: &[u8; ORDER_CODE_SUFFIX_CHARS]) -> String {
    let suffix: String = entropy
        .iter()
        .map(|byte| char::from(CODE_ALPHABET[usize::from(byte % 32)]))
        .collect();
    format!("{prefix}{suffix}")
}

fn fresh_order_code() -> String {
    fresh_prefixed_order_code("CRS")
}

pub(crate) fn fresh_prefixed_order_code(prefix: &str) -> String {
    let entropy = *uuid::Uuid::new_v4().as_bytes();
    let mut suffix_entropy = [0u8; ORDER_CODE_SUFFIX_CHARS];
    suffix_entropy.copy_from_slice(&entropy[..ORDER_CODE_SUFFIX_CHARS]);
    prefixed_order_code(prefix, &suffix_entropy)
}

/// Transfer content the payer's bank app pre-fills; the
/// order code inside it is how the webhook finds the order.
pub(crate) fn transfer_content(order_code: &str) -> String {
    format!("LMS {order_code}")
}

/// Extracts an order code from free-form transfer content:
/// banks may add prefixes, lowercase or strip spaces, so
/// the content is upper-cased and scanned for `CRS`
/// followed by 10 code-alphabet characters.
fn extract_order_code(description: &str) -> Option<String> {
    extract_prefixed_code(description, "CRS")
}

/// Extracts an order code with the given prefix from
/// free-form transfer content, with the same bank-mangling
/// tolerance as course order codes.
pub(crate) fn extract_prefixed_code(description: &str, prefix: &str) -> Option<String> {
    let upper = description.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    let mut start = 0;
    while let Some(found) = upper[start..].find(prefix) {
        let at = start + found;
        let suffix = &bytes[at + prefix.len()..];
        if suffix.len() >= ORDER_CODE_SUFFIX_CHARS
            && suffix[..ORDER_CODE_SUFFIX_CHARS]
                .iter()
                .all(|byte| CODE_ALPHABET.contains(byte))
        {
            return Some(upper[at..at + prefix.len() + ORDER_CODE_SUFFIX_CHARS].to_string());
        }
        start = at + prefix.len();
    }
    None
}

/// One EMV TLV field: two-digit tag, two-digit length.
fn tlv(tag: &str, value: &str) -> String {
    format!("{tag}{:02}{value}", value.len())
}

/// CRC-16/CCITT-FALSE (polynomial 0x1021, initial 0xFFFF),
/// the checksum closing every EMV QR payload.
fn crc16_ccitt_false(data: &str) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for byte in data.bytes() {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Builds a dynamic `VietQR` `Napas247` payload: beneficiary
/// bank BIN and account, exact integer-VND amount and the
/// transfer content as the EMV purpose of transaction.
/// Service code `QRIBFTTA` is a transfer to an account.
pub(crate) fn vietqr_payload(
    bank_bin: &str,
    account_number: &str,
    amount_vnd: i64,
    content: &str,
) -> String {
    let beneficiary = format!("{}{}", tlv("00", bank_bin), tlv("01", account_number));
    let merchant_account = format!(
        "{}{}{}",
        tlv("00", "A000000727"),
        tlv("01", &beneficiary),
        tlv("02", "QRIBFTTA")
    );
    let payload = format!(
        "{}{}{}{}{}{}{}6304",
        tlv("00", "01"),
        // Dynamic QR: amount and content are fixed per order.
        tlv("01", "12"),
        tlv("38", &merchant_account),
        tlv("53", "704"),
        tlv("54", &amount_vnd.to_string()),
        tlv("58", "VN"),
        tlv("62", &tlv("08", content)),
    );
    format!("{payload}{:04X}", crc16_ccitt_false(&payload))
}

/// HMAC-SHA256 hex digest (RFC 2104) over the raw body,
/// built on the `sha2` digest already in the tree: the
/// `hmac` crate version pinned for TOTP (HMAC-SHA1) does
/// not accept the current `sha2` major, and one small
/// well-specified construction beats a dependency bump
/// inside a payment slice.
fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    const BLOCK: usize = 64;
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        key_block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let inner_pad: Vec<u8> = key_block.iter().map(|byte| byte ^ 0x36).collect();
    let outer_pad: Vec<u8> = key_block.iter().map(|byte| byte ^ 0x5c).collect();
    let mut inner = Sha256::new();
    inner.update(&inner_pad);
    inner.update(message);
    let mut outer = Sha256::new();
    outer.update(&outer_pad);
    outer.update(inner.finalize());
    outer
        .finalize()
        .iter()
        .fold(String::new(), |mut hex, byte| {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// Verifies a webhook delivery against the configured
/// secret: either the Casso `Secure-Token` header carrying
/// the secret itself, or an `X-Signature` HMAC-SHA256 hex
/// digest of the raw body (optionally `sha256=` prefixed).
/// Both comparisons are constant-time and run on the raw
/// body before any JSON parsing (external-integrations
/// 2.2). A delivery presenting neither, or a wrong value,
/// is refused.
fn webhook_authenticated(headers: &HeaderMap, raw_body: &[u8], secret: &str) -> bool {
    if let Some(token) = headers
        .get("secure-token")
        .and_then(|value| value.to_str().ok())
    {
        if constant_time_eq(token.trim(), secret) {
            return true;
        }
    }
    if let Some(signature) = headers
        .get("x-signature")
        .and_then(|value| value.to_str().ok())
    {
        let presented = signature
            .trim()
            .strip_prefix("sha256=")
            .unwrap_or_else(|| signature.trim())
            .to_ascii_lowercase();
        let expected = hmac_sha256_hex(secret.as_bytes(), raw_body);
        if constant_time_eq(&presented, &expected) {
            return true;
        }
    }
    false
}

/// One provider transaction normalized from a Casso
/// webhook payload; business logic never sees the raw
/// provider shape beyond this adapter boundary.
pub(crate) struct ProviderTransaction {
    pub(crate) transaction_id: String,
    pub(crate) amount_vnd: i64,
    pub(crate) description: String,
    /// Beneficiary account the provider reports, when it
    /// reports one (`bank_sub_acc_id` / `subAccId`).
    pub(crate) beneficiary_account: Option<String>,
    pub(crate) raw: serde_json::Value,
}

/// Parses a Casso v2 webhook body
/// (`{ error, data: [transaction, ...] }`); a bare
/// transaction object is also accepted so a provider shape
/// change degrades to reconciliation rows, not lost money.
/// Amounts must be integer VND: a fractional or missing
/// amount rejects the whole delivery as malformed instead
/// of guessing.
fn parse_webhook_transactions(raw_body: &[u8]) -> Result<Vec<ProviderTransaction>, ApiError> {
    let malformed = || ApiError::validation("webhook payload must be a Casso transaction batch.");
    // Bound the authenticated payload before deserializing it: a batch
    // holds at most 100 transactions, so anything larger is malformed
    // for this endpoint regardless of provider shape changes.
    if raw_body.len() > 256 * 1024 {
        return Err(malformed());
    }
    let value: serde_json::Value = serde_json::from_slice(raw_body).map_err(|_| malformed())?;
    let items: Vec<serde_json::Value> = match value.get("data") {
        Some(serde_json::Value::Array(items)) => items.clone(),
        None if value.is_object() => vec![value],
        Some(_) | None => return Err(malformed()),
    };
    if items.is_empty() || items.len() > 100 {
        return Err(malformed());
    }
    let mut transactions = Vec::with_capacity(items.len());
    for item in items {
        let provider_transaction_id = match item.get("id").or_else(|| item.get("tid")) {
            Some(serde_json::Value::String(id)) if !id.trim().is_empty() => id.trim().to_string(),
            Some(serde_json::Value::Number(id)) => id.to_string(),
            _ => return Err(malformed()),
        };
        if provider_transaction_id.chars().count() > 100 {
            return Err(malformed());
        }
        let amount_vnd = item
            .get("amount")
            .and_then(serde_json::Value::as_i64)
            .ok_or_else(malformed)?;
        let description = item
            .get("description")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let beneficiary_account = item
            .get("bank_sub_acc_id")
            .or_else(|| item.get("subAccId"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        transactions.push(ProviderTransaction {
            transaction_id: provider_transaction_id,
            amount_vnd,
            description,
            beneficiary_account,
            raw: item,
        });
    }
    Ok(transactions)
}

/// Why a transaction does not activate its order; `Matched`
/// is the only activating decision. Kept pure so every
/// money rule is unit-tested without a database.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum WebhookDecision {
    Matched,
    AmountMismatch,
    AccountMismatch,
    OrderNotFound,
    OrderExpired,
    AlreadyPaid,
    IgnoredNonPositive,
}

impl WebhookDecision {
    pub(crate) fn outcome(self) -> &'static str {
        match self {
            Self::Matched => "matched",
            Self::AmountMismatch => "amount_mismatch",
            Self::AccountMismatch => "account_mismatch",
            Self::OrderNotFound => "order_not_found",
            Self::OrderExpired => "order_expired",
            Self::AlreadyPaid => "already_paid",
            Self::IgnoredNonPositive => "ignored_non_positive",
        }
    }
}

/// Facts about the order a transaction names, when it names
/// one; `payable` already folds status and expiry together
/// (a pending order past its TTL is not payable).
pub(crate) struct OrderFacts {
    pub(crate) status: String,
    pub(crate) payable: bool,
    pub(crate) final_amount_vnd: i64,
    pub(crate) bank_account_number: Option<String>,
}

pub(crate) fn decide_webhook(
    amount_vnd: i64,
    beneficiary_account: Option<&str>,
    order: Option<&OrderFacts>,
) -> WebhookDecision {
    if amount_vnd <= 0 {
        return WebhookDecision::IgnoredNonPositive;
    }
    let Some(order) = order else {
        return WebhookDecision::OrderNotFound;
    };
    if order.status == "paid" {
        return WebhookDecision::AlreadyPaid;
    }
    if !order.payable {
        return WebhookDecision::OrderExpired;
    }
    if let (Some(reported), Some(expected)) =
        (beneficiary_account, order.bank_account_number.as_deref())
    {
        if reported != expected {
            return WebhookDecision::AccountMismatch;
        }
    }
    if amount_vnd != order.final_amount_vnd {
        return WebhookDecision::AmountMismatch;
    }
    WebhookDecision::Matched
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn course_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "COURSE_NOT_FOUND",
        "Course not found.",
    )
}

fn order_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "ORDER_NOT_FOUND",
        "Course order not found.",
    )
}

pub(crate) fn payment_not_configured() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "PAYMENT_NOT_CONFIGURED",
        "Online payment is not configured yet.",
    )
}

/// Requires the given permission, a center scope and one of
/// the matrix roles; returns caller, center id and roles.
pub(crate) async fn require_payments(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<(Authorized, String, Vec<String>), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_role(&roles, allowed_roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id, roles))
}

/// Which student an enroll/checkout acts for, from the
/// caller's roles alone; existence and parent-link checks
/// run against the database afterwards (mirrors discount
/// redeem). Front-desk staff name the student, a student
/// acts only for themself, a parent names the child.
pub(crate) fn resolve_student_id(
    roles: &[String],
    caller_id: &str,
    requested: Option<&str>,
) -> Result<String, ApiError> {
    let requested = requested.map(str::trim).filter(|value| !value.is_empty());
    if has_role(roles, &CREATE_STAFF_ROLES) {
        return requested.map(str::to_string).ok_or_else(|| {
            ApiError::validation("studentId is required when staff enroll a student.")
        });
    }
    if has_role(roles, &["STUDENT"]) {
        return match requested {
            None => Ok(caller_id.to_string()),
            Some(student) if student == caller_id => Ok(student.to_string()),
            Some(_) => Err(permission_denied()),
        };
    }
    // Parent: names a linked child; the link is verified
    // against the database.
    requested
        .map(str::to_string)
        .ok_or_else(|| ApiError::validation("studentId is required to enroll a linked child."))
}

/// Read scope for orders/enrollments: staff see the whole
/// center (optionally narrowed to one student), a student
/// only themself, a parent only linked children. Returns
/// the student filter to apply (`None` = whole center,
/// staff only) and whether the parent-link join is needed.
pub(crate) fn read_scope(
    roles: &[String],
    caller_id: &str,
    requested_student: Option<&str>,
) -> Result<(Option<String>, bool), ApiError> {
    read_scope_with(roles, caller_id, requested_student, order_not_found)
}

/// `read_scope` with the caller's own not-found error, so
/// practice-pack reads answer their pack-order code instead
/// of the course-order one.
pub(crate) fn read_scope_with(
    roles: &[String],
    caller_id: &str,
    requested_student: Option<&str>,
    not_found: fn() -> ApiError,
) -> Result<(Option<String>, bool), ApiError> {
    let requested = requested_student
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if has_role(roles, &STAFF_ROLES) {
        if let Some(student) = requested {
            if uuid::Uuid::parse_str(student).is_err() {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "USER_NOT_FOUND",
                    "User not found.",
                ));
            }
        }
        return Ok((requested.map(str::to_string), false));
    }
    if has_role(roles, &["STUDENT"]) {
        return match requested {
            None => Ok((Some(caller_id.to_string()), false)),
            Some(student) if student == caller_id => Ok((Some(student.to_string()), false)),
            Some(_) => Err(permission_denied()),
        };
    }
    // Parent: linked children only; an optional studentId
    // narrows further inside that scope.
    if let Some(student) = requested {
        if uuid::Uuid::parse_str(student).is_err() {
            return Err(not_found());
        }
    }
    Ok((requested.map(str::to_string), true))
}

const ORDER_COLUMNS: &str = "o.id::text AS id, o.order_code, \
     o.course_id::text AS course_id, co.code AS course_code, \
     co.name AS course_name, o.student_id::text AS student_id, \
     su.full_name AS student_name, o.status, o.list_amount_vnd, \
     o.discount_code, o.discount_amount_vnd, o.final_amount_vnd, \
     o.transfer_content, o.bank_bin, o.bank_account_number, \
     o.bank_account_name, o.expires_at::text AS expires_at, \
     o.paid_at::text AS paid_at, o.created_at::text AS created_at";

fn order_from_row(row: &sqlx::postgres::PgRow) -> Result<CourseOrder, ApiError> {
    let status: String = row.try_get("status")?;
    let bank_bin: Option<String> = row.try_get("bank_bin")?;
    let bank_account_number: Option<String> = row.try_get("bank_account_number")?;
    let final_amount_vnd: i64 = row.try_get("final_amount_vnd")?;
    let transfer_content: String = row.try_get("transfer_content")?;
    // The payload is deterministic from the snapshot, so it
    // is regenerated instead of stored; only a pending
    // order is payable.
    let vietqr_payload = match (&status, &bank_bin, &bank_account_number) {
        (status, Some(bin), Some(account)) if status == "pending" && final_amount_vnd > 0 => Some(
            vietqr_payload(bin, account, final_amount_vnd, &transfer_content),
        ),
        _ => None,
    };
    Ok(CourseOrder {
        id: row.try_get("id")?,
        order_code: row.try_get("order_code")?,
        course_id: row.try_get("course_id")?,
        course_code: row.try_get("course_code")?,
        course_name: row.try_get("course_name")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        status,
        list_amount_vnd: row.try_get("list_amount_vnd")?,
        discount_code: row.try_get("discount_code")?,
        discount_amount_vnd: row.try_get("discount_amount_vnd")?,
        final_amount_vnd,
        transfer_content,
        bank_bin,
        bank_account_number,
        bank_account_name: row.try_get("bank_account_name")?,
        vietqr_payload,
        expires_at: row.try_get("expires_at")?,
        paid_at: row.try_get("paid_at")?,
        created_at: row.try_get("created_at")?,
    })
}

const ENROLLMENT_COLUMNS: &str = "e.id::text AS id, \
     e.course_id::text AS course_id, co.code AS course_code, \
     co.name AS course_name, e.student_id::text AS student_id, \
     su.full_name AS student_name, e.source, \
     e.order_id::text AS order_id, e.status, \
     e.enrolled_at::text AS enrolled_at, \
     e.created_at::text AS created_at";

fn enrollment_from_row(row: &sqlx::postgres::PgRow) -> Result<CourseEnrollment, ApiError> {
    Ok(CourseEnrollment {
        id: row.try_get("id")?,
        course_id: row.try_get("course_id")?,
        course_code: row.try_get("course_code")?,
        course_name: row.try_get("course_name")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        source: row.try_get("source")?,
        order_id: row.try_get("order_id")?,
        status: row.try_get("status")?,
        enrolled_at: row.try_get("enrolled_at")?,
        created_at: row.try_get("created_at")?,
    })
}

/// Lazily expires pending orders past their TTL inside the
/// caller's scope (whole center for staff, own/linked rows
/// otherwise). There is no background expiry job yet; every
/// read, checkout and webhook applies expiry before looking
/// at status, so a stale pending order is never payable.
async fn expire_stale_orders(
    state: &AppState,
    center_id: &str,
    student_filter: Option<&str>,
    parent_id: Option<&str>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE course_orders o \
         SET status = 'expired', updated_at = now() \
         WHERE o.center_id = $1::uuid AND o.status = 'pending' \
           AND o.expires_at <= now() AND o.deleted_at IS NULL \
           AND ($2::uuid IS NULL OR o.student_id = $2::uuid) \
           AND ($3::uuid IS NULL OR EXISTS(SELECT 1 \
                 FROM parent_student_links l \
                 WHERE l.parent_user_id = $3::uuid \
                   AND l.student_user_id = o.student_id \
                   AND l.center_id = o.center_id \
                   AND l.deleted_at IS NULL))",
    )
    .bind(center_id)
    .bind(student_filter)
    .bind(parent_id)
    .execute(&state.pool)
    .await?;
    Ok(())
}

async fn load_order(
    state: &AppState,
    center_id: &str,
    order_id: &str,
) -> Result<CourseOrder, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ORDER_COLUMNS} FROM course_orders o \
         JOIN courses co ON co.id = o.course_id \
         JOIN users su ON su.id = o.student_id \
         WHERE o.id = $1::uuid AND o.center_id = $2::uuid \
           AND o.deleted_at IS NULL"
    )))
    .bind(order_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => order_from_row(&row),
        None => Err(order_not_found()),
    }
}

async fn load_enrollment(
    state: &AppState,
    center_id: &str,
    enrollment_id: &str,
) -> Result<CourseEnrollment, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ENROLLMENT_COLUMNS} FROM course_enrollments e \
         JOIN courses co ON co.id = e.course_id \
         JOIN users su ON su.id = e.student_id \
         WHERE e.id = $1::uuid AND e.center_id = $2::uuid \
           AND e.deleted_at IS NULL"
    )))
    .bind(enrollment_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => enrollment_from_row(&row),
        None => Err(order_not_found()),
    }
}

/// Serializes enroll/checkout for one student and course
/// inside the transaction, so two concurrent checkouts
/// cannot both pass the already-enrolled / pending-order
/// checks (the partial unique indexes are the backstop).
async fn lock_student_course(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    student_id: &str,
    course_id: &str,
) -> Result<(), ApiError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!(
            "course-checkout:{center_id}:{student_id}:{course_id}"
        ))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// The published course a store action targets, priced by
/// the server. Draft/archived courses and courses of
/// another center answer the same `COURSE_NOT_FOUND`.
async fn load_published_course(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    course_id: &str,
) -> Result<i64, ApiError> {
    if uuid::Uuid::parse_str(course_id).is_err() {
        return Err(course_not_found());
    }
    let tuition: Option<i64> = sqlx::query_scalar(
        "SELECT tuition_fee_vnd FROM courses \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'published' AND deleted_at IS NULL",
    )
    .bind(course_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    tuition.ok_or_else(course_not_found)
}

/// The live active enrollment of one student in one course,
/// when it exists.
async fn active_enrollment_id(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    student_id: &str,
    course_id: &str,
) -> Result<Option<String>, ApiError> {
    let id: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM course_enrollments \
         WHERE center_id = $1::uuid AND student_id = $2::uuid \
           AND course_id = $3::uuid AND status = 'active' \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(student_id)
    .bind(course_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(id)
}

// ---------------------------------------------------------------------
// Endpoints: free enrollment and checkout
// ---------------------------------------------------------------------

/// `POST /api/v1/courses/{id}/enroll` — one-click free
/// enrollment.
#[utoipa::path(
    post,
    path = "/api/v1/courses/{id}/enroll",
    tag = "billing",
    description = "Enroll into a free published course in one click (FR-CRS-02): creates an active course enrollment immediately, no cart and no payment. A student enrolls themself, a parent a linked child (studentId required), SUPER_ADMIN/CLASS_COORDINATOR a named student. Repeating the call while already enrolled returns the existing enrollment with 200 instead of an error. A paid course answers 422 COURSE_REQUIRES_PAYMENT (use checkout), a draft/archived or other-center course COURSE_NOT_FOUND. Requires permission payments:create.",
    params(("id" = String, Path, description = "Course id")),
    request_body = EnrollCourseRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Active course enrollment", body = Envelope<CourseEnrollment>), (status = 200, description = "Already enrolled; the existing enrollment", body = Envelope<CourseEnrollment>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn enroll_free_course(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(course_id): Path<String>,
    Json(body): Json<EnrollCourseRequest>,
) -> Result<(StatusCode, Json<Envelope<CourseEnrollment>>), ApiError> {
    let (caller, center_id, roles) =
        require_payments(&state, &headers, "payments:create", &CREATE_ROLES).await?;
    let student_id = resolve_student_id(&roles, caller.user_id(), body.student_id.as_deref())?;
    verify_student(&state, &center_id, &caller, &roles, &student_id).await?;

    let mut tx = state.pool.begin().await?;
    lock_student_course(&mut tx, &center_id, &student_id, &course_id).await?;
    let tuition = load_published_course(&mut tx, &center_id, &course_id).await?;
    if tuition > 0 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "COURSE_REQUIRES_PAYMENT",
            "This course is paid; check out to enroll.",
        ));
    }
    if let Some(existing) =
        active_enrollment_id(&mut tx, &center_id, &student_id, &course_id).await?
    {
        tx.commit().await?;
        return Ok((
            StatusCode::OK,
            Envelope::ok(load_enrollment(&state, &center_id, &existing).await?),
        ));
    }
    let enrollment_id: String = sqlx::query_scalar(
        "INSERT INTO course_enrollments \
             (center_id, course_id, student_id, source, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, 'free', \
                 $4::uuid, $4::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&course_id)
    .bind(&student_id)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "course_enrollment.created",
        "course_enrollment",
        &enrollment_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_enrollment(&state, &center_id, &enrollment_id).await?),
    ))
}

/// `POST /api/v1/courses/{id}/checkout` — create a paid
/// order and its dynamic `VietQR` payload.
#[utoipa::path(
    post,
    path = "/api/v1/courses/{id}/checkout",
    tag = "billing",
    description = "Check out a paid published course (FR-CRS-03, FR-DISC-02): the server prices the order from the listed tuition, optionally redeems one discountCode in the same transaction under the code row lock (redemption reference = order code, so racing checkouts cannot spend the last use twice), snapshots amounts and the beneficiary bank account, and returns a dynamic VietQR Napas247 payload with the exact final amount and transfer content carrying the unique order code. A student checks out for themself, a parent for a linked child, SUPER_ADMIN/CLASS_COORDINATOR for a named student. One live pending order per student and course: a repeat checkout (or the same Idempotency-Key) returns the pending order with 200 and spends no second discount use. A 100% discount settles the order as paid and activates access immediately. Already enrolled answers 409 COURSE_ALREADY_ENROLLED, a free course 422 COURSE_IS_FREE, missing payment configuration 503 PAYMENT_NOT_CONFIGURED. Requires permission payments:create.",
    params(("id" = String, Path, description = "Course id")),
    request_body = CheckoutCourseRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Pending order with VietQR payload (or paid when fully discounted)", body = Envelope<CourseOrder>), (status = 200, description = "Existing pending order returned idempotently", body = Envelope<CourseOrder>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn checkout_course(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(course_id): Path<String>,
    Json(body): Json<CheckoutCourseRequest>,
) -> Result<(StatusCode, Json<Envelope<CourseOrder>>), ApiError> {
    let (caller, center_id, roles) =
        require_payments(&state, &headers, "payments:create", &CREATE_ROLES).await?;
    let student_id = resolve_student_id(&roles, caller.user_id(), body.student_id.as_deref())?;
    verify_student(&state, &center_id, &caller, &roles, &student_id).await?;
    let idempotency_key = match headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(key) if key.chars().count() <= MAX_IDEMPOTENCY_KEY_CHARS => Some(key.to_string()),
        Some(_) => {
            return Err(ApiError::validation(
                "Idempotency-Key must be at most 100 characters.",
            ));
        }
        None => None,
    };
    let discount_code = match body
        .discount_code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => Some(normalize_code(raw).ok_or_else(|| {
            ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "DISCOUNT_CODE_INVALID",
                "This discount code is not valid.",
            )
        })?),
        None => None,
    };

    let mut tx = state.pool.begin().await?;
    lock_student_course(&mut tx, &center_id, &student_id, &course_id).await?;
    let tuition = load_published_course(&mut tx, &center_id, &course_id).await?;
    if tuition <= 0 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "COURSE_IS_FREE",
            "This course is free; enroll directly instead of checking out.",
        ));
    }
    if active_enrollment_id(&mut tx, &center_id, &student_id, &course_id)
        .await?
        .is_some()
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "COURSE_ALREADY_ENROLLED",
            "The student already has active access to this course.",
        ));
    }
    // Expire a stale pending order first so it neither
    // blocks a fresh checkout nor stays payable.
    sqlx::query(
        "UPDATE course_orders \
         SET status = 'expired', updated_at = now() \
         WHERE center_id = $1::uuid AND student_id = $2::uuid \
           AND course_id = $3::uuid AND status = 'pending' \
           AND expires_at <= now() AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .bind(&student_id)
    .bind(&course_id)
    .execute(&mut *tx)
    .await?;
    // Idempotent replay: the same key from the same creator
    // returns its order; reusing the key for another course
    // or student is a client error, never a second order.
    if let Some(key) = &idempotency_key {
        let existing = sqlx::query(
            "SELECT id::text AS id, course_id::text AS course_id, \
                    student_id::text AS student_id \
             FROM course_orders \
             WHERE center_id = $1::uuid AND created_by = $2::uuid \
               AND idempotency_key = $3 AND deleted_at IS NULL",
        )
        .bind(&center_id)
        .bind(caller.user_id())
        .bind(key)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(row) = existing {
            let existing_course: String = row.try_get("course_id")?;
            let existing_student: String = row.try_get("student_id")?;
            if existing_course != course_id || existing_student != student_id {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "IDEMPOTENCY_KEY_CONFLICT",
                    "This Idempotency-Key already belongs to another order.",
                ));
            }
            let order_id: String = row.try_get("id")?;
            tx.commit().await?;
            return Ok((
                StatusCode::OK,
                Envelope::ok(load_order(&state, &center_id, &order_id).await?),
            ));
        }
    }
    // One live pending order per student and course: return
    // it instead of creating a rival (and spending a
    // second discount use). The pending order keeps the
    // discount it was created with.
    let pending_id: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM course_orders \
         WHERE center_id = $1::uuid AND student_id = $2::uuid \
           AND course_id = $3::uuid AND status = 'pending' \
           AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .bind(&student_id)
    .bind(&course_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(order_id) = pending_id {
        tx.commit().await?;
        return Ok((
            StatusCode::OK,
            Envelope::ok(load_order(&state, &center_id, &order_id).await?),
        ));
    }

    // Price the order server-side. The discount row is
    // locked and re-evaluated here; the redemption and the
    // counter increment join this transaction below, so the
    // code is spent exactly when the order is created
    // (external-integrations.md 2.3).
    let mut discount_amount_vnd: i64 = 0;
    let mut discount_id: Option<String> = None;
    if let Some(code) = &discount_code {
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {STORED_COLUMNS} FROM discounts d \
             WHERE d.center_id = $1::uuid AND d.code = $2 \
               AND d.deleted_at IS NULL FOR UPDATE OF d"
        )))
        .bind(&center_id)
        .bind(code)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "DISCOUNT_CODE_INVALID",
                "This discount code is not valid.",
            ));
        };
        let discount = stored_from_row(&row)?;
        let student_used: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM discount_redemptions \
             WHERE center_id = $1::uuid AND discount_id = $2::uuid \
               AND student_id = $3::uuid AND deleted_at IS NULL",
        )
        .bind(&center_id)
        .bind(&discount.id)
        .bind(&student_id)
        .fetch_one(&mut *tx)
        .await?;
        discount_amount_vnd =
            evaluate_discount(&discount, tuition, Some(&course_id), Some(student_used))
                .map_err(|rejection| rejection_error(rejection, &discount))?;
        discount_id = Some(discount.id);
    }
    let final_amount_vnd = tuition - discount_amount_vnd;
    // A payable order needs the beneficiary account; check
    // before creating anything so a missing configuration
    // never spends a discount use.
    let payment = if final_amount_vnd > 0 {
        Some(
            state
                .config
                .payment
                .as_ref()
                .ok_or_else(payment_not_configured)?,
        )
    } else {
        state.config.payment.as_ref()
    };
    let order_ttl_minutes = payment.map_or(30, |config| config.order_ttl_minutes);
    let settled = final_amount_vnd == 0;

    // Fresh order code per order; the system-wide unique
    // index is the backstop and a collision draws again.
    let mut order_id: Option<String> = None;
    let mut created_code = String::new();
    for _ in 0..5 {
        let code = fresh_order_code();
        let taken: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM course_orders WHERE order_code = $1)")
                .bind(&code)
                .fetch_one(&mut *tx)
                .await?;
        if taken {
            continue;
        }
        let inserted: String = sqlx::query_scalar(
            "INSERT INTO course_orders \
                 (center_id, order_code, course_id, student_id, \
                  discount_id, discount_code, list_amount_vnd, \
                  discount_amount_vnd, final_amount_vnd, status, \
                  transfer_content, bank_bin, bank_account_number, \
                  bank_account_name, idempotency_key, expires_at, \
                  paid_at, created_by, updated_by) \
             VALUES ($1::uuid, $2, $3::uuid, $4::uuid, $5::uuid, $6, \
                     $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                     now() + make_interval(mins => $16), \
                     CASE WHEN $10 = 'paid' THEN now() END, \
                     $17::uuid, $17::uuid) \
             RETURNING id::text",
        )
        .bind(&center_id)
        .bind(&code)
        .bind(&course_id)
        .bind(&student_id)
        .bind(discount_id.as_deref())
        .bind(discount_code.as_deref())
        .bind(tuition)
        .bind(discount_amount_vnd)
        .bind(final_amount_vnd)
        .bind(if settled { "paid" } else { "pending" })
        .bind(transfer_content(&code))
        .bind(payment.map(|config| config.bank_bin.as_str()))
        .bind(payment.map(|config| config.account_number.as_str()))
        .bind(payment.map(|config| config.account_name.as_str()))
        .bind(idempotency_key.as_deref())
        .bind(order_ttl_minutes)
        .bind(caller.user_id())
        .fetch_one(&mut *tx)
        .await?;
        order_id = Some(inserted);
        created_code = code;
        break;
    }
    let Some(order_id) = order_id else {
        return Err(ApiError::internal());
    };

    if let (Some(code), Some(discount)) = (&discount_code, &discount_id) {
        // Spend exactly one use: redemption snapshot with the
        // order code as reference, then the conditional
        // counter increment as a second guard under the lock.
        sqlx::query(
            "INSERT INTO discount_redemptions \
                 (center_id, discount_id, student_id, course_id, \
                  order_amount_vnd, discount_amount_vnd, \
                  final_amount_vnd, reference, redeemed_by, \
                  created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, \
                     $7, $8, $9::uuid, $9::uuid, $9::uuid)",
        )
        .bind(&center_id)
        .bind(discount)
        .bind(&student_id)
        .bind(&course_id)
        .bind(tuition)
        .bind(discount_amount_vnd)
        .bind(final_amount_vnd)
        .bind(&created_code)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
        let incremented = sqlx::query(
            "UPDATE discounts \
             SET used_count = used_count + 1, updated_at = now(), \
                 updated_by = $3::uuid \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL \
               AND (usage_limit IS NULL OR used_count < usage_limit)",
        )
        .bind(discount)
        .bind(&center_id)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
        if incremented.rows_affected() == 0 {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "DISCOUNT_USAGE_LIMIT_REACHED",
                "This discount code has no uses left.",
            ));
        }
        audit_tx(
            &mut tx,
            &center_id,
            caller.user_id(),
            "discount.redeemed",
            "discount",
            discount,
        )
        .await?;
        let _ = code;
    }

    if settled {
        // A 100% discount needs no transfer: activate access
        // in the same transaction as the paid order.
        let enrollment_id: String = sqlx::query_scalar(
            "INSERT INTO course_enrollments \
                 (center_id, course_id, student_id, source, order_id, \
                  created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, 'paid', $4::uuid, \
                     $5::uuid, $5::uuid) \
             RETURNING id::text",
        )
        .bind(&center_id)
        .bind(&course_id)
        .bind(&student_id)
        .bind(&order_id)
        .bind(caller.user_id())
        .fetch_one(&mut *tx)
        .await?;
        audit_tx(
            &mut tx,
            &center_id,
            caller.user_id(),
            "course_enrollment.created",
            "course_enrollment",
            &enrollment_id,
        )
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "course_order.created",
        "course_order",
        &order_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_order(&state, &center_id, &order_id).await?),
    ))
}

// ---------------------------------------------------------------------
// Endpoints: order and enrollment reads
// ---------------------------------------------------------------------

/// `GET /api/v1/course-orders` — scoped order list,
/// newest first.
#[utoipa::path(
    get,
    path = "/api/v1/course-orders",
    tag = "billing",
    description = "List course orders newest first, paginated page/perPage (default 20, max 100), filtered by status (pending/paid/expired/cancelled). Staff read the whole center and may narrow by studentId; a student reads only their own orders, a parent only linked children's. Stale pending orders are expired lazily before the list is built, so a listed pending order is still payable and carries its VietQR payload. Requires permission payments:read.",
    params(ListCourseOrdersQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of course orders with meta", body = Envelope<Vec<CourseOrder>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_course_orders(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListCourseOrdersQuery>,
) -> Result<Json<Envelope<Vec<CourseOrder>>>, ApiError> {
    let (caller, center_id, roles) =
        require_payments(&state, &headers, "payments:read", &READ_ROLES).await?;
    if let Some(status) = query.status.as_deref() {
        if !ORDER_STATUSES.contains(&status) {
            return Err(ApiError::validation(
                "status must be pending, paid, expired or cancelled.",
            ));
        }
    }
    let (student_filter, parent_scope) =
        read_scope(&roles, caller.user_id(), query.student_id.as_deref())?;
    let parent_id = if parent_scope {
        Some(caller.user_id())
    } else {
        None
    };
    expire_stale_orders(&state, &center_id, student_filter.as_deref(), parent_id).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "o.center_id = $1::uuid AND o.deleted_at IS NULL \
         AND ($2::text IS NULL OR o.status = $2) \
         AND ($3::uuid IS NULL OR o.student_id = $3::uuid) \
         AND ($4::uuid IS NULL OR EXISTS(SELECT 1 \
               FROM parent_student_links l \
               WHERE l.parent_user_id = $4::uuid \
                 AND l.student_user_id = o.student_id \
                 AND l.center_id = o.center_id \
                 AND l.deleted_at IS NULL))";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM course_orders o WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(student_filter.as_deref())
    .bind(parent_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ORDER_COLUMNS} FROM course_orders o \
         JOIN courses co ON co.id = o.course_id \
         JOIN users su ON su.id = o.student_id \
         WHERE {scope} \
         ORDER BY o.created_at DESC, o.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(student_filter.as_deref())
    .bind(parent_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut orders = Vec::with_capacity(rows.len());
    for row in &rows {
        orders.push(order_from_row(row)?);
    }
    Ok(Envelope::paged(orders, page_meta(page, per_page, total)))
}

/// `GET /api/v1/course-orders/{id}` — one scoped order;
/// the store page polls this while the payer transfers.
#[utoipa::path(
    get,
    path = "/api/v1/course-orders/{id}",
    tag = "billing",
    description = "Read one course order inside the caller's scope (staff whole center, student own, parent linked child); outside the scope answers ORDER_NOT_FOUND. A pending order past its TTL is expired lazily and returned as expired without a VietQR payload. Requires permission payments:read.",
    params(("id" = String, Path, description = "Course order id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Course order", body = Envelope<CourseOrder>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_course_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(order_id): Path<String>,
) -> Result<Json<Envelope<CourseOrder>>, ApiError> {
    let (caller, center_id, roles) =
        require_payments(&state, &headers, "payments:read", &READ_ROLES).await?;
    if uuid::Uuid::parse_str(&order_id).is_err() {
        return Err(order_not_found());
    }
    let (student_filter, parent_scope) = read_scope(&roles, caller.user_id(), None)?;
    let parent_id = if parent_scope {
        Some(caller.user_id())
    } else {
        None
    };
    expire_stale_orders(&state, &center_id, student_filter.as_deref(), parent_id).await?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ORDER_COLUMNS} FROM course_orders o \
         JOIN courses co ON co.id = o.course_id \
         JOIN users su ON su.id = o.student_id \
         WHERE o.id = $1::uuid AND o.center_id = $2::uuid \
           AND o.deleted_at IS NULL \
           AND ($3::uuid IS NULL OR o.student_id = $3::uuid) \
           AND ($4::uuid IS NULL OR EXISTS(SELECT 1 \
                 FROM parent_student_links l \
                 WHERE l.parent_user_id = $4::uuid \
                   AND l.student_user_id = o.student_id \
                   AND l.center_id = o.center_id \
                   AND l.deleted_at IS NULL))"
    )))
    .bind(&order_id)
    .bind(&center_id)
    .bind(student_filter.as_deref())
    .bind(parent_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => Ok(Envelope::ok(order_from_row(&row)?)),
        None => Err(order_not_found()),
    }
}

/// `GET /api/v1/course-enrollments` — scoped course
/// access list, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/course-enrollments",
    tag = "billing",
    description = "List course enrollments (course access from free enrollment or paid orders) newest first, paginated page/perPage (default 20, max 100). Staff read the whole center and may narrow by studentId; a student reads only their own access, a parent only linked children's. Requires permission payments:read.",
    params(ListCourseEnrollmentsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of course enrollments with meta", body = Envelope<Vec<CourseEnrollment>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_course_enrollments(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListCourseEnrollmentsQuery>,
) -> Result<Json<Envelope<Vec<CourseEnrollment>>>, ApiError> {
    let (caller, center_id, roles) =
        require_payments(&state, &headers, "payments:read", &READ_ROLES).await?;
    let (student_filter, parent_scope) =
        read_scope(&roles, caller.user_id(), query.student_id.as_deref())?;
    let parent_id = if parent_scope {
        Some(caller.user_id())
    } else {
        None
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "e.center_id = $1::uuid AND e.deleted_at IS NULL \
         AND ($2::uuid IS NULL OR e.student_id = $2::uuid) \
         AND ($3::uuid IS NULL OR EXISTS(SELECT 1 \
               FROM parent_student_links l \
               WHERE l.parent_user_id = $3::uuid \
                 AND l.student_user_id = e.student_id \
                 AND l.center_id = e.center_id \
                 AND l.deleted_at IS NULL))";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM course_enrollments e WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(student_filter.as_deref())
    .bind(parent_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ENROLLMENT_COLUMNS} FROM course_enrollments e \
         JOIN courses co ON co.id = e.course_id \
         JOIN users su ON su.id = e.student_id \
         WHERE {scope} \
         ORDER BY e.created_at DESC, e.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(student_filter.as_deref())
    .bind(parent_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut enrollments = Vec::with_capacity(rows.len());
    for row in &rows {
        enrollments.push(enrollment_from_row(row)?);
    }
    Ok(Envelope::paged(
        enrollments,
        page_meta(page, per_page, total),
    ))
}

// ---------------------------------------------------------------------
// Endpoint: Casso payment webhook
// ---------------------------------------------------------------------

/// `POST /api/v1/webhooks/payment` — provider balance
/// webhook; no user session, secret-authenticated.
#[utoipa::path(
    post,
    path = "/api/v1/webhooks/payment",
    tag = "billing",
    description = "Casso balance-change webhook (ADR-0011, FR-CRS-04). No user session: the delivery must carry the configured secret in the Secure-Token header or an HMAC-SHA256 X-Signature over the raw body, compared in constant time before parsing; a wrong or missing secret answers 400 PAYMENT_WEBHOOK_INVALID_SIGNATURE and processes nothing, missing payment configuration 503 PAYMENT_NOT_CONFIGURED. Each transaction is recorded once in the immutable payment log (unique provider transaction id), so a replay answers 200 with outcome duplicate and activates nothing twice. Activation requires the exact final amount, the order code in the transfer content and a still-payable order; wrong amount, expired order, unknown code and non-positive amounts are recorded for reconciliation with their outcome and never activate. The pending-to-paid transition, course enrollment and audit entry commit in one transaction under the order row lock. A transfer naming a PCK practice-pack order code (feature 99) activates that pack order instead, granting one entitlement exactly once under the same rules.",
    responses((status = 200, description = "Delivery recorded with per-transaction outcomes", body = Envelope<PaymentWebhookAck>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn payment_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    raw_body: Bytes,
) -> Result<Json<Envelope<PaymentWebhookAck>>, ApiError> {
    let Some(payment) = state.config.payment.as_ref() else {
        return Err(payment_not_configured());
    };
    if !webhook_authenticated(&headers, &raw_body, &payment.webhook_secret) {
        tracing::warn!("payment webhook rejected: bad or missing secret");
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "PAYMENT_WEBHOOK_INVALID_SIGNATURE",
            "Webhook authentication failed.",
        ));
    }
    let transactions = parse_webhook_transactions(&raw_body)?;
    let mut results = Vec::with_capacity(transactions.len());
    for transaction in &transactions {
        results.push(process_webhook_transaction(&state, transaction).await?);
    }
    Ok(Envelope::ok(PaymentWebhookAck {
        received: results.len(),
        results,
    }))
}

/// Records and applies one provider transaction in a single
/// database transaction: the immutable event row, the
/// conditional order transition, the enrollment insert and
/// the audit entry commit or roll back together, so a crash
/// mid-delivery is healed by the provider retrying.
async fn process_webhook_transaction(
    state: &AppState,
    transaction: &ProviderTransaction,
) -> Result<PaymentWebhookResult, ApiError> {
    let order_code = extract_order_code(&transaction.description);
    if order_code.is_none() {
        // Practice-pack orders (feature 99) carry a `PCK`
        // code and share this webhook, its secret and the
        // immutable provider log; only the activation target
        // differs.
        if let Some(pack_code) = extract_prefixed_code(&transaction.description, "PCK") {
            return super::practice_packs::process_pack_webhook_transaction(
                state,
                transaction,
                &pack_code,
            )
            .await;
        }
    }
    let mut tx = state.pool.begin().await?;

    // Lock the named order first: concurrent deliveries for
    // the same order serialize here, and the conditional
    // transition below can only fire once.
    let order_row = match &order_code {
        Some(code) => {
            sqlx::query(
                "SELECT id::text AS id, center_id::text AS center_id, \
                        course_id::text AS course_id, \
                        student_id::text AS student_id, status, \
                        final_amount_vnd, bank_account_number, \
                        (status = 'pending' AND expires_at > now()) AS payable \
                 FROM course_orders \
                 WHERE order_code = $1 AND deleted_at IS NULL \
                 FOR UPDATE",
            )
            .bind(code)
            .fetch_optional(&mut *tx)
            .await?
        }
        None => None,
    };
    let facts = match &order_row {
        Some(row) => Some(OrderFacts {
            status: row.try_get("status")?,
            payable: row.try_get("payable")?,
            final_amount_vnd: row.try_get("final_amount_vnd")?,
            bank_account_number: row.try_get("bank_account_number")?,
        }),
        None => None,
    };
    let decision = decide_webhook(
        transaction.amount_vnd,
        transaction.beneficiary_account.as_deref(),
        facts.as_ref(),
    );

    // Record the transaction exactly once. A conflict means
    // this delivery is a replay (possibly concurrent): the
    // first recording already applied its outcome, so this
    // one changes nothing and answers duplicate.
    let order_id: Option<String> = match &order_row {
        Some(row) => Some(row.try_get("id")?),
        None => None,
    };
    let center_id: Option<String> = match &order_row {
        Some(row) => Some(row.try_get("center_id")?),
        None => None,
    };
    let recorded: Option<String> = sqlx::query_scalar(
        "INSERT INTO payment_webhook_events \
             (provider, provider_transaction_id, center_id, order_id, \
              amount_vnd, description, outcome, raw_payload) \
         VALUES ('casso', $1, $2::uuid, $3::uuid, $4, $5, $6, $7::jsonb) \
         ON CONFLICT (provider, provider_transaction_id) DO NOTHING \
         RETURNING id::text",
    )
    .bind(&transaction.transaction_id)
    .bind(center_id.as_deref())
    .bind(order_id.as_deref())
    .bind(transaction.amount_vnd)
    .bind(&transaction.description)
    .bind(decision.outcome())
    .bind(transaction.raw.to_string())
    .fetch_optional(&mut *tx)
    .await?;
    if recorded.is_none() {
        tx.commit().await?;
        return Ok(PaymentWebhookResult {
            provider_transaction_id: transaction.transaction_id.clone(),
            outcome: "duplicate".to_string(),
            order_code,
        });
    }

    if let Some(row) = &order_row {
        let order_id: String = row.try_get("id")?;
        let center_id: String = row.try_get("center_id")?;
        match decision {
            WebhookDecision::Matched => {
                // Conditional transition under the row lock:
                // only a still-pending, unexpired order pays.
                let paid = sqlx::query(
                    "UPDATE course_orders \
                     SET status = 'paid', paid_at = now(), \
                         provider_transaction_id = $2, \
                         updated_at = now() \
                     WHERE id = $1::uuid AND status = 'pending' \
                       AND expires_at > now() AND deleted_at IS NULL",
                )
                .bind(&order_id)
                .bind(&transaction.transaction_id)
                .execute(&mut *tx)
                .await?;
                if paid.rows_affected() == 1 {
                    let course_id: String = row.try_get("course_id")?;
                    let student_id: String = row.try_get("student_id")?;
                    // The partial unique index is the backstop
                    // if access was granted another way between
                    // checkout and payment.
                    let enrollment_id: Option<String> = sqlx::query_scalar(
                        "INSERT INTO course_enrollments \
                             (center_id, course_id, student_id, source, \
                              order_id) \
                         VALUES ($1::uuid, $2::uuid, $3::uuid, 'paid', \
                                 $4::uuid) \
                         ON CONFLICT (course_id, student_id) \
                             WHERE status = 'active' \
                               AND deleted_at IS NULL \
                         DO NOTHING \
                         RETURNING id::text",
                    )
                    .bind(&center_id)
                    .bind(&course_id)
                    .bind(&student_id)
                    .bind(&order_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                    // Audit with no human actor: the provider
                    // transaction id is the evidence.
                    sqlx::query(
                        "INSERT INTO audit_logs \
                             (center_id, actor_user_id, action, entity, \
                              entity_id, metadata) \
                         VALUES ($1::uuid, NULL, 'course_order.paid', \
                                 'course_order', $2, $3::jsonb)",
                    )
                    .bind(&center_id)
                    .bind(&order_id)
                    .bind(
                        serde_json::json!({
                            "provider": "casso",
                            "providerTransactionId":
                                transaction.transaction_id,
                            "amountVnd": transaction.amount_vnd,
                            "courseEnrollmentId": enrollment_id,
                        })
                        .to_string(),
                    )
                    .execute(&mut *tx)
                    .await?;
                }
            }
            WebhookDecision::OrderExpired => {
                // Fold the lazy expiry into the stored status
                // so the order stops looking payable.
                sqlx::query(
                    "UPDATE course_orders \
                     SET status = 'expired', updated_at = now() \
                     WHERE id = $1::uuid AND status = 'pending' \
                       AND expires_at <= now() AND deleted_at IS NULL",
                )
                .bind(&order_id)
                .execute(&mut *tx)
                .await?;
            }
            _ => {}
        }
    }
    tx.commit().await?;
    Ok(PaymentWebhookResult {
        provider_transaction_id: transaction.transaction_id.clone(),
        outcome: decision.outcome().to_string(),
        order_code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn order_codes_are_unambiguous_and_extractable() {
        let code = order_code(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(code, "CRS0123456789");
        assert_eq!(transfer_content(&code), "LMS CRS0123456789");
        // Banks mangle case and add their own prefixes.
        assert_eq!(
            extract_order_code("FT26123456 lms crs0123456789 thanh toan"),
            Some(code.clone())
        );
        assert_eq!(extract_order_code("LMSCRS0123456789"), Some(code));
        for bad in ["", "LMS CRS123", "chuyen tien hoc phi", "CRS012345678I"] {
            assert_eq!(extract_order_code(bad), None, "{bad}");
        }
    }

    #[test]
    fn vietqr_payload_carries_exact_amount_and_content() {
        // TC-CHECKOUT-01: 2,600,000 VND after a discount,
        // Napas247 dynamic payload with CRC-16/CCITT-FALSE.
        let payload = vietqr_payload("970436", "0123456789", 2_600_000, "LMS CRS7K2M9QX4PD");
        assert_eq!(
            payload,
            "00020101021238540010A00000072701240006970436011001234567890208QRIBFTTA5303704540726000005802VN62210817LMS CRS7K2M9QX4PD63045A62"
        );
        // The amount field changes with the amount; the CRC
        // closes the payload and verifies against its body.
        let other = vietqr_payload("970436", "0123456789", 100_000, "LMS CRS7K2M9QX4PD");
        assert!(other.contains("5406100000"));
        let (body, crc) = other.split_at(other.len() - 4);
        assert_eq!(crc, format!("{:04X}", crc16_ccitt_false(body)));
    }

    #[test]
    fn webhook_authentication_accepts_token_or_signature_only() {
        let secret = format!(
            "{:032x}{:032x}",
            rand::random::<u128>(),
            rand::random::<u128>()
        );
        let secret = secret.as_str();
        let body = br#"{"error":0,"data":[]}"#;
        let mut headers = HeaderMap::new();
        assert!(!webhook_authenticated(&headers, body, secret));

        headers.insert("secure-token", secret.parse().unwrap());
        assert!(webhook_authenticated(&headers, body, secret));
        headers.insert("secure-token", "wrong-token-value".parse().unwrap());
        assert!(!webhook_authenticated(&headers, body, secret));

        // RFC 4231 test case 2 pins the HMAC construction.
        assert_eq!(
            hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        let signature = hmac_sha256_hex(secret.as_bytes(), body);
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-signature",
            format!("sha256={signature}").parse().unwrap(),
        );
        assert!(webhook_authenticated(&headers, body, secret));
        // A signature over another body (replay with a
        // changed amount) never authenticates.
        assert!(!webhook_authenticated(&headers, br#"{"amount":1}"#, secret));
    }

    #[test]
    fn casso_payloads_parse_into_transactions() {
        let body = br#"{"error":0,"data":[
            {"id":12345,"description":"LMS CRS0123456789","amount":2600000,
             "bank_sub_acc_id":"0123456789","when":"2026-12-17 21:30:00"},
            {"id":"678","description":"phi","amount":-50000}
        ]}"#;
        let transactions = parse_webhook_transactions(body).expect("casso batch");
        assert_eq!(transactions.len(), 2);
        assert_eq!(transactions[0].transaction_id, "12345");
        assert_eq!(transactions[0].amount_vnd, 2_600_000);
        assert_eq!(
            transactions[0].beneficiary_account.as_deref(),
            Some("0123456789")
        );
        assert_eq!(transactions[1].amount_vnd, -50_000);

        // Fractional money and missing ids are malformed,
        // never guessed.
        for bad in [
            &br#"{"data":[{"id":1,"amount":100.5}]}"#[..],
            &br#"{"data":[{"amount":100}]}"#[..],
            &br#"{"data":[]}"#[..],
            &br"not json"[..],
        ] {
            assert!(parse_webhook_transactions(bad).is_err());
        }
    }

    #[test]
    fn webhook_decision_never_activates_a_mismatch() {
        let payable = OrderFacts {
            status: "pending".to_string(),
            payable: true,
            final_amount_vnd: 2_600_000,
            bank_account_number: Some("0123456789".to_string()),
        };
        // TC-CHECKOUT-02: exact amount activates; anything
        // else is recorded and activates nothing.
        assert_eq!(
            decide_webhook(2_600_000, Some("0123456789"), Some(&payable)),
            WebhookDecision::Matched
        );
        assert_eq!(
            decide_webhook(2_599_999, None, Some(&payable)),
            WebhookDecision::AmountMismatch
        );
        assert_eq!(
            decide_webhook(2_600_001, None, Some(&payable)),
            WebhookDecision::AmountMismatch
        );
        assert_eq!(
            decide_webhook(2_600_000, Some("9999999999"), Some(&payable)),
            WebhookDecision::AccountMismatch
        );
        assert_eq!(
            decide_webhook(0, None, Some(&payable)),
            WebhookDecision::IgnoredNonPositive
        );
        assert_eq!(
            decide_webhook(-2_600_000, None, Some(&payable)),
            WebhookDecision::IgnoredNonPositive
        );
        assert_eq!(
            decide_webhook(2_600_000, None, None),
            WebhookDecision::OrderNotFound
        );

        let expired = OrderFacts {
            status: "pending".to_string(),
            payable: false,
            ..OrderFacts {
                status: String::new(),
                payable: false,
                final_amount_vnd: 2_600_000,
                bank_account_number: None,
            }
        };
        assert_eq!(
            decide_webhook(2_600_000, None, Some(&expired)),
            WebhookDecision::OrderExpired
        );
        let paid = OrderFacts {
            status: "paid".to_string(),
            payable: false,
            final_amount_vnd: 2_600_000,
            bank_account_number: None,
        };
        assert_eq!(
            decide_webhook(2_600_000, None, Some(&paid)),
            WebhookDecision::AlreadyPaid
        );
    }

    #[test]
    fn student_resolution_and_read_scope_follow_roles() {
        // Front desk names the student.
        assert_eq!(
            resolve_student_id(&roles(&["CLASS_COORDINATOR"]), "staff", Some("s1")).expect("staff"),
            "s1"
        );
        assert!(resolve_student_id(&roles(&["SUPER_ADMIN"]), "staff", None).is_err());
        // A student acts only for themself.
        assert_eq!(
            resolve_student_id(&roles(&["STUDENT"]), "s1", None).expect("own"),
            "s1"
        );
        assert!(resolve_student_id(&roles(&["STUDENT"]), "s1", Some("s2")).is_err());
        // A parent names the child.
        assert_eq!(
            resolve_student_id(&roles(&["PARENT"]), "p1", Some("s1")).expect("parent"),
            "s1"
        );
        assert!(resolve_student_id(&roles(&["PARENT"]), "p1", None).is_err());

        // Read scope: staff whole center, student own,
        // parent linked children only.
        let student_uuid = "00000000-0000-4000-8000-000000000001";
        assert_eq!(
            read_scope(&roles(&["ACADEMIC_MANAGER"]), "staff", None).expect("staff read"),
            (None, false)
        );
        assert_eq!(
            read_scope(&roles(&["STUDENT"]), student_uuid, None).expect("own read"),
            (Some(student_uuid.to_string()), false)
        );
        assert!(read_scope(&roles(&["STUDENT"]), student_uuid, Some("s2")).is_err());
        assert_eq!(
            read_scope(&roles(&["PARENT"]), "p1", None).expect("parent read"),
            (None, true)
        );
    }
}
