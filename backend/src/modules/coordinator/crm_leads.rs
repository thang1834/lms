//! HTTP handlers for CRM admissions leads & funnel
//! (phase 5, feature 32): prospective-learner leads of
//! one center moving through `new` -> `contacted` ->
//! `trial_scheduled` -> `enrolled` / `lost`, with a
//! source, an optional staff assignee, the subject/course
//! of interest, a note and the next follow-up time. The
//! summary counts the funnel, the conversion rate and
//! overdue follow-ups.
//!
//! Boundary: this slice stores and reports leads only.
//! It sends no Zalo/SMS/email message (the phase-9
//! notification channel owns delivery) and marking a lead
//! `enrolled` creates no student account, enrollment or
//! invoice -- admissions staff still do that through the
//! existing account/enrollment flows. Child data is
//! minimised: contact name (parent/guardian or learner),
//! one phone and/or one email, interest and notes; no
//! date of birth, identity document or address at lead
//! stage.
//!
//! Assumptions pending the owner's word: the funnel
//! states, the source list, and duplicate handling -- the
//! same normalised phone may not hold two live leads of
//! one center (`409 CRM_LEAD_PHONE_DUPLICATE`) unless the
//! earlier lead is `lost`, so a returning family can be
//! captured again.
//!
//! RBAC: `crm-leads:manage` (create/edit/move) and
//! `crm-leads:read` (list/detail/summary) both go to
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`. Every handler additionally
//! requires a matrix role plus a center scope, so a custom
//! role holding the permission alone and a platform-level
//! account reach nothing. Every query is scoped to the
//! caller's `center_id`; a lead outside the scope answers
//! `CRM_LEAD_NOT_FOUND`, never leaking existence.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Lead sources, in document order. Assumption pending
/// the owner's word.
const SOURCES: [&str; 8] = [
    "walk_in", "referral", "facebook", "zalo", "website", "hotline", "school", "other",
];
/// Funnel states, in funnel order.
const STATUSES: [&str; 5] = ["new", "contacted", "trial_scheduled", "enrolled", "lost"];
/// Roles that read and manage leads center-wide.
const MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

/// Whether a funnel move is allowed. Active states move
/// forward or to `lost`; `enrolled` is terminal; `lost`
/// may reopen to `contacted` when the family returns;
/// staying in place is allowed so the note/follow-up can
/// be corrected.
fn transition_allowed(from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    matches!(
        (from, to),
        ("new", "contacted" | "trial_scheduled" | "enrolled" | "lost")
            | ("contacted", "trial_scheduled" | "enrolled" | "lost")
            | ("trial_scheduled", "contacted" | "enrolled" | "lost")
            | ("lost", "contacted")
    )
}

/// A lead needs follow-up attention when it is still
/// active past its next follow-up time.
fn is_follow_up_overdue(status: &str, seconds_until_follow_up: Option<i64>) -> bool {
    matches!(status, "new" | "contacted" | "trial_scheduled")
        && seconds_until_follow_up.is_some_and(|seconds| seconds < 0)
}

/// Conversion rate as a percentage with one decimal;
/// zero leads convert at 0, never a division by zero.
fn conversion_rate_percent(enrolled: i64, total: i64) -> f64 {
    if total <= 0 {
        return 0.0;
    }
    // Integer permille first, so no float cast of counts.
    let permille = (enrolled.saturating_mul(1000) + total / 2) / total;
    f64::from(i32::try_from(permille).unwrap_or(1000)) / 10.0
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create one CRM lead. At least one of `phone`/`email`
/// is required; the lead starts at `new`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateCrmLeadRequest {
    /// Contact name: parent/guardian or the learner.
    pub contact_name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    /// One of `walk_in`, `referral`, `facebook`, `zalo`,
    /// `website`, `hotline`, `school`, `other`
    /// (default `other`).
    pub source: Option<String>,
    /// Optional staff account of the same center.
    pub assignee_user_id: Option<String>,
    /// Optional subject of interest (same center).
    pub interest_subject_id: Option<String>,
    /// Optional course of interest (same center).
    pub interest_course_id: Option<String>,
    /// Free-text interest when no catalog entry matches.
    pub interest_text: Option<String>,
    pub note: Option<String>,
    /// Optional next follow-up time, ISO-8601 with offset.
    pub next_follow_up_at: Option<String>,
}

/// Edit one CRM lead (full replacement of the editable
/// fields; the funnel state moves through the status
/// endpoint).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCrmLeadRequest {
    pub contact_name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub source: Option<String>,
    pub assignee_user_id: Option<String>,
    pub interest_subject_id: Option<String>,
    pub interest_course_id: Option<String>,
    pub interest_text: Option<String>,
    pub note: Option<String>,
    pub next_follow_up_at: Option<String>,
}

/// Move one CRM lead through the funnel, optionally
/// correcting the note and next follow-up time in the
/// same call; `lostReason` is stored when moving to
/// `lost`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCrmLeadStatusRequest {
    /// One of `new`, `contacted`, `trial_scheduled`,
    /// `enrolled`, `lost`.
    pub status: String,
    pub note: Option<String>,
    pub next_follow_up_at: Option<String>,
    pub lost_reason: Option<String>,
}

/// One CRM lead.
#[derive(Serialize, ToSchema, Clone, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CrmLead {
    pub id: String,
    pub contact_name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub source: String,
    pub status: String,
    pub assignee_user_id: Option<String>,
    pub assignee_name: Option<String>,
    pub interest_subject_id: Option<String>,
    pub interest_subject_name: Option<String>,
    pub interest_course_id: Option<String>,
    pub interest_course_name: Option<String>,
    pub interest_text: Option<String>,
    pub note: Option<String>,
    pub next_follow_up_at: Option<String>,
    /// True when still active past the follow-up time.
    pub follow_up_overdue: bool,
    pub status_changed_at: String,
    pub enrolled_at: Option<String>,
    pub lost_reason: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCrmLeadsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub source: Option<String>,
    pub assignee_user_id: Option<String>,
    /// `true` keeps only active leads past follow-up.
    pub follow_up_overdue_only: Option<bool>,
}

/// One status bucket of the funnel summary.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CrmLeadStatusCount {
    pub status: String,
    pub count: i64,
}

/// One source bucket of the funnel summary.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CrmLeadSourceCount {
    pub source: String,
    pub count: i64,
}

/// Funnel summary of the caller's center.
#[derive(Serialize, ToSchema, Clone, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CrmLeadSummary {
    pub total: i64,
    /// `new` + `contacted` + `trial_scheduled`.
    pub active: i64,
    pub enrolled: i64,
    pub lost: i64,
    /// Enrolled share of all leads, percent, one decimal.
    pub conversion_rate_percent: f64,
    /// Active leads past their next follow-up time.
    pub follow_up_overdue: i64,
    /// Active leads with no assignee yet.
    pub unassigned: i64,
    pub by_status: Vec<CrmLeadStatusCount>,
    pub by_source: Vec<CrmLeadSourceCount>,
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

/// ISO-8601 timestamp with an explicit offset
/// (`YYYY-MM-DDTHH:MM[:SS](Z|±HH:MM)`), shape-checked here
/// so a malformed value is a validation error, never a
/// database cast failure.
fn validate_timestamp(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    let invalid = || ApiError::validation(message);
    let bytes = value.as_bytes();
    // Shortest accepted form: 2026-12-19T08:00Z (17 chars).
    if bytes.len() < 17
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
    {
        return Err(invalid());
    }
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    if !digits(0..4) || !digits(5..7) || !digits(8..10) || !digits(11..13) || !digits(14..16) {
        return Err(invalid());
    }
    let month: u32 = value[5..7].parse().unwrap_or(0);
    let day: u32 = value[8..10].parse().unwrap_or(0);
    let hour: u32 = value[11..13].parse().unwrap_or(99);
    let minute: u32 = value[14..16].parse().unwrap_or(99);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return Err(invalid());
    }
    let rest = &value[16..];
    let offset_ok = |offset: &str| {
        offset == "Z"
            || (offset.len() == 6
                && (offset.starts_with('+') || offset.starts_with('-'))
                && offset.as_bytes()[3] == b':'
                && offset[1..3].bytes().all(|b| b.is_ascii_digit())
                && offset[4..6].bytes().all(|b| b.is_ascii_digit()))
    };
    let shape_ok = offset_ok(rest)
        || (rest.len() > 3
            && rest.starts_with(':')
            && rest[1..3].bytes().all(|b| b.is_ascii_digit())
            && offset_ok(&rest[3..]));
    if shape_ok {
        Ok(value.to_string())
    } else {
        Err(invalid())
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
        Some(value) if !value.trim().is_empty() => Ok(Some(validate_uuid(message, &value)?)),
        _ => Ok(None),
    }
}

/// Normalises a phone for duplicate detection: separators
/// stripped, a leading `+84`/`84` country code folded to
/// the domestic `0` form. Returns the display value
/// (trimmed as sent) and the normalised digits; 8-15
/// digits are accepted.
fn validate_phone(raw: Option<String>) -> Result<Option<(String, String)>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let display = value.trim().to_string();
    if display.is_empty() {
        return Ok(None);
    }
    let invalid = || ApiError::validation("phone must be 8-15 digits.");
    if display.chars().count() > 20 {
        return Err(invalid());
    }
    let mut digits = String::new();
    for (index, ch) in display.chars().enumerate() {
        match ch {
            '0'..='9' => digits.push(ch),
            '+' if index == 0 => {}
            ' ' | '.' | '-' | '(' | ')' => {}
            _ => return Err(invalid()),
        }
    }
    let normalized = if let Some(rest) = digits.strip_prefix("84") {
        if rest.len() == 9 {
            format!("0{rest}")
        } else {
            digits
        }
    } else {
        digits
    };
    if !(8..=15).contains(&normalized.len()) {
        return Err(invalid());
    }
    Ok(Some((display, normalized)))
}

fn validate_email(raw: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(value) = validate_optional_text("email must be at most 254 characters.", raw, 254)?
    else {
        return Ok(None);
    };
    let invalid = || ApiError::validation("email must be a valid email address.");
    let mut parts = value.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(invalid());
    };
    if local.is_empty()
        || domain.is_empty()
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || value.chars().any(char::is_whitespace)
    {
        return Err(invalid());
    }
    Ok(Some(value))
}

struct ValidatedLead {
    contact_name: String,
    phone: Option<String>,
    phone_normalized: Option<String>,
    email: Option<String>,
    source: String,
    assignee_user_id: Option<String>,
    interest_subject_id: Option<String>,
    interest_course_id: Option<String>,
    interest_text: Option<String>,
    note: Option<String>,
    next_follow_up_at: Option<String>,
}

#[expect(
    clippy::too_many_arguments,
    reason = "one argument per editable lead field, shared by create and update"
)]
fn validate_lead(
    contact_name: &str,
    phone: Option<String>,
    email: Option<String>,
    source: Option<String>,
    assignee_user_id: Option<String>,
    interest_subject_id: Option<String>,
    interest_course_id: Option<String>,
    interest_text: Option<String>,
    note: Option<String>,
    next_follow_up_at: Option<&str>,
) -> Result<ValidatedLead, ApiError> {
    let phone = validate_phone(phone)?;
    let email = validate_email(email)?;
    if phone.is_none() && email.is_none() {
        return Err(ApiError::validation(
            "phone or email is required so the lead can be contacted.",
        ));
    }
    let (phone, phone_normalized) = match phone {
        Some((display, normalized)) => (Some(display), Some(normalized)),
        None => (None, None),
    };
    Ok(ValidatedLead {
        contact_name: validate_required_text(
            "contactName must be 1-200 characters.",
            contact_name,
            200,
        )?,
        phone,
        phone_normalized,
        email,
        source: validate_choice(
            "source must be one of walk_in, referral, facebook, zalo, \
             website, hotline, school, other.",
            source,
            &SOURCES,
            "other",
        )?,
        assignee_user_id: validate_optional_uuid(
            "assigneeUserId must be a user id.",
            assignee_user_id,
        )?,
        interest_subject_id: validate_optional_uuid(
            "interestSubjectId must be a subject id.",
            interest_subject_id,
        )?,
        interest_course_id: validate_optional_uuid(
            "interestCourseId must be a course id.",
            interest_course_id,
        )?,
        interest_text: validate_optional_text(
            "interestText must be at most 200 characters.",
            interest_text,
            200,
        )?,
        note: validate_optional_text("note must be at most 2000 characters.", note, 2000)?,
        next_follow_up_at: next_follow_up_at
            .map(|value| {
                validate_timestamp(
                    "nextFollowUpAt must be an ISO-8601 timestamp with an explicit offset.",
                    value,
                )
            })
            .transpose()?,
    })
}

fn validate_create(request: CreateCrmLeadRequest) -> Result<ValidatedLead, ApiError> {
    validate_lead(
        &request.contact_name,
        request.phone,
        request.email,
        request.source,
        request.assignee_user_id,
        request.interest_subject_id,
        request.interest_course_id,
        request.interest_text,
        request.note,
        request.next_follow_up_at.as_deref(),
    )
}

fn validate_update(request: UpdateCrmLeadRequest) -> Result<ValidatedLead, ApiError> {
    validate_lead(
        &request.contact_name,
        request.phone,
        request.email,
        request.source,
        request.assignee_user_id,
        request.interest_subject_id,
        request.interest_course_id,
        request.interest_text,
        request.note,
        request.next_follow_up_at.as_deref(),
    )
}

/// Builds the summary from raw counts, zero-filling every
/// status and source bucket in document order.
fn summarize(
    by_status: &[(String, i64)],
    by_source: &[(String, i64)],
    follow_up_overdue: i64,
    unassigned: i64,
    generated_at: String,
) -> CrmLeadSummary {
    let status_buckets: Vec<CrmLeadStatusCount> = STATUSES
        .iter()
        .map(|status| CrmLeadStatusCount {
            status: status.to_string(),
            count: by_status
                .iter()
                .find(|(name, _)| name == status)
                .map_or(0, |(_, count)| *count),
        })
        .collect();
    let source_buckets: Vec<CrmLeadSourceCount> = SOURCES
        .iter()
        .map(|source| CrmLeadSourceCount {
            source: source.to_string(),
            count: by_source
                .iter()
                .find(|(name, _)| name == source)
                .map_or(0, |(_, count)| *count),
        })
        .collect();
    let count_of = |status: &str| {
        status_buckets
            .iter()
            .find(|bucket| bucket.status == status)
            .map_or(0, |bucket| bucket.count)
    };
    let total: i64 = status_buckets.iter().map(|bucket| bucket.count).sum();
    let enrolled = count_of("enrolled");
    CrmLeadSummary {
        total,
        active: count_of("new") + count_of("contacted") + count_of("trial_scheduled"),
        enrolled,
        lost: count_of("lost"),
        conversion_rate_percent: conversion_rate_percent(enrolled, total),
        follow_up_overdue,
        unassigned,
        by_status: status_buckets,
        by_source: source_buckets,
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

fn lead_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CRM_LEAD_NOT_FOUND",
        "CRM lead not found.",
    )
}

fn phone_duplicate() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "CRM_LEAD_PHONE_DUPLICATE",
        "Another live lead of this center already uses this phone number.",
    )
}

/// Maps the partial-unique-index race on the normalised
/// phone to the same 409 the pre-check returns.
fn map_write_error(error: sqlx::Error) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => phone_duplicate(),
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
        .any(|role| MANAGER_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        authorized,
        center_id,
    })
}

/// Audit row inside the caller's transaction, so a lead
/// change and its audit entry commit or roll back together.
async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    action: &str,
    entity_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, $3, 'crm_lead', $4)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(entity_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The assignee, when given, must be an active staff
/// account of the same center holding a manager role;
/// anything else is a validation error that leaks nothing
/// about other centers' accounts.
async fn require_assignee(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    assignee_user_id: Option<&str>,
) -> Result<(), ApiError> {
    let Some(assignee_user_id) = assignee_user_id else {
        return Ok(());
    };
    let ok = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS ( \
             SELECT 1 FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id \
             WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
               AND u.status = 'active' \
               AND r.code = ANY($3))",
    )
    .bind(assignee_user_id)
    .bind(center_id)
    .bind(MANAGER_ROLES.as_slice())
    .fetch_one(&mut **tx)
    .await?;
    if ok {
        Ok(())
    } else {
        Err(ApiError::validation(
            "assigneeUserId must be an active staff account of this center.",
        ))
    }
}

/// Subject/course of interest, when given, must be live
/// catalog entries of the same center.
async fn require_interest(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    lead: &ValidatedLead,
) -> Result<(), ApiError> {
    if let Some(subject_id) = &lead.interest_subject_id {
        let ok = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM subjects \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL)",
        )
        .bind(subject_id)
        .bind(center_id)
        .fetch_one(&mut **tx)
        .await?;
        if !ok {
            return Err(ApiError::validation(
                "interestSubjectId must be a subject of this center.",
            ));
        }
    }
    if let Some(course_id) = &lead.interest_course_id {
        let ok = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM courses \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL)",
        )
        .bind(course_id)
        .bind(center_id)
        .fetch_one(&mut **tx)
        .await?;
        if !ok {
            return Err(ApiError::validation(
                "interestCourseId must be a course of this center.",
            ));
        }
    }
    Ok(())
}

/// No other live (not lost) lead of the center may hold
/// the same normalised phone.
async fn require_phone_free(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    phone_normalized: Option<&str>,
    exclude_lead_id: Option<&str>,
) -> Result<(), ApiError> {
    let Some(phone_normalized) = phone_normalized else {
        return Ok(());
    };
    let taken = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM crm_leads \
         WHERE center_id = $1::uuid AND phone_normalized = $2 \
           AND deleted_at IS NULL AND status <> 'lost' \
           AND ($3::uuid IS NULL OR id <> $3::uuid))",
    )
    .bind(center_id)
    .bind(phone_normalized)
    .bind(exclude_lead_id)
    .fetch_one(&mut **tx)
    .await?;
    if taken {
        Err(phone_duplicate())
    } else {
        Ok(())
    }
}

const LEAD_SELECT: &str = "SELECT l.id::text AS id, l.contact_name, l.phone, \
    l.email, l.source, l.status, \
    l.assignee_user_id::text AS assignee_user_id, \
    u.full_name AS assignee_name, \
    l.interest_subject_id::text AS interest_subject_id, \
    s.name AS interest_subject_name, \
    l.interest_course_id::text AS interest_course_id, \
    c.name AS interest_course_name, l.interest_text, \
    l.note, l.next_follow_up_at::text AS next_follow_up_at, \
    floor(extract(epoch FROM (l.next_follow_up_at - now())))::bigint \
        AS seconds_until_follow_up, \
    l.status_changed_at::text AS status_changed_at, \
    l.enrolled_at::text AS enrolled_at, \
    l.lost_reason, l.created_at::text AS created_at, \
    l.updated_at::text AS updated_at \
    FROM crm_leads l \
    LEFT JOIN users u ON u.id = l.assignee_user_id \
    LEFT JOIN subjects s ON s.id = l.interest_subject_id \
    LEFT JOIN courses c ON c.id = l.interest_course_id";

/// Maps one database row; manual because sqlx is built
/// without the derive feature and the column count
/// exceeds tuple `FromRow`.
fn lead_from_row(row: &sqlx::postgres::PgRow) -> Result<CrmLead, ApiError> {
    use sqlx::Row;
    let status: String = row.try_get("status")?;
    let seconds_until_follow_up: Option<i64> = row.try_get("seconds_until_follow_up")?;
    Ok(CrmLead {
        follow_up_overdue: is_follow_up_overdue(&status, seconds_until_follow_up),
        id: row.try_get("id")?,
        contact_name: row.try_get("contact_name")?,
        phone: row.try_get("phone")?,
        email: row.try_get("email")?,
        source: row.try_get("source")?,
        status,
        assignee_user_id: row.try_get("assignee_user_id")?,
        assignee_name: row.try_get("assignee_name")?,
        interest_subject_id: row.try_get("interest_subject_id")?,
        interest_subject_name: row.try_get("interest_subject_name")?,
        interest_course_id: row.try_get("interest_course_id")?,
        interest_course_name: row.try_get("interest_course_name")?,
        interest_text: row.try_get("interest_text")?,
        note: row.try_get("note")?,
        next_follow_up_at: row.try_get("next_follow_up_at")?,
        status_changed_at: row.try_get("status_changed_at")?,
        enrolled_at: row.try_get("enrolled_at")?,
        lost_reason: row.try_get("lost_reason")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_lead(
    pool: &sqlx::PgPool,
    center_id: &str,
    lead_id: &str,
) -> Result<CrmLead, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{LEAD_SELECT} WHERE l.id = $1::uuid AND l.center_id = $2::uuid \
         AND l.deleted_at IS NULL"
    )))
    .bind(lead_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => lead_from_row(&row),
        None => Err(lead_not_found()),
    }
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/coordinator/crm-leads` — captures one
/// admissions lead at the top of the funnel.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/crm-leads",
    tag = "coordinator",
    description = "Create one CRM admissions lead of the caller's center (feature 32): contactName 1-200 characters (parent/guardian or learner), at least one of phone (8-15 digits) or email, source walk_in/referral/facebook/zalo/website/hotline/school/other (default other), optional assigneeUserId of an active staff account of the same center, optional interestSubjectId/interestCourseId of the same center plus free-text interestText, optional note up to 2000 characters and nextFollowUpAt ISO-8601 with offset. The lead starts new. The same normalised phone may not hold two live leads of the center (409 CRM_LEAD_PHONE_DUPLICATE) unless the earlier lead is lost. No message is sent and no student account is created in this slice. Requires permission crm-leads:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = CreateCrmLeadRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created CRM lead", body = Envelope<CrmLead>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_crm_lead(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateCrmLeadRequest>,
) -> Result<(StatusCode, Json<Envelope<CrmLead>>), ApiError> {
    let caller = authorize(&state, &headers, "crm-leads:manage").await?;
    let lead = validate_create(request)?;

    let mut tx = state.pool.begin().await?;
    require_assignee(&mut tx, &caller.center_id, lead.assignee_user_id.as_deref()).await?;
    require_interest(&mut tx, &caller.center_id, &lead).await?;
    require_phone_free(
        &mut tx,
        &caller.center_id,
        lead.phone_normalized.as_deref(),
        None,
    )
    .await?;
    let lead_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO crm_leads \
             (center_id, contact_name, phone, phone_normalized, \
              email, source, assignee_user_id, \
              interest_subject_id, interest_course_id, \
              interest_text, note, next_follow_up_at, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7::uuid, \
              $8::uuid, $9::uuid, $10, $11, $12::timestamptz, \
              $13::uuid, $13::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&lead.contact_name)
    .bind(lead.phone.as_deref())
    .bind(lead.phone_normalized.as_deref())
    .bind(lead.email.as_deref())
    .bind(&lead.source)
    .bind(lead.assignee_user_id.as_deref())
    .bind(lead.interest_subject_id.as_deref())
    .bind(lead.interest_course_id.as_deref())
    .bind(lead.interest_text.as_deref())
    .bind(lead.note.as_deref())
    .bind(lead.next_follow_up_at.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(map_write_error)?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "coordinator.crm_lead_created",
        &lead_id,
    )
    .await?;
    tx.commit().await?;

    let created = fetch_lead(&state.pool, &caller.center_id, &lead_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/coordinator/crm-leads` — leads of the
/// center, overdue follow-ups first.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/crm-leads",
    tag = "coordinator",
    description = "List CRM admissions leads of the caller's center only (feature 32), active leads past their follow-up time first, then nearest follow-up, then newest, paginated (page/perPage, default 20, max 100), optionally filtered by status, source, assigneeUserId and followUpOverdueOnly. Requires permission crm-leads:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(ListCrmLeadsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of CRM leads with meta", body = Envelope<Vec<CrmLead>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_crm_leads(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListCrmLeadsQuery>,
) -> Result<Json<Envelope<Vec<CrmLead>>>, ApiError> {
    let caller = authorize(&state, &headers, "crm-leads:read").await?;
    let status = query
        .status
        .map(|value| {
            validate_choice(
                "status must be one of new, contacted, trial_scheduled, enrolled, lost.",
                Some(value),
                &STATUSES,
                "new",
            )
        })
        .transpose()?;
    let source = query
        .source
        .map(|value| {
            validate_choice(
                "source must be one of walk_in, referral, facebook, zalo, \
                 website, hotline, school, other.",
                Some(value),
                &SOURCES,
                "other",
            )
        })
        .transpose()?;
    let assignee = query
        .assignee_user_id
        .as_deref()
        .map(|value| validate_uuid("assigneeUserId must be a user id.", value))
        .transpose()?;
    let overdue_only = query.follow_up_overdue_only.unwrap_or(false);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM crm_leads l \
         WHERE l.center_id = $1::uuid AND l.deleted_at IS NULL \
           AND ($2::text IS NULL OR l.status = $2) \
           AND ($3::text IS NULL OR l.source = $3) \
           AND ($4::uuid IS NULL OR l.assignee_user_id = $4::uuid) \
           AND (NOT $5 OR (l.status IN ('new', 'contacted', 'trial_scheduled') \
                            AND l.next_follow_up_at < now()))",
    )
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(source.as_deref())
    .bind(assignee.as_deref())
    .bind(overdue_only)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{LEAD_SELECT} WHERE l.center_id = $1::uuid AND l.deleted_at IS NULL \
           AND ($2::text IS NULL OR l.status = $2) \
           AND ($3::text IS NULL OR l.source = $3) \
           AND ($4::uuid IS NULL OR l.assignee_user_id = $4::uuid) \
           AND (NOT $5 OR (l.status IN ('new', 'contacted', 'trial_scheduled') \
                            AND l.next_follow_up_at < now())) \
         ORDER BY (l.status IN ('new', 'contacted', 'trial_scheduled') \
                   AND l.next_follow_up_at < now()) DESC, \
                  l.next_follow_up_at ASC NULLS LAST, \
                  l.created_at DESC \
         LIMIT $6 OFFSET $7"
    )))
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(source.as_deref())
    .bind(assignee.as_deref())
    .bind(overdue_only)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.iter()
            .map(lead_from_row)
            .collect::<Result<Vec<_>, _>>()?,
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/coordinator/crm-leads/summary` — funnel
/// counts, conversion rate and overdue follow-ups.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/crm-leads/summary",
    tag = "coordinator",
    description = "Funnel summary of the caller's center CRM leads (feature 32): total, active (new/contacted/trial_scheduled), enrolled, lost, conversionRatePercent (enrolled share of all leads, one decimal), followUpOverdue (active past follow-up), unassigned (active without assignee), and zero-filled counts per status and per source. Requires permission crm-leads:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "CRM funnel summary", body = Envelope<CrmLeadSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn crm_lead_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<CrmLeadSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "crm-leads:read").await?;

    let by_status = sqlx::query_as::<_, (String, i64)>(
        "SELECT status, count(*) FROM crm_leads \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
         GROUP BY status",
    )
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?;
    let by_source = sqlx::query_as::<_, (String, i64)>(
        "SELECT source, count(*) FROM crm_leads \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
         GROUP BY source",
    )
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?;
    let (follow_up_overdue, unassigned) = sqlx::query_as::<_, (i64, i64)>(
        "SELECT \
           count(*) FILTER (WHERE status IN ('new', 'contacted', 'trial_scheduled') \
                               AND next_follow_up_at < now()), \
           count(*) FILTER (WHERE status IN ('new', 'contacted', 'trial_scheduled') \
                               AND assignee_user_id IS NULL) \
         FROM crm_leads \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(summarize(
        &by_status,
        &by_source,
        follow_up_overdue,
        unassigned,
        generated_at,
    )))
}

