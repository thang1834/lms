//! HTTP handlers for discount codes and promotions
//! (phase 8, issue #12, feature 13, FR-DISC-01/02).
//!
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER` manage the promotion
//! codes of their center: a code unique among live rows of
//! the center, `PERCENT` (whole percent 1-100) or `FIXED`
//! (integer VND), an optional cap for percent codes, a
//! minimum order amount, an optional validity window
//! `[startsAt, endsAt)`, optional total and per-student
//! usage limits, an active switch and an optional course
//! scope (no course listed means every course/order of the
//! center). `CLASS_COORDINATOR` reads the management list
//! and redemption history; a code is a secret worth money,
//! so `TEACHER`/`STUDENT`/`PARENT` never list codes.
//!
//! Checkout is two steps. `POST /discounts/validate`
//! checks a code and computes the amounts without consuming
//! a use; `POST /discounts/redeem` spends exactly one use:
//! it locks the discount row, re-checks every condition,
//! inserts the redemption snapshot and increments the used
//! counter in the same transaction, so two checkouts racing
//! for the last use cannot both succeed (the loser answers
//! `409 DISCOUNT_USAGE_LIMIT_REACHED`). An optional caller
//! `reference` (the future invoice/order reference) is
//! unique per center while live, so redeeming again for the
//! same order answers `409 DISCOUNT_ALREADY_APPLIED` instead
//! of spending a second use. The tuition-invoice/checkout
//! flow that will call redeem is a later phase-8 slice.
//!
//! Money is integer VND, never float: a percent discount is
//! floored to whole VND, then capped by
//! `maxDiscountAmountVnd` when set and never above the order
//! amount, so the final amount is never negative. One code
//! applies to one order in this slice (no stacking). When a
//! `courseId` is given the order amount is the course's
//! listed tuition computed by the server and any client-sent
//! amount is ignored; without a course the caller states the
//! order amount (for example a class tuition invoice total).
//! Validate answers never expose internal limits or the
//! remaining uses (RBAC matrix 3.7), and an unknown,
//! inactive, not-yet-started or expired code all answer the
//! same `422 DISCOUNT_CODE_INVALID`.
//!
//! Scope mirrors the earlier slices: the caller's
//! `center_id` scopes every row, platform accounts are
//! refused, and a discount outside the caller's center
//! answers the same `DISCOUNT_NOT_FOUND` as a missing one.
//! A student validates/redeems only for themself, a parent
//! only for a linked child (naming the child), staff for a
//! named student of the center; `TEACHER` may validate but
//! not redeem. A code that already has redemptions keeps
//! its value terms (type, value, cap, minimum order) so
//! history is never repriced; name, description, window,
//! limits, course scope and the active switch may still
//! change. Create, update (including activate/deactivate),
//! soft delete and redeem write audit entries in the same
//! transaction. `TA`, `EXAMINER` and `PLATFORM_ADMIN`
//! receive none of these permissions.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::teacher::handler::{
    audit_tx, caller_roles, has_role, permission_denied, require_center,
};

/// Roles that read the management list and redemption
/// history (RBAC matrix 3.7, narrowed: codes are secrets).
const READ_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that create, update and soft-delete codes.
const MANAGE_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Roles that validate a code at checkout.
const VALIDATE_ROLES: [&str; 6] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "STUDENT",
    "PARENT",
];
/// Roles that redeem a code (validate roles minus TEACHER).
const REDEEM_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "STUDENT",
    "PARENT",
];
/// Staff roles that may name any student of the center.
const STAFF_ROLES: [&str; 4] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
];

const DISCOUNT_TYPES: [&str; 2] = ["PERCENT", "FIXED"];
/// Largest money amount the schema accepts (integer VND).
const MAX_AMOUNT_VND: i64 = 1_000_000_000_000;
const MAX_USAGE_LIMIT: i32 = 1_000_000;
const MAX_COURSE_SCOPE: usize = 100;
const MAX_NAME_CHARS: usize = 160;
const MAX_DESCRIPTION_CHARS: usize = 1000;
const MAX_REFERENCE_CHARS: usize = 100;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One course a code is restricted to.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DiscountCourse {
    pub id: String,
    pub code: String,
    pub name: String,
}

/// One discount code as seen by center staff. `courses`
/// empty means the code applies to every course/order of
/// the center. `remainingUses` is null when the code has no
/// total usage limit; it is staff-only information and is
/// never part of a validate answer.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Discount {
    pub id: String,
    /// Code the student types, upper-case, unique among live
    /// codes of the center.
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    /// `PERCENT` or `FIXED`.
    pub discount_type: String,
    /// Whole percent 1-100 for `PERCENT`, integer VND for
    /// `FIXED`.
    pub discount_value: i64,
    /// Cap for percent codes; always null for `FIXED`.
    pub max_discount_amount_vnd: Option<i64>,
    pub min_order_amount_vnd: i64,
    pub starts_at: Option<String>,
    pub ends_at: Option<String>,
    pub usage_limit: Option<i32>,
    pub per_student_limit: Option<i32>,
    pub used_count: i32,
    pub remaining_uses: Option<i32>,
    pub is_active: bool,
    pub courses: Vec<DiscountCourse>,
    pub created_at: String,
    pub updated_at: String,
}

/// Create or fully update a discount code. On update the
/// code itself cannot change (omit it or send the same
/// code), and once the code has redemptions its value terms
/// (`discountType`, `discountValue`,
/// `maxDiscountAmountVnd`, `minOrderAmountVnd`) are frozen.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiscountRequest {
    /// Required on create; on update omit or repeat the
    /// current code. Normalized to upper-case.
    pub code: Option<String>,
    pub name: String,
    pub description: Option<String>,
    /// `PERCENT` or `FIXED`.
    pub discount_type: String,
    pub discount_value: i64,
    pub max_discount_amount_vnd: Option<i64>,
    pub min_order_amount_vnd: Option<i64>,
    /// RFC 3339 timestamp; null means no lower bound.
    pub starts_at: Option<String>,
    /// RFC 3339 timestamp, exclusive; null means no expiry.
    pub ends_at: Option<String>,
    pub usage_limit: Option<i32>,
    pub per_student_limit: Option<i32>,
    pub is_active: Option<bool>,
    /// Course scope; omitted or empty means every
    /// course/order of the center.
    pub course_ids: Option<Vec<String>>,
}

/// Validate or redeem one code for one order. With a
/// `courseId` the server prices the order from the course
/// tuition and ignores `orderAmountVnd`; without one
/// `orderAmountVnd` is required. A student acts for
/// themself (omit `studentId` or name themself), a parent
/// names a linked child, staff name the student (required
/// to redeem, optional to validate).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApplyDiscountRequest {
    pub code: String,
    pub order_amount_vnd: Option<i64>,
    pub course_id: Option<String>,
    pub student_id: Option<String>,
    /// Redeem only: caller order/invoice reference, unique
    /// per center; a repeat answers
    /// `DISCOUNT_ALREADY_APPLIED`.
    pub reference: Option<String>,
}

/// Server-computed amounts for one code and order. No
/// internal limits or remaining uses are exposed here.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DiscountQuote {
    pub code: String,
    pub name: String,
    pub discount_type: String,
    pub discount_value: i64,
    pub course_id: Option<String>,
    pub student_id: Option<String>,
    pub order_amount_vnd: i64,
    pub discount_amount_vnd: i64,
    pub final_amount_vnd: i64,
}

/// One spent use of a code, with the server-computed amount
/// snapshot taken at redeem time.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DiscountRedemption {
    pub id: String,
    pub discount_id: String,
    pub code: String,
    pub student_id: String,
    pub student_name: String,
    pub course_id: Option<String>,
    pub course_name: Option<String>,
    pub order_amount_vnd: i64,
    pub discount_amount_vnd: i64,
    pub final_amount_vnd: i64,
    pub reference: Option<String>,
    pub redeemed_by_id: String,
    pub redeemed_by_name: String,
    pub redeemed_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListDiscountsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub is_active: Option<bool>,
    /// `PERCENT` or `FIXED`.
    pub discount_type: Option<String>,
    /// Case-insensitive substring over code and name.
    pub q: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListRedemptionsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

// ---------------------------------------------------------------------
// Pure validation and amount computation
// ---------------------------------------------------------------------

/// Normalized, validated code terms ready to store.
#[derive(Clone, PartialEq, Eq, Debug)]
struct DiscountTerms {
    code: String,
    name: String,
    description: Option<String>,
    discount_type: String,
    discount_value: i64,
    max_discount_amount_vnd: Option<i64>,
    min_order_amount_vnd: i64,
    starts_at: Option<String>,
    ends_at: Option<String>,
    usage_limit: Option<i32>,
    per_student_limit: Option<i32>,
    is_active: bool,
    course_ids: Vec<String>,
}

/// Normalizes a presented code: trimmed and upper-cased,
/// then shape-checked (`A-Z`, `0-9`, `-`, `_`, 3-50
/// characters, starting alphanumeric).
pub(crate) fn normalize_code(raw: &str) -> Option<String> {
    let code = raw.trim().to_ascii_uppercase();
    let mut chars = code.chars();
    let first_ok = chars.next().is_some_and(|ch| ch.is_ascii_alphanumeric());
    if !first_ok || !(3..=50).contains(&code.len()) {
        return None;
    }
    if code
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        Some(code)
    } else {
        None
    }
}

fn trimmed_required(
    raw: &str,
    min_chars: usize,
    max_chars: usize,
    field: &'static str,
) -> Result<String, ApiError> {
    let value = raw.trim();
    let count = value.chars().count();
    if count < min_chars || count > max_chars {
        return Err(ApiError::validation(field));
    }
    Ok(value.to_string())
}

fn trimmed_optional(
    raw: Option<&str>,
    max_chars: usize,
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) if value.chars().count() <= max_chars => Ok(Some(value.to_string())),
        Some(_) => Err(ApiError::validation(field)),
    }
}

/// Shape check for an RFC 3339 timestamp; PostgreSQL parses
/// the value itself on insert. Mirrors the capstone module.
fn validate_timestamp(raw: &str, field: &'static str) -> Result<String, ApiError> {
    let value = raw.trim();
    let bytes = value.as_bytes();
    let digit = |index: usize| bytes.get(index).is_some_and(u8::is_ascii_digit);
    let shape_ok = value.len() >= 20
        && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
            .iter()
            .all(|index| digit(*index))
        && bytes.get(4) == Some(&b'-')
        && bytes.get(7) == Some(&b'-')
        && bytes.get(10) == Some(&b'T')
        && bytes.get(13) == Some(&b':')
        && bytes.get(16) == Some(&b':');
    if !shape_ok {
        return Err(ApiError::validation(field));
    }
    let part = |from: usize, to: usize| -> i64 { value[from..to].parse().unwrap_or(-1) };
    let (month, day, hour, minute, second) = (
        part(5, 7),
        part(8, 10),
        part(11, 13),
        part(14, 16),
        part(17, 19),
    );
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return Err(ApiError::validation(field));
    }
    Ok(value.to_string())
}

/// Epoch minutes of an RFC 3339 timestamp, for ordering the
/// validity window across offsets. Civil-date math, no
/// chrono dependency (mirrors the scheduling module).
fn timestamp_minutes(value: &str) -> Option<i64> {
    let (date, rest) = value.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    let (time, offset_minutes) = if let Some(stripped) = rest.strip_suffix('Z') {
        (stripped, 0i64)
    } else {
        let sign_at = rest.rfind(['+', '-'])?;
        let (time, offset) = rest.split_at(sign_at);
        let sign: i64 = if offset.starts_with('-') { -1 } else { 1 };
        let (offset_hour, offset_minute) = offset[1..].split_once(':')?;
        let offset = offset_hour.parse::<i64>().ok()? * 60 + offset_minute.parse::<i64>().ok()?;
        if offset > 14 * 60 {
            return None;
        }
        (time, sign * offset)
    };
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    // Howard Hinnant's days-from-civil algorithm.
    let shifted_year = if month <= 2 { year - 1 } else { year };
    let era = if shifted_year >= 0 {
        shifted_year
    } else {
        shifted_year - 399
    } / 400;
    let year_of_era = shifted_year - era * 400;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 1440 + hour * 60 + minute - offset_minutes)
}

fn validate_terms(
    body: &DiscountRequest,
    current_code: Option<&str>,
) -> Result<DiscountTerms, ApiError> {
    let code = match (&body.code, current_code) {
        (Some(raw), _) => normalize_code(raw).ok_or_else(|| {
            ApiError::validation(
                "code must be 3-50 characters of A-Z, 0-9, '-' or '_', starting alphanumeric.",
            )
        })?,
        (None, Some(current)) => current.to_string(),
        (None, None) => {
            return Err(ApiError::validation("code is required."));
        }
    };
    if let Some(current) = current_code {
        if code != current {
            return Err(ApiError::validation(
                "code cannot be changed; create a new discount code instead.",
            ));
        }
    }
    let name = trimmed_required(
        &body.name,
        2,
        MAX_NAME_CHARS,
        "name must be between 2 and 160 characters.",
    )?;
    let description = trimmed_optional(
        body.description.as_deref(),
        MAX_DESCRIPTION_CHARS,
        "description must be at most 1000 characters.",
    )?;
    if !DISCOUNT_TYPES.contains(&body.discount_type.as_str()) {
        return Err(ApiError::validation(
            "discountType must be PERCENT or FIXED.",
        ));
    }
    if body.discount_type == "PERCENT" {
        if !(1..=100).contains(&body.discount_value) {
            return Err(ApiError::validation(
                "discountValue must be a whole percent between 1 and 100 for PERCENT codes.",
            ));
        }
    } else {
        if !(1..=MAX_AMOUNT_VND).contains(&body.discount_value) {
            return Err(ApiError::validation(
                "discountValue must be an integer VND amount above 0 for FIXED codes.",
            ));
        }
        if body.max_discount_amount_vnd.is_some() {
            return Err(ApiError::validation(
                "maxDiscountAmountVnd only applies to PERCENT codes.",
            ));
        }
    }
    if let Some(cap) = body.max_discount_amount_vnd {
        if !(1..=MAX_AMOUNT_VND).contains(&cap) {
            return Err(ApiError::validation(
                "maxDiscountAmountVnd must be an integer VND amount above 0.",
            ));
        }
    }
    let min_order_amount_vnd = body.min_order_amount_vnd.unwrap_or(0);
    if !(0..=MAX_AMOUNT_VND).contains(&min_order_amount_vnd) {
        return Err(ApiError::validation(
            "minOrderAmountVnd must be an integer VND amount of 0 or more.",
        ));
    }
    let starts_at = body
        .starts_at
        .as_deref()
        .map(|raw| validate_timestamp(raw, "startsAt must be an RFC 3339 timestamp."))
        .transpose()?;
    let ends_at = body
        .ends_at
        .as_deref()
        .map(|raw| validate_timestamp(raw, "endsAt must be an RFC 3339 timestamp."))
        .transpose()?;
    if let (Some(start), Some(end)) = (&starts_at, &ends_at) {
        let ordered = match (timestamp_minutes(start), timestamp_minutes(end)) {
            (Some(start_minutes), Some(end_minutes)) => end_minutes > start_minutes,
            _ => false,
        };
        if !ordered {
            return Err(ApiError::validation("endsAt must be after startsAt."));
        }
    }
    for (limit, field) in [
        (
            body.usage_limit,
            "usageLimit must be between 1 and 1000000, or null for unlimited.",
        ),
        (
            body.per_student_limit,
            "perStudentLimit must be between 1 and 1000000, or null for unlimited.",
        ),
    ] {
        if let Some(limit) = limit {
            if !(1..=MAX_USAGE_LIMIT).contains(&limit) {
                return Err(ApiError::validation(field));
            }
        }
    }
    if let (Some(total), Some(per_student)) = (body.usage_limit, body.per_student_limit) {
        if per_student > total {
            return Err(ApiError::validation(
                "perStudentLimit cannot exceed usageLimit.",
            ));
        }
    }
    let mut course_ids: Vec<String> = Vec::new();
    for raw in body.course_ids.clone().unwrap_or_default() {
        let course_id = raw.trim().to_string();
        if uuid::Uuid::parse_str(&course_id).is_err() {
            return Err(course_not_found());
        }
        if !course_ids.contains(&course_id) {
            course_ids.push(course_id);
        }
    }
    if course_ids.len() > MAX_COURSE_SCOPE {
        return Err(ApiError::validation(
            "courseIds may list at most 100 courses.",
        ));
    }
    Ok(DiscountTerms {
        code,
        name,
        description,
        discount_type: body.discount_type.clone(),
        discount_value: body.discount_value,
        max_discount_amount_vnd: body.max_discount_amount_vnd,
        min_order_amount_vnd,
        starts_at,
        ends_at,
        usage_limit: body.usage_limit,
        per_student_limit: body.per_student_limit,
        is_active: body.is_active.unwrap_or(true),
        course_ids,
    })
}

/// Server-computed discount for one order: percent floored
/// to whole VND, then capped, never above the order amount.
fn compute_discount_amount(
    discount_type: &str,
    discount_value: i64,
    max_discount_amount_vnd: Option<i64>,
    order_amount_vnd: i64,
) -> i64 {
    let raw = if discount_type == "PERCENT" {
        order_amount_vnd.saturating_mul(discount_value) / 100
    } else {
        discount_value
    };
    let capped = match max_discount_amount_vnd {
        Some(cap) => raw.min(cap),
        None => raw,
    };
    capped.min(order_amount_vnd).max(0)
}

/// Why a code cannot apply to one order; mapped to the
/// stable error codes of api-error-codes.md section 6.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DiscountRejection {
    /// Unknown, inactive, not yet started or expired: one
    /// generic answer, never which one.
    Invalid,
    /// Course outside the code's scope.
    CourseScope,
    /// Order below the minimum amount.
    MinOrder,
    /// Total usage limit spent.
    TotalLimit,
    /// This student already spent their per-student limit.
    PerStudentLimit,
    /// The computed discount rounds to zero VND.
    ZeroDiscount,
}

/// Facts about one stored code that the pure evaluation
/// needs; the window flags and counts come from the row.
pub(crate) struct StoredDiscount {
    pub(crate) id: String,
    pub(crate) code: String,
    pub(crate) name: String,
    pub(crate) discount_type: String,
    pub(crate) discount_value: i64,
    pub(crate) max_discount_amount_vnd: Option<i64>,
    pub(crate) min_order_amount_vnd: i64,
    pub(crate) usage_limit: Option<i32>,
    pub(crate) per_student_limit: Option<i32>,
    pub(crate) used_count: i32,
    pub(crate) is_active: bool,
    pub(crate) started: bool,
    pub(crate) not_ended: bool,
    pub(crate) course_ids: Vec<String>,
}

/// Checks one code against one order and returns the
/// discount amount. `student_used_count` is `None` when no
/// student is named (staff validation), which skips the
/// per-student limit.
pub(crate) fn evaluate_discount(
    discount: &StoredDiscount,
    order_amount_vnd: i64,
    course_id: Option<&str>,
    student_used_count: Option<i64>,
) -> Result<i64, DiscountRejection> {
    if !discount.is_active || !discount.started || !discount.not_ended {
        return Err(DiscountRejection::Invalid);
    }
    if !discount.course_ids.is_empty() {
        match course_id {
            Some(course) if discount.course_ids.iter().any(|id| id == course) => {}
            _ => return Err(DiscountRejection::CourseScope),
        }
    }
    if order_amount_vnd < discount.min_order_amount_vnd {
        return Err(DiscountRejection::MinOrder);
    }
    if let Some(limit) = discount.usage_limit {
        if discount.used_count >= limit {
            return Err(DiscountRejection::TotalLimit);
        }
    }
    if let (Some(limit), Some(used)) = (discount.per_student_limit, student_used_count) {
        if used >= i64::from(limit) {
            return Err(DiscountRejection::PerStudentLimit);
        }
    }
    let amount = compute_discount_amount(
        &discount.discount_type,
        discount.discount_value,
        discount.max_discount_amount_vnd,
        order_amount_vnd,
    );
    if amount <= 0 {
        return Err(DiscountRejection::ZeroDiscount);
    }
    Ok(amount)
}

/// Which student a validate/redeem acts for, from the
/// caller's roles alone; existence and parent-link checks
/// run against the database afterwards. Staff may name any
/// student; a student only themself; a parent names the
/// child (required to redeem). `Ok(None)` is a staff or
/// parent validation without a named student.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the required flag distinguishes redeem from validate"
)]
fn resolve_student_id(
    roles: &[String],
    caller_id: &str,
    requested: Option<&str>,
    required: bool,
) -> Result<Option<String>, ApiError> {
    let requested = requested.map(str::trim).filter(|value| !value.is_empty());
    if has_role(roles, &STAFF_ROLES) {
        return match (requested, required) {
            (Some(student), _) => Ok(Some(student.to_string())),
            (None, true) => Err(ApiError::validation(
                "studentId is required to redeem a discount code.",
            )),
            (None, false) => Ok(None),
        };
    }
    if has_role(roles, &["STUDENT"]) {
        return match requested {
            None => Ok(Some(caller_id.to_string())),
            Some(student) if student == caller_id => Ok(Some(student.to_string())),
            Some(_) => Err(permission_denied()),
        };
    }
    // Parent: names a linked child; the link is verified
    // against the database.
    match (requested, required) {
        (Some(student), _) => Ok(Some(student.to_string())),
        (None, true) => Err(ApiError::validation(
            "studentId is required to redeem a discount code.",
        )),
        (None, false) => Ok(None),
    }
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn discount_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "DISCOUNT_NOT_FOUND",
        "Discount code was not found.",
    )
}

fn course_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "COURSE_NOT_FOUND",
        "Course not found.",
    )
}

fn user_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "USER_NOT_FOUND", "User not found.")
}

fn code_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "DISCOUNT_CODE_ALREADY_EXISTS",
        "A live discount code with this code already exists in the center.",
    )
}

pub(crate) fn rejection_error(rejection: DiscountRejection, discount: &StoredDiscount) -> ApiError {
    match rejection {
        DiscountRejection::Invalid => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "DISCOUNT_CODE_INVALID",
            "This discount code is not valid.",
        ),
        DiscountRejection::CourseScope => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "DISCOUNT_NOT_APPLICABLE",
            "This discount code does not apply to this course.",
        ),
        DiscountRejection::MinOrder => {
            let mut error = ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "DISCOUNT_NOT_APPLICABLE",
                "The order amount is below the minimum for this discount code.",
            );
            error.details = Some(serde_json::json!({
                "minOrderAmountVnd": discount.min_order_amount_vnd,
            }));
            error
        }
        DiscountRejection::ZeroDiscount => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "DISCOUNT_NOT_APPLICABLE",
            "This discount code does not reduce this order amount.",
        ),
        DiscountRejection::TotalLimit => {
            let mut error = ApiError::new(
                StatusCode::CONFLICT,
                "DISCOUNT_USAGE_LIMIT_REACHED",
                "This discount code has no uses left.",
            );
            error.details = Some(serde_json::json!({ "limitScope": "total" }));
            error
        }
        DiscountRejection::PerStudentLimit => {
            let mut error = ApiError::new(
                StatusCode::CONFLICT,
                "DISCOUNT_USAGE_LIMIT_REACHED",
                "This student has already used this discount code the maximum number of times.",
            );
            error.details = Some(serde_json::json!({ "limitScope": "perStudent" }));
            error
        }
    }
}

/// Requires the given permission, a center scope and one of
/// the matrix roles; returns caller, center id and roles.
async fn require_discounts(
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

/// Management columns; the course scope rides along as two
/// aligned arrays ordered by course code.
const DISCOUNT_COLUMNS: &str = "d.id::text AS id, d.code, d.name, d.description, \
     d.discount_type, d.discount_value, d.max_discount_amount_vnd, \
     d.min_order_amount_vnd, d.starts_at::text AS starts_at, \
     d.ends_at::text AS ends_at, d.usage_limit, d.per_student_limit, \
     d.used_count, d.is_active, \
     COALESCE((SELECT array_agg(co.id::text ORDER BY co.code) \
         FROM discount_courses dc \
         JOIN courses co ON co.id = dc.course_id \
         WHERE dc.discount_id = d.id AND dc.deleted_at IS NULL \
           AND co.deleted_at IS NULL), '{}'::text[]) AS course_ids, \
     COALESCE((SELECT array_agg(co.code ORDER BY co.code) \
         FROM discount_courses dc \
         JOIN courses co ON co.id = dc.course_id \
         WHERE dc.discount_id = d.id AND dc.deleted_at IS NULL \
           AND co.deleted_at IS NULL), '{}'::text[]) AS course_codes, \
     COALESCE((SELECT array_agg(co.name ORDER BY co.code) \
         FROM discount_courses dc \
         JOIN courses co ON co.id = dc.course_id \
         WHERE dc.discount_id = d.id AND dc.deleted_at IS NULL \
           AND co.deleted_at IS NULL), '{}'::text[]) AS course_names, \
     d.created_at::text AS created_at, d.updated_at::text AS updated_at";

fn discount_from_row(row: &sqlx::postgres::PgRow) -> Result<Discount, ApiError> {
    let usage_limit: Option<i32> = row.try_get("usage_limit")?;
    let used_count: i32 = row.try_get("used_count")?;
    let course_ids: Vec<String> = row.try_get("course_ids")?;
    let course_codes: Vec<String> = row.try_get("course_codes")?;
    let course_names: Vec<String> = row.try_get("course_names")?;
    let courses = course_ids
        .into_iter()
        .zip(course_codes)
        .zip(course_names)
        .map(|((id, code), name)| DiscountCourse { id, code, name })
        .collect();
    Ok(Discount {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        discount_type: row.try_get("discount_type")?,
        discount_value: row.try_get("discount_value")?,
        max_discount_amount_vnd: row.try_get("max_discount_amount_vnd")?,
        min_order_amount_vnd: row.try_get("min_order_amount_vnd")?,
        starts_at: row.try_get("starts_at")?,
        ends_at: row.try_get("ends_at")?,
        usage_limit,
        per_student_limit: row.try_get("per_student_limit")?,
        used_count,
        remaining_uses: usage_limit.map(|limit| (limit - used_count).max(0)),
        is_active: row.try_get("is_active")?,
        courses,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_discount(
    state: &AppState,
    center_id: &str,
    discount_id: &str,
) -> Result<Discount, ApiError> {
    if uuid::Uuid::parse_str(discount_id).is_err() {
        return Err(discount_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {DISCOUNT_COLUMNS} FROM discounts d \
         WHERE d.id = $1::uuid AND d.center_id = $2::uuid \
           AND d.deleted_at IS NULL"
    )))
    .bind(discount_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => discount_from_row(&row),
        None => Err(discount_not_found()),
    }
}

/// Stored-code facts for validate/redeem, including the
/// window flags evaluated by the database clock.
pub(crate) const STORED_COLUMNS: &str = "d.id::text AS id, d.code, d.name, d.discount_type, \
     d.discount_value, d.max_discount_amount_vnd, d.min_order_amount_vnd, \
     d.usage_limit, d.per_student_limit, d.used_count, d.is_active, \
     (d.starts_at IS NULL OR d.starts_at <= now()) AS started, \
     (d.ends_at IS NULL OR d.ends_at > now()) AS not_ended, \
     COALESCE((SELECT array_agg(dc.course_id::text) \
         FROM discount_courses dc \
         JOIN courses co ON co.id = dc.course_id \
         WHERE dc.discount_id = d.id AND dc.deleted_at IS NULL \
           AND co.deleted_at IS NULL), '{}'::text[]) AS course_ids";

pub(crate) fn stored_from_row(row: &sqlx::postgres::PgRow) -> Result<StoredDiscount, ApiError> {
    Ok(StoredDiscount {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        name: row.try_get("name")?,
        discount_type: row.try_get("discount_type")?,
        discount_value: row.try_get("discount_value")?,
        max_discount_amount_vnd: row.try_get("max_discount_amount_vnd")?,
        min_order_amount_vnd: row.try_get("min_order_amount_vnd")?,
        usage_limit: row.try_get("usage_limit")?,
        per_student_limit: row.try_get("per_student_limit")?,
        used_count: row.try_get("used_count")?,
        is_active: row.try_get("is_active")?,
        started: row.try_get("started")?,
        not_ended: row.try_get("not_ended")?,
        course_ids: row.try_get("course_ids")?,
    })
}

/// Verifies every scoped course exists live in the center.
async fn verify_course_scope(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    course_ids: &[String],
) -> Result<(), ApiError> {
    if course_ids.is_empty() {
        return Ok(());
    }
    let found: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM courses \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND id::text = ANY($2)",
    )
    .bind(center_id)
    .bind(course_ids)
    .fetch_one(&mut **tx)
    .await?;
    if found != i64::try_from(course_ids.len()).unwrap_or(-1) {
        return Err(course_not_found());
    }
    Ok(())
}

/// Replaces the live course scope of one code inside the
/// caller's transaction: rows leaving the scope are soft
/// deleted, rows entering it are inserted (a previously
/// removed course gets a fresh row, history stays).
async fn replace_course_scope(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    discount_id: &str,
    course_ids: &[String],
    caller_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE discount_courses \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE discount_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL AND NOT (course_id::text = ANY($4))",
    )
    .bind(discount_id)
    .bind(center_id)
    .bind(caller_id)
    .bind(course_ids)
    .execute(&mut **tx)
    .await?;
    for course_id in course_ids {
        sqlx::query(
            "INSERT INTO discount_courses \
                 (center_id, discount_id, course_id, created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $4::uuid) \
             ON CONFLICT (discount_id, course_id) \
                 WHERE deleted_at IS NULL DO NOTHING",
        )
        .bind(center_id)
        .bind(discount_id)
        .bind(course_id)
        .bind(caller_id)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Verifies the named student exists in the center with the
/// STUDENT role, and that a parent caller is linked to them.
pub(crate) async fn verify_student(
    state: &AppState,
    center_id: &str,
    caller: &Authorized,
    roles: &[String],
    student_id: &str,
) -> Result<(), ApiError> {
    if uuid::Uuid::parse_str(student_id).is_err() {
        return Err(user_not_found());
    }
    let known: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users u \
           WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
             AND EXISTS(SELECT 1 FROM user_roles ur \
                   JOIN roles r ON r.id = ur.role_id \
                   WHERE ur.user_id = u.id AND r.code = 'STUDENT'))",
    )
    .bind(student_id)
    .bind(center_id)
    .fetch_one(&state.pool)
    .await?;
    if !known {
        return Err(user_not_found());
    }
    if !has_role(roles, &STAFF_ROLES) && has_role(roles, &["PARENT"]) {
        let linked: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM parent_student_links \
               WHERE parent_user_id = $1::uuid \
                 AND student_user_id = $2::uuid \
                 AND center_id = $3::uuid AND deleted_at IS NULL)",
        )
        .bind(caller.user_id())
        .bind(student_id)
        .bind(center_id)
        .fetch_one(&state.pool)
        .await?;
        if !linked {
            return Err(user_not_found());
        }
    }
    Ok(())
}

/// Resolves the order amount: with a course, the server
/// prices the order from the listed tuition (non-staff
/// callers only see published courses, like the catalog);
/// without one, the caller-stated amount is required.
async fn resolve_order_amount(
    state: &AppState,
    center_id: &str,
    roles: &[String],
    body: &ApplyDiscountRequest,
) -> Result<(Option<String>, i64), ApiError> {
    if let Some(course_id) = body
        .course_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        if uuid::Uuid::parse_str(course_id).is_err() {
            return Err(course_not_found());
        }
        let row = sqlx::query(
            "SELECT tuition_fee_vnd, status FROM courses \
                 WHERE id = $1::uuid AND center_id = $2::uuid \
                   AND deleted_at IS NULL",
        )
        .bind(course_id)
        .bind(center_id)
        .fetch_optional(&state.pool)
        .await?;
        let Some(row) = row else {
            return Err(course_not_found());
        };
        let status: String = row.try_get("status")?;
        if !has_role(roles, &STAFF_ROLES) && status != "published" {
            return Err(course_not_found());
        }
        let tuition: i64 = row.try_get("tuition_fee_vnd")?;
        if tuition <= 0 {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "DISCOUNT_NOT_APPLICABLE",
                "This course has no tuition amount to discount.",
            ));
        }
        Ok((Some(course_id.to_string()), tuition))
    } else {
        let amount = body.order_amount_vnd.ok_or_else(|| {
            ApiError::validation("orderAmountVnd is required when courseId is not given.")
        })?;
        if !(1..=MAX_AMOUNT_VND).contains(&amount) {
            return Err(ApiError::validation(
                "orderAmountVnd must be an integer VND amount above 0.",
            ));
        }
        Ok((None, amount))
    }
}

async fn student_used_count(
    state: &AppState,
    center_id: &str,
    discount_id: &str,
    student_id: &str,
) -> Result<i64, ApiError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM discount_redemptions \
         WHERE center_id = $1::uuid AND discount_id = $2::uuid \
           AND student_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(discount_id)
    .bind(student_id)
    .fetch_one(&state.pool)
    .await?;
    Ok(count)
}

fn quote(
    discount: &StoredDiscount,
    course_id: Option<String>,
    student_id: Option<String>,
    order_amount_vnd: i64,
    discount_amount_vnd: i64,
) -> DiscountQuote {
    DiscountQuote {
        code: discount.code.clone(),
        name: discount.name.clone(),
        discount_type: discount.discount_type.clone(),
        discount_value: discount.discount_value,
        course_id,
        student_id,
        order_amount_vnd,
        discount_amount_vnd,
        final_amount_vnd: order_amount_vnd - discount_amount_vnd,
    }
}

// ---------------------------------------------------------------------
// Endpoints: management
// ---------------------------------------------------------------------

/// `GET /api/v1/discounts` — management list, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/discounts",
    tag = "discounts",
    description = "List discount codes of the caller's center, newest first, paginated page/perPage (default 20, max 100), filtered by isActive, discountType (PERCENT/FIXED) and free-text q over code and name. Each row carries its course scope (empty means every course/order), usedCount and remainingUses (null when unlimited). A code is a secret worth money, so only SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR read this list; students and parents only validate a code they were given. Requires permission discounts:read.",
    params(ListDiscountsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of discount codes", body = Envelope<Vec<Discount>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_discounts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListDiscountsQuery>,
) -> Result<Json<Envelope<Vec<Discount>>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_discounts(&state, &headers, "discounts:read", &READ_ROLES).await?;
    if let Some(discount_type) = query.discount_type.as_deref() {
        if !DISCOUNT_TYPES.contains(&discount_type) {
            return Err(ApiError::validation(
                "discountType must be PERCENT or FIXED.",
            ));
        }
    }
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "d.center_id = $1::uuid AND d.deleted_at IS NULL \
         AND ($2::boolean IS NULL OR d.is_active = $2) \
         AND ($3::text IS NULL OR d.discount_type = $3) \
         AND ($4::text IS NULL \
              OR d.code ILIKE '%' || $4 || '%' \
              OR d.name ILIKE '%' || $4 || '%')";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM discounts d WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(query.is_active)
    .bind(query.discount_type.as_deref())
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {DISCOUNT_COLUMNS} FROM discounts d \
         WHERE {scope} \
         ORDER BY d.created_at DESC, d.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(query.is_active)
    .bind(query.discount_type.as_deref())
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut discounts = Vec::with_capacity(rows.len());
    for row in &rows {
        discounts.push(discount_from_row(row)?);
    }
    Ok(Envelope::paged(discounts, page_meta(page, per_page, total)))
}

/// `POST /api/v1/discounts` — create one code.
#[utoipa::path(
    post,
    path = "/api/v1/discounts",
    tag = "discounts",
    description = "Create a discount code for the caller's center: code (3-50 characters, normalized to upper-case, unique among live codes of the center, a duplicate answers 409 DISCOUNT_CODE_ALREADY_EXISTS), name, PERCENT value 1-100 with an optional maxDiscountAmountVnd cap or FIXED integer-VND value, minOrderAmountVnd, optional [startsAt, endsAt) RFC 3339 validity window, optional usageLimit and perStudentLimit (null means unlimited), isActive switch and an optional courseIds scope (empty means every course/order; a course outside the center answers COURSE_NOT_FOUND). Requires permission discounts:create (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = DiscountRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created discount code", body = Envelope<Discount>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_discount(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<DiscountRequest>,
) -> Result<(StatusCode, Json<Envelope<Discount>>), ApiError> {
    let (caller, center_id, _roles) =
        require_discounts(&state, &headers, "discounts:create", &MANAGE_ROLES).await?;
    let terms = validate_terms(&body, None)?;
    let mut tx = state.pool.begin().await?;
    verify_course_scope(&mut tx, &center_id, &terms.course_ids).await?;
    let inserted = sqlx::query_scalar(
        "INSERT INTO discounts \
             (center_id, code, name, description, discount_type, \
              discount_value, max_discount_amount_vnd, \
              min_order_amount_vnd, starts_at, ends_at, usage_limit, \
              per_student_limit, is_active, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, \
                 $9::timestamptz, $10::timestamptz, $11, $12, $13, \
                 $14::uuid, $14::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&terms.code)
    .bind(&terms.name)
    .bind(terms.description.as_deref())
    .bind(&terms.discount_type)
    .bind(terms.discount_value)
    .bind(terms.max_discount_amount_vnd)
    .bind(terms.min_order_amount_vnd)
    .bind(terms.starts_at.as_deref())
    .bind(terms.ends_at.as_deref())
    .bind(terms.usage_limit)
    .bind(terms.per_student_limit)
    .bind(terms.is_active)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await;
    let discount_id: String = match inserted {
        Ok(id) => id,
        Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
            return Err(code_already_exists());
        }
        Err(error) => return Err(error.into()),
    };
    replace_course_scope(
        &mut tx,
        &center_id,
        &discount_id,
        &terms.course_ids,
        caller.user_id(),
    )
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "discount.created",
        "discount",
        &discount_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_discount(&state, &center_id, &discount_id).await?),
    ))
}

/// `GET /api/v1/discounts/{id}` — one code for staff.
#[utoipa::path(
    get,
    path = "/api/v1/discounts/{id}",
    tag = "discounts",
    description = "One discount code of the caller's center with its course scope, usedCount and remainingUses. A code outside the center answers DISCOUNT_NOT_FOUND. Requires permission discounts:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "Discount id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Discount code", body = Envelope<Discount>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_discount(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(discount_id): Path<String>,
) -> Result<Json<Envelope<Discount>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_discounts(&state, &headers, "discounts:read", &READ_ROLES).await?;
    Ok(Envelope::ok(
        load_discount(&state, &center_id, &discount_id).await?,
    ))
}

/// `PUT /api/v1/discounts/{id}` — full update, including
/// the activate/deactivate switch.
#[utoipa::path(
    put,
    path = "/api/v1/discounts/{id}",
    tag = "discounts",
    description = "Fully update a discount code, including the isActive switch (deactivating stops new validations/redemptions immediately, history stays). The code itself cannot change. Once the code has redemptions its value terms (discountType, discountValue, maxDiscountAmountVnd, minOrderAmountVnd) are frozen so history is never repriced, answering 422 INVALID_STATE_TRANSITION; name, description, validity window, limits (usageLimit may not drop below the already used count), course scope and the active switch may still change. Requires permission discounts:update (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Discount id (UUID)")),
    request_body = DiscountRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated discount code", body = Envelope<Discount>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_discount(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(discount_id): Path<String>,
    Json(body): Json<DiscountRequest>,
) -> Result<Json<Envelope<Discount>>, ApiError> {
    let (caller, center_id, _roles) =
        require_discounts(&state, &headers, "discounts:update", &MANAGE_ROLES).await?;
    if uuid::Uuid::parse_str(&discount_id).is_err() {
        return Err(discount_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let current_row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {DISCOUNT_COLUMNS} FROM discounts d \
         WHERE d.id = $1::uuid AND d.center_id = $2::uuid \
           AND d.deleted_at IS NULL FOR UPDATE OF d"
    )))
    .bind(&discount_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(current_row) = current_row else {
        return Err(discount_not_found());
    };
    let current = discount_from_row(&current_row)?;
    let terms = validate_terms(&body, Some(&current.code))?;
    if current.used_count > 0
        && (terms.discount_type != current.discount_type
            || terms.discount_value != current.discount_value
            || terms.max_discount_amount_vnd != current.max_discount_amount_vnd
            || terms.min_order_amount_vnd != current.min_order_amount_vnd)
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "A discount code that has been redeemed keeps its value terms; create a new code for different terms.",
        ));
    }
    if let Some(limit) = terms.usage_limit {
        if limit < current.used_count {
            return Err(ApiError::validation(
                "usageLimit cannot be below the already used count.",
            ));
        }
    }
    verify_course_scope(&mut tx, &center_id, &terms.course_ids).await?;
    sqlx::query(
        "UPDATE discounts \
         SET name = $3, description = $4, discount_type = $5, \
             discount_value = $6, max_discount_amount_vnd = $7, \
             min_order_amount_vnd = $8, starts_at = $9::timestamptz, \
             ends_at = $10::timestamptz, usage_limit = $11, \
             per_student_limit = $12, is_active = $13, \
             updated_at = now(), updated_by = $14::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&discount_id)
    .bind(&center_id)
    .bind(&terms.name)
    .bind(terms.description.as_deref())
    .bind(&terms.discount_type)
    .bind(terms.discount_value)
    .bind(terms.max_discount_amount_vnd)
    .bind(terms.min_order_amount_vnd)
    .bind(terms.starts_at.as_deref())
    .bind(terms.ends_at.as_deref())
    .bind(terms.usage_limit)
    .bind(terms.per_student_limit)
    .bind(terms.is_active)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    replace_course_scope(
        &mut tx,
        &center_id,
        &discount_id,
        &terms.course_ids,
        caller.user_id(),
    )
    .await?;
    let action = if terms.is_active == current.is_active {
        "discount.updated"
    } else if terms.is_active {
        "discount.activated"
    } else {
        "discount.deactivated"
    };
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        action,
        "discount",
        &discount_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_discount(&state, &center_id, &discount_id).await?,
    ))
}

/// `DELETE /api/v1/discounts/{id}` — soft delete.
#[utoipa::path(
    delete,
    path = "/api/v1/discounts/{id}",
    tag = "discounts",
    description = "Soft-delete a discount code and its course scope; the code stops validating immediately, redemption history stays attached to the deleted row, and the same code text may be created again afterwards. Requires permission discounts:delete (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Discount id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_discount(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(discount_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let (caller, center_id, _roles) =
        require_discounts(&state, &headers, "discounts:delete", &MANAGE_ROLES).await?;
    if uuid::Uuid::parse_str(&discount_id).is_err() {
        return Err(discount_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let deleted = sqlx::query(
        "UPDATE discounts \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&discount_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if deleted.rows_affected() == 0 {
        return Err(discount_not_found());
    }
    sqlx::query(
        "UPDATE discount_courses \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE discount_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&discount_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "discount.deleted",
        "discount",
        &discount_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/discounts/{id}/redemptions` — spent uses.