/// `GET /api/v1/coordinator/crm-leads/{id}` — one lead.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/crm-leads/{id}",
    tag = "coordinator",
    description = "One CRM admissions lead of the caller's center (feature 32). A missing or other-center lead answers CRM_LEAD_NOT_FOUND. Requires permission crm-leads:read (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "CRM lead id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The CRM lead", body = Envelope<CrmLead>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_crm_lead(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(lead_id): Path<String>,
) -> Result<Json<Envelope<CrmLead>>, ApiError> {
    let caller = authorize(&state, &headers, "crm-leads:read").await?;
    let lead_id = validate_uuid("id must be a lead id.", &lead_id).map_err(|_| lead_not_found())?;
    let lead = fetch_lead(&state.pool, &caller.center_id, &lead_id).await?;
    Ok(Envelope::ok(lead))
}

/// `PUT /api/v1/coordinator/crm-leads/{id}` — edits the
/// editable fields of one lead.
#[utoipa::path(
    put,
    path = "/api/v1/coordinator/crm-leads/{id}",
    tag = "coordinator",
    description = "Edit one CRM admissions lead of the caller's center (feature 32, full replacement of contactName, phone/email, source, assigneeUserId, interestSubjectId/interestCourseId/interestText, note and nextFollowUpAt; the funnel state moves through the status endpoint). A missing or other-center lead answers CRM_LEAD_NOT_FOUND; an enrolled or lost lead answers INVALID_STATE_TRANSITION; a phone already held by another live lead answers CRM_LEAD_PHONE_DUPLICATE. Requires permission crm-leads:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "CRM lead id")),
    request_body = UpdateCrmLeadRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The lead after the edit", body = Envelope<CrmLead>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_crm_lead(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(lead_id): Path<String>,
    Json(request): Json<UpdateCrmLeadRequest>,
) -> Result<Json<Envelope<CrmLead>>, ApiError> {
    let caller = authorize(&state, &headers, "crm-leads:manage").await?;
    let lead_id = validate_uuid("id must be a lead id.", &lead_id).map_err(|_| lead_not_found())?;
    let lead = validate_update(request)?;

    let mut tx = state.pool.begin().await?;
    let current_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM crm_leads \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&lead_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(current_status) = current_status else {
        return Err(lead_not_found());
    };
    if matches!(current_status.as_str(), "enrolled" | "lost") {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "INVALID_STATE_TRANSITION",
            "A finished CRM lead cannot be edited.",
        ));
    }
    require_assignee(&mut tx, &caller.center_id, lead.assignee_user_id.as_deref()).await?;
    require_interest(&mut tx, &caller.center_id, &lead).await?;
    require_phone_free(
        &mut tx,
        &caller.center_id,
        lead.phone_normalized.as_deref(),
        Some(&lead_id),
    )
    .await?;
    sqlx::query(
        "UPDATE crm_leads SET contact_name = $3, phone = $4, \
             phone_normalized = $5, email = $6, source = $7, \
             assignee_user_id = $8::uuid, \
             interest_subject_id = $9::uuid, \
             interest_course_id = $10::uuid, \
             interest_text = $11, note = $12, \
             next_follow_up_at = $13::timestamptz, \
             updated_at = now(), updated_by = $14::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&lead_id)
    .bind(&caller.center_id)
    .bind(&lead.contact_name)
    .bind(lead.phone.as_deref())
    .bind(lead.phone_normalized.as_deref())
    .bind(lead.email.as_deref())
    .bind(&lead.source)
    .bind(lead.assignee_user_id.as_deref())
    .bind(lead.interest_subject_id.as_deref())
    .bind(lead.interest_course_id.as_deref())
    .bind(lead.interest_text.as_deref())
    .bind(lead.note.as_deref())
    .bind(lead.next_follow_up_at.as_deref())
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await
    .map_err(map_write_error)?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "coordinator.crm_lead_updated",
        &lead_id,
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_lead(&state.pool, &caller.center_id, &lead_id).await?;
    Ok(Envelope::ok(updated))
}

/// `POST /api/v1/coordinator/crm-leads/{id}/status` —
/// moves one lead through the funnel.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/crm-leads/{id}/status",
    tag = "coordinator",
    description = "Move one CRM admissions lead through the funnel (feature 32): new to contacted/trial_scheduled/enrolled/lost, contacted to trial_scheduled/enrolled/lost, trial_scheduled to contacted/enrolled/lost, lost reopening to contacted, enrolled is terminal, staying in place only corrects the note/follow-up; anything else answers INVALID_STATE_TRANSITION. Enrolling stamps enrolledAt but creates no student account, enrollment or invoice; moving to lost stores the optional lostReason and clears the follow-up; reopening a lost lead whose phone is now held by another live lead answers CRM_LEAD_PHONE_DUPLICATE. A missing or other-center lead answers CRM_LEAD_NOT_FOUND. Requires permission crm-leads:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "CRM lead id")),
    request_body = UpdateCrmLeadStatusRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The lead after the funnel move", body = Envelope<CrmLead>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_crm_lead_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(lead_id): Path<String>,
    Json(request): Json<UpdateCrmLeadStatusRequest>,
) -> Result<Json<Envelope<CrmLead>>, ApiError> {
    let caller = authorize(&state, &headers, "crm-leads:manage").await?;
    let lead_id = validate_uuid("id must be a lead id.", &lead_id).map_err(|_| lead_not_found())?;
    let next_status = validate_choice(
        "status must be one of new, contacted, trial_scheduled, enrolled, lost.",
        Some(request.status),
        &STATUSES,
        "new",
    )?;
    let note = validate_optional_text("note must be at most 2000 characters.", request.note, 2000)?;
    let next_follow_up_at = request
        .next_follow_up_at
        .as_deref()
        .map(|value| {
            validate_timestamp(
                "nextFollowUpAt must be an ISO-8601 timestamp with an explicit offset.",
                value,
            )
        })
        .transpose()?;
    let lost_reason = validate_optional_text(
        "lostReason must be at most 500 characters.",
        request.lost_reason,
        500,
    )?;

    let mut tx = state.pool.begin().await?;
    let current = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT status, phone_normalized FROM crm_leads \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&lead_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((current_status, phone_normalized)) = current else {
        return Err(lead_not_found());
    };
    if !transition_allowed(&current_status, &next_status) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "INVALID_STATE_TRANSITION",
            "This CRM lead funnel move is not allowed.",
        ));
    }
    if current_status == "lost" && next_status != "lost" {
        require_phone_free(
            &mut tx,
            &caller.center_id,
            phone_normalized.as_deref(),
            Some(&lead_id),
        )
        .await?;
    }
    sqlx::query(
        "UPDATE crm_leads SET status = $3, \
             status_changed_at = CASE WHEN status <> $3 \
                 THEN now() ELSE status_changed_at END, \
             enrolled_at = CASE WHEN $3 = 'enrolled' \
                 THEN COALESCE(enrolled_at, now()) ELSE NULL END, \
             lost_reason = CASE WHEN $3 = 'lost' \
                 THEN COALESCE($6, lost_reason) ELSE NULL END, \
             note = COALESCE($4, note), \
             next_follow_up_at = CASE \
                 WHEN $3 IN ('enrolled', 'lost') THEN NULL \
                 ELSE COALESCE($5::timestamptz, next_follow_up_at) END, \
             updated_at = now(), updated_by = $7::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&lead_id)
    .bind(&caller.center_id)
    .bind(&next_status)
    .bind(note.as_deref())
    .bind(next_follow_up_at.as_deref())
    .bind(lost_reason.as_deref())
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await
    .map_err(map_write_error)?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "coordinator.crm_lead_status_changed",
        &lead_id,
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_lead(&state.pool, &caller.center_id, &lead_id).await?;
    Ok(Envelope::ok(updated))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_request() -> CreateCrmLeadRequest {
        CreateCrmLeadRequest {
            contact_name: "Nguyễn Văn A".to_string(),
            phone: Some("0901 234 567".to_string()),
            email: None,
            source: None,
            assignee_user_id: None,
            interest_subject_id: None,
            interest_course_id: None,
            interest_text: None,
            note: None,
            next_follow_up_at: None,
        }
    }

    #[test]
    fn create_validation_defaults_and_normalises_phone() {
        let validated = validate_create(create_request()).expect("valid lead");
        assert_eq!(validated.source, "other");
        assert_eq!(validated.phone.as_deref(), Some("0901 234 567"));
        assert_eq!(validated.phone_normalized.as_deref(), Some("0901234567"));

        let mut international = create_request();
        international.phone = Some("+84 901.234.567".to_string());
        let validated = validate_create(international).expect("valid lead");
        assert_eq!(validated.phone_normalized.as_deref(), Some("0901234567"));

        let mut email_only = create_request();
        email_only.phone = None;
        email_only.email = Some("phu.huynh@example.com".to_string());
        assert!(validate_create(email_only).is_ok());
    }

    #[test]
    fn create_validation_rejects_bad_input() {
        let mut no_contact = create_request();
        no_contact.phone = None;
        assert!(validate_create(no_contact).is_err());

        let mut bad_phone = create_request();
        bad_phone.phone = Some("0901-abc".to_string());
        assert!(validate_create(bad_phone).is_err());

        let mut short_phone = create_request();
        short_phone.phone = Some("12345".to_string());
        assert!(validate_create(short_phone).is_err());

        let mut bad_email = create_request();
        bad_email.phone = None;
        bad_email.email = Some("not-an-email".to_string());
        assert!(validate_create(bad_email).is_err());

        let mut bad_source = create_request();
        bad_source.source = Some("tiktok".to_string());
        assert!(validate_create(bad_source).is_err());

        let mut bad_assignee = create_request();
        bad_assignee.assignee_user_id = Some("not-a-uuid".to_string());
        assert!(validate_create(bad_assignee).is_err());
    }

    #[test]
    fn follow_up_at_requires_iso8601_with_offset() {
        for valid in ["2026-12-20T08:00+07:00", "2026-12-20T08:00:30Z"] {
            assert!(validate_timestamp("x", valid).is_ok(), "{valid}");
        }
        for invalid in ["2026-12-20 08:00", "2026-12-20T08:00", ""] {
            assert!(validate_timestamp("x", invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn transitions_follow_the_funnel() {
        assert!(transition_allowed("new", "contacted"));
        assert!(transition_allowed("new", "trial_scheduled"));
        assert!(transition_allowed("contacted", "trial_scheduled"));
        assert!(transition_allowed("trial_scheduled", "enrolled"));
        assert!(transition_allowed("trial_scheduled", "contacted"));
        assert!(transition_allowed("contacted", "lost"));
        assert!(transition_allowed("lost", "contacted"));
        assert!(transition_allowed("new", "new"));
        assert!(!transition_allowed("enrolled", "contacted"));
        assert!(!transition_allowed("enrolled", "lost"));
        assert!(!transition_allowed("lost", "enrolled"));
        assert!(!transition_allowed("contacted", "new"));
    }

    #[test]
    fn follow_up_overdue_only_for_active_leads() {
        assert!(is_follow_up_overdue("new", Some(-1)));
        assert!(is_follow_up_overdue("trial_scheduled", Some(-3_600)));
        assert!(!is_follow_up_overdue("new", Some(0)));
        assert!(!is_follow_up_overdue("new", None));
        assert!(!is_follow_up_overdue("enrolled", Some(-3_600)));
        assert!(!is_follow_up_overdue("lost", Some(-3_600)));
    }

    #[test]
    fn summary_zero_fills_buckets_and_rates() {
        let by_status = vec![
            ("new".to_string(), 4),
            ("enrolled".to_string(), 1),
            ("lost".to_string(), 1),
        ];
        let by_source = vec![("facebook".to_string(), 6)];
        let summary = summarize(&by_status, &by_source, 2, 3, "now".to_string());
        assert_eq!(summary.total, 6);
        assert_eq!(summary.active, 4);
        assert_eq!(summary.enrolled, 1);
        assert_eq!(summary.conversion_rate_percent, 16.7);
        assert_eq!(summary.by_status.len(), STATUSES.len());
        assert_eq!(summary.by_source.len(), SOURCES.len());
        assert_eq!(summary.by_status[1].count, 0);
        assert_eq!(conversion_rate_percent(0, 0), 0.0);
    }
}