#[utoipa::path(
    get,
    path = "/api/v1/discounts/{id}/redemptions",
    tag = "discounts",
    description = "Redemption history of one discount code, newest first, paginated page/perPage (default 20, max 100): student, course, the server-computed order/discount/final amounts, caller reference and who redeemed it. Requires permission discounts:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "Discount id (UUID)"), ListRedemptionsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of redemptions", body = Envelope<Vec<DiscountRedemption>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_discount_redemptions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(discount_id): Path<String>,
    Query(query): Query<ListRedemptionsQuery>,
) -> Result<Json<Envelope<Vec<DiscountRedemption>>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_discounts(&state, &headers, "discounts:read", &READ_ROLES).await?;
    // Existence/scope check first so another center's code
    // answers DISCOUNT_NOT_FOUND, not an empty page.
    let _discount = load_discount(&state, &center_id, &discount_id).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM discount_redemptions \
         WHERE center_id = $1::uuid AND discount_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .bind(&discount_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(
        "SELECT r.id::text AS id, r.discount_id::text AS discount_id, \
             d.code, r.student_id::text AS student_id, \
             su.full_name AS student_name, \
             r.course_id::text AS course_id, co.name AS course_name, \
             r.order_amount_vnd, r.discount_amount_vnd, \
             r.final_amount_vnd, r.reference, \
             r.redeemed_by::text AS redeemed_by_id, \
             ru.full_name AS redeemed_by_name, \
             r.redeemed_at::text AS redeemed_at \
         FROM discount_redemptions r \
         JOIN discounts d ON d.id = r.discount_id \
         JOIN users su ON su.id = r.student_id \
         LEFT JOIN courses co ON co.id = r.course_id \
         JOIN users ru ON ru.id = r.redeemed_by \
         WHERE r.center_id = $1::uuid AND r.discount_id = $2::uuid \
           AND r.deleted_at IS NULL \
         ORDER BY r.redeemed_at DESC, r.id DESC \
         LIMIT $3 OFFSET $4",
    )
    .bind(&center_id)
    .bind(&discount_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut redemptions = Vec::with_capacity(rows.len());
    for row in &rows {
        redemptions.push(redemption_from_row(row)?);
    }
    Ok(Envelope::paged(
        redemptions,
        page_meta(page, per_page, total),
    ))
}

fn redemption_from_row(row: &sqlx::postgres::PgRow) -> Result<DiscountRedemption, ApiError> {
    Ok(DiscountRedemption {
        id: row.try_get("id")?,
        discount_id: row.try_get("discount_id")?,
        code: row.try_get("code")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        course_id: row.try_get("course_id")?,
        course_name: row.try_get("course_name")?,
        order_amount_vnd: row.try_get("order_amount_vnd")?,
        discount_amount_vnd: row.try_get("discount_amount_vnd")?,
        final_amount_vnd: row.try_get("final_amount_vnd")?,
        reference: row.try_get("reference")?,
        redeemed_by_id: row.try_get("redeemed_by_id")?,
        redeemed_by_name: row.try_get("redeemed_by_name")?,
        redeemed_at: row.try_get("redeemed_at")?,
    })
}

// ---------------------------------------------------------------------
// Endpoints: validate and redeem
// ---------------------------------------------------------------------

/// `POST /api/v1/discounts/validate` — check a code and
/// compute amounts without consuming a use.
#[utoipa::path(
    post,
    path = "/api/v1/discounts/validate",
    tag = "discounts",
    description = "Validate one discount code for one order and return the server-computed orderAmountVnd, discountAmountVnd and finalAmountVnd, without consuming a use. With courseId the server prices the order from the course tuition and ignores orderAmountVnd; without one orderAmountVnd is required. A student validates for themself, a parent for a linked child, staff optionally naming the student (the per-student limit is checked only when a student is named). Unknown, inactive, not-yet-started and expired codes all answer 422 DISCOUNT_CODE_INVALID; a course outside the code scope or an order below the minimum answers 422 DISCOUNT_NOT_APPLICABLE; spent total/per-student limits answer 409 DISCOUNT_USAGE_LIMIT_REACHED. Internal limits and remaining uses are never exposed. Requires permission discounts:validate.",
    request_body = ApplyDiscountRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Computed discount quote", body = Envelope<DiscountQuote>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn validate_discount(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ApplyDiscountRequest>,
) -> Result<Json<Envelope<DiscountQuote>>, ApiError> {
    let (caller, center_id, roles) =
        require_discounts(&state, &headers, "discounts:validate", &VALIDATE_ROLES).await?;
    let Some(code) = normalize_code(&body.code) else {
        return Err(rejection_error(DiscountRejection::Invalid, &empty_stored()));
    };
    let student_id =
        resolve_student_id(&roles, caller.user_id(), body.student_id.as_deref(), false)?;
    if let Some(student) = &student_id {
        verify_student(&state, &center_id, &caller, &roles, student).await?;
    }
    let (course_id, order_amount_vnd) =
        resolve_order_amount(&state, &center_id, &roles, &body).await?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {STORED_COLUMNS} FROM discounts d \
         WHERE d.center_id = $1::uuid AND d.code = $2 \
           AND d.deleted_at IS NULL"
    )))
    .bind(&center_id)
    .bind(&code)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(rejection_error(DiscountRejection::Invalid, &empty_stored()));
    };
    let discount = stored_from_row(&row)?;
    let student_used = match &student_id {
        Some(student) => Some(student_used_count(&state, &center_id, &discount.id, student).await?),
        None => None,
    };
    let discount_amount_vnd = evaluate_discount(
        &discount,
        order_amount_vnd,
        course_id.as_deref(),
        student_used,
    )
    .map_err(|rejection| rejection_error(rejection, &discount))?;
    Ok(Envelope::ok(quote(
        &discount,
        course_id,
        student_id,
        order_amount_vnd,
        discount_amount_vnd,
    )))
}

/// Placeholder for the generic invalid-code answer when no
/// stored row exists to describe.
fn empty_stored() -> StoredDiscount {
    StoredDiscount {
        id: String::new(),
        code: String::new(),
        name: String::new(),
        discount_type: String::new(),
        discount_value: 0,
        max_discount_amount_vnd: None,
        min_order_amount_vnd: 0,
        usage_limit: None,
        per_student_limit: None,
        used_count: 0,
        is_active: false,
        started: false,
        not_ended: false,
        course_ids: Vec::new(),
    }
}

/// `POST /api/v1/discounts/redeem` — spend exactly one use.
#[utoipa::path(
    post,
    path = "/api/v1/discounts/redeem",
    tag = "discounts",
    description = "Redeem one discount code for one order, spending exactly one use: the discount row is locked, every condition is re-checked, the redemption snapshot (student, optional course, server-computed order/discount/final amounts, optional caller reference) is inserted and the used counter incremented in the same transaction with an audit entry, so racing checkouts for the last use cannot both succeed. A student redeems for themself, a parent for a linked child, staff for a named student; TEACHER may validate but not redeem. The optional reference (future invoice/order reference) is unique per center: redeeming again with the same reference answers 409 DISCOUNT_ALREADY_APPLIED. Other answers mirror validate. Requires permission discounts:redeem.",
    request_body = ApplyDiscountRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded redemption", body = Envelope<DiscountRedemption>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn redeem_discount(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ApplyDiscountRequest>,
) -> Result<(StatusCode, Json<Envelope<DiscountRedemption>>), ApiError> {
    let (caller, center_id, roles) =
        require_discounts(&state, &headers, "discounts:redeem", &REDEEM_ROLES).await?;
    let Some(code) = normalize_code(&body.code) else {
        return Err(rejection_error(DiscountRejection::Invalid, &empty_stored()));
    };
    let reference = trimmed_optional(
        body.reference.as_deref(),
        MAX_REFERENCE_CHARS,
        "reference must be at most 100 characters.",
    )?;
    let student_id =
        resolve_student_id(&roles, caller.user_id(), body.student_id.as_deref(), true)?
            .ok_or_else(|| {
                ApiError::validation("studentId is required to redeem a discount code.")
            })?;
    verify_student(&state, &center_id, &caller, &roles, &student_id).await?;
    let (course_id, mut order_amount_vnd) =
        resolve_order_amount(&state, &center_id, &roles, &body).await?;

    let mut tx = state.pool.begin().await?;
    // Lock the code row first: every redeem of this code
    // serializes here, so the limit checks below and the
    // counter increment cannot race a second checkout.
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {STORED_COLUMNS} FROM discounts d \
         WHERE d.center_id = $1::uuid AND d.code = $2 \
           AND d.deleted_at IS NULL FOR UPDATE OF d"
    )))
    .bind(&center_id)
    .bind(&code)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(rejection_error(DiscountRejection::Invalid, &empty_stored()));
    };
    let discount = stored_from_row(&row)?;
    if let Some(reference_value) = &reference {
        let already: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM discount_redemptions \
               WHERE center_id = $1::uuid AND reference = $2 \
                 AND deleted_at IS NULL)",
        )
        .bind(&center_id)
        .bind(reference_value)
        .fetch_one(&mut *tx)
        .await?;
        if already {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "DISCOUNT_ALREADY_APPLIED",
                "A discount has already been applied for this reference.",
            ));
        }
    }
    // Re-price from the course inside the transaction so a
    // tuition change cannot slip between resolve and redeem.
    if let Some(course) = &course_id {
        let tuition: Option<i64> = sqlx::query_scalar(
            "SELECT tuition_fee_vnd FROM courses \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL",
        )
        .bind(course)
        .bind(&center_id)
        .fetch_optional(&mut *tx)
        .await?;
        match tuition {
            Some(amount) if amount > 0 => order_amount_vnd = amount,
            _ => return Err(course_not_found()),
        }
    }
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
    let discount_amount_vnd = evaluate_discount(
        &discount,
        order_amount_vnd,
        course_id.as_deref(),
        Some(student_used),
    )
    .map_err(|rejection| rejection_error(rejection, &discount))?;
    let inserted = sqlx::query_scalar(
        "INSERT INTO discount_redemptions \
             (center_id, discount_id, student_id, course_id, \
              order_amount_vnd, discount_amount_vnd, \
              final_amount_vnd, reference, redeemed_by, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, \
                 $7, $8, $9::uuid, $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&discount.id)
    .bind(&student_id)
    .bind(course_id.as_deref())
    .bind(order_amount_vnd)
    .bind(discount_amount_vnd)
    .bind(order_amount_vnd - discount_amount_vnd)
    .bind(reference.as_deref())
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await;
    let redemption_id: String = match inserted {
        Ok(id) => id,
        Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "DISCOUNT_ALREADY_APPLIED",
                "A discount has already been applied for this reference.",
            ));
        }
        Err(error) => return Err(error.into()),
    };
    // Conditional increment as a second guard under the lock:
    // the counter can never pass the total limit.
    let incremented = sqlx::query(
        "UPDATE discounts \
         SET used_count = used_count + 1, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
           AND (usage_limit IS NULL OR used_count < usage_limit)",
    )
    .bind(&discount.id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if incremented.rows_affected() == 0 {
        return Err(rejection_error(DiscountRejection::TotalLimit, &discount));
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "discount.redeemed",
        "discount",
        &discount.id,
    )
    .await?;
    tx.commit().await?;

    let row = sqlx::query(
        "SELECT r.id::text AS id, r.discount_id::text AS discount_id, \
             d.code, r.student_id::text AS student_id, \
             su.full_name AS student_name, \
             r.course_id::text AS course_id, co.name AS course_name, \
             r.order_amount_vnd, r.discount_amount_vnd, \
             r.final_amount_vnd, r.reference, \
             r.redeemed_by::text AS redeemed_by_id, \
             ru.full_name AS redeemed_by_name, \
             r.redeemed_at::text AS redeemed_at \
         FROM discount_redemptions r \
         JOIN discounts d ON d.id = r.discount_id \
         JOIN users su ON su.id = r.student_id \
         LEFT JOIN courses co ON co.id = r.course_id \
         JOIN users ru ON ru.id = r.redeemed_by \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL",
    )
    .bind(&redemption_id)
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(redemption_from_row(&row)?),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored() -> StoredDiscount {
        StoredDiscount {
            id: "discount-1".to_string(),
            code: "KHAIGIANG2026".to_string(),
            name: "Khai giảng 2026".to_string(),
            discount_type: "PERCENT".to_string(),
            discount_value: 20,
            max_discount_amount_vnd: Some(400_000),
            min_order_amount_vnd: 1_000_000,
            usage_limit: Some(100),
            per_student_limit: Some(1),
            used_count: 0,
            is_active: true,
            started: true,
            not_ended: true,
            course_ids: Vec::new(),
        }
    }

    fn request() -> DiscountRequest {
        DiscountRequest {
            code: Some(" khaigiang2026 ".to_string()),
            name: "Khai giảng 2026".to_string(),
            description: None,
            discount_type: "PERCENT".to_string(),
            discount_value: 20,
            max_discount_amount_vnd: Some(400_000),
            min_order_amount_vnd: Some(1_000_000),
            starts_at: None,
            ends_at: None,
            usage_limit: Some(100),
            per_student_limit: Some(1),
            is_active: None,
            course_ids: None,
        }
    }

    #[test]
    fn percent_discount_is_floored_then_capped() {
        // TC-DISCOUNT-01: 20% of 3,000,000 capped at 400,000.
        assert_eq!(
            compute_discount_amount("PERCENT", 20, Some(400_000), 3_000_000),
            400_000
        );
        assert_eq!(
            compute_discount_amount("PERCENT", 20, None, 2_000_000),
            400_000
        );
        // Floored to whole VND, never rounded up.
        assert_eq!(
            compute_discount_amount("PERCENT", 15, None, 999_999),
            149_999
        );
        assert_eq!(
            compute_discount_amount("PERCENT", 100, None, 500_000),
            500_000
        );
    }

    #[test]
    fn fixed_discount_never_exceeds_the_order() {
        assert_eq!(
            compute_discount_amount("FIXED", 300_000, None, 2_000_000),
            300_000
        );
        assert_eq!(
            compute_discount_amount("FIXED", 300_000, None, 200_000),
            200_000
        );
    }

    #[test]
    fn codes_normalize_and_are_shape_checked() {
        assert_eq!(
            normalize_code(" khaigiang2026 "),
            Some("KHAIGIANG2026".to_string())
        );
        assert_eq!(
            normalize_code("GIAM-20_2026"),
            Some("GIAM-20_2026".to_string())
        );
        for bad in ["", "AB", "-ABC", "GIAM 20", "GIAM20%", "mã-giảm"] {
            assert_eq!(normalize_code(bad), None, "{bad}");
        }
    }

    #[test]
    fn terms_validation_covers_value_rules() {
        let terms = validate_terms(&request(), None).expect("valid terms");
        assert_eq!(terms.code, "KHAIGIANG2026");
        assert!(terms.is_active);

        let mut bad = request();
        bad.discount_value = 0;
        assert!(validate_terms(&bad, None).is_err());
        bad.discount_value = 101;
        assert!(validate_terms(&bad, None).is_err());

        let mut fixed = request();
        fixed.discount_type = "FIXED".to_string();
        fixed.discount_value = 300_000;
        // A cap on a fixed code is rejected, not ignored.
        assert!(validate_terms(&fixed, None).is_err());
        fixed.max_discount_amount_vnd = None;
        assert!(validate_terms(&fixed, None).is_ok());

        let mut limits = request();
        limits.per_student_limit = Some(101);
        assert!(validate_terms(&limits, None).is_err());
        limits.per_student_limit = Some(0);
        assert!(validate_terms(&limits, None).is_err());

        let mut window = request();
        window.starts_at = Some("2026-12-20T00:00:00+07:00".to_string());
        window.ends_at = Some("2026-12-19T17:00:00Z".to_string());
        // Same instant in two offsets is not a valid window.
        assert!(validate_terms(&window, None).is_err());
        window.ends_at = Some("2026-12-21T00:00:00+07:00".to_string());
        assert!(validate_terms(&window, None).is_ok());

        // The code cannot change on update.
        let mut renamed = request();
        renamed.code = Some("OTHER2026".to_string());
        assert!(validate_terms(&renamed, Some("KHAIGIANG2026")).is_err());
        renamed.code = None;
        assert_eq!(
            validate_terms(&renamed, Some("KHAIGIANG2026"))
                .expect("kept code")
                .code,
            "KHAIGIANG2026"
        );
    }

    #[test]
    fn evaluation_rejects_each_condition_with_its_reason() {
        let discount = stored();
        assert_eq!(
            evaluate_discount(&discount, 3_000_000, None, Some(0)),
            Ok(400_000)
        );
        // TC-DISCOUNT-02: below the minimum order.
        assert_eq!(
            evaluate_discount(&discount, 999_999, None, Some(0)),
            Err(DiscountRejection::MinOrder)
        );

        let mut inactive = stored();
        inactive.is_active = false;
        assert_eq!(
            evaluate_discount(&inactive, 3_000_000, None, Some(0)),
            Err(DiscountRejection::Invalid)
        );
        let mut expired = stored();
        expired.not_ended = false;
        assert_eq!(
            evaluate_discount(&expired, 3_000_000, None, Some(0)),
            Err(DiscountRejection::Invalid)
        );

        let mut scoped = stored();
        scoped.course_ids = vec!["course-1".to_string()];
        assert_eq!(
            evaluate_discount(&scoped, 3_000_000, None, Some(0)),
            Err(DiscountRejection::CourseScope)
        );
        assert_eq!(
            evaluate_discount(&scoped, 3_000_000, Some("course-2"), Some(0)),
            Err(DiscountRejection::CourseScope)
        );
        assert!(evaluate_discount(&scoped, 3_000_000, Some("course-1"), Some(0)).is_ok());

        let mut spent = stored();
        spent.used_count = 100;
        assert_eq!(
            evaluate_discount(&spent, 3_000_000, None, Some(0)),
            Err(DiscountRejection::TotalLimit)
        );
        assert_eq!(
            evaluate_discount(&discount, 3_000_000, None, Some(1)),
            Err(DiscountRejection::PerStudentLimit)
        );
        // Staff validation without a student skips that limit.
        assert!(evaluate_discount(&discount, 3_000_000, None, None).is_ok());

        let mut tiny = stored();
        tiny.discount_value = 1;
        tiny.max_discount_amount_vnd = None;
        tiny.min_order_amount_vnd = 0;
        assert_eq!(
            evaluate_discount(&tiny, 50, None, Some(0)),
            Err(DiscountRejection::ZeroDiscount)
        );
    }

    #[test]
    fn student_resolution_follows_the_caller_role() {
        let roles = |codes: &[&str]| {
            codes
                .iter()
                .map(std::string::ToString::to_string)
                .collect::<Vec<_>>()
        };
        // Staff name the student; required only to redeem.
        assert_eq!(
            resolve_student_id(&roles(&["ACADEMIC_MANAGER"]), "staff", Some("s1"), true)
                .expect("staff redeem"),
            Some("s1".to_string())
        );
        assert!(resolve_student_id(&roles(&["ACADEMIC_MANAGER"]), "staff", None, true).is_err());
        assert_eq!(
            resolve_student_id(&roles(&["TEACHER"]), "staff", None, false).expect("staff validate"),
            None
        );
        // A student acts only for themself.
        assert_eq!(
            resolve_student_id(&roles(&["STUDENT"]), "s1", None, true).expect("own"),
            Some("s1".to_string())
        );
        assert!(resolve_student_id(&roles(&["STUDENT"]), "s1", Some("s2"), true).is_err());
        // A parent names the child.
        assert_eq!(
            resolve_student_id(&roles(&["PARENT"]), "p1", Some("s1"), true).expect("parent redeem"),
            Some("s1".to_string())
        );
        assert!(resolve_student_id(&roles(&["PARENT"]), "p1", None, true).is_err());
        assert_eq!(
            resolve_student_id(&roles(&["PARENT"]), "p1", None, false).expect("parent validate"),
            None
        );
    }
}
