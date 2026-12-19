//! HTTP handlers for the privacy consent registry
//! (phase 1, feature 41): staff record, per student and
//! per purpose, that the student or their guardian agreed
//! to a data-processing scope -- training operations,
//! notifications, media, marketing, AI processing and
//! third-party sharing are separate scopes, never one
//! blanket consent (privacy-and-compliance.md sections 1
//! and 3). A grant names its source (in app, paper form,
//! contract, import record) and the policy version it was
//! given against. Revoking flips the live row to
//! `revoked` with the time and an optional reason;
//! granting again after a revoke inserts a new history
//! row, and a partial unique index keeps at most one
//! currently granted row per (center, student, purpose).
//!
//! Boundary: this slice records consent only. It does not
//! by itself block media publishing, marketing sends, AI
//! processing or third-party sharing in other modules
//! yet, it is not legal advice, and it decides no
//! retention period (section 4 of the privacy document
//! stays an open owner/legal decision).
//!
//! Assumptions pending the owner's word: the six purposes
//! and four sources, staff (not the student or parent)
//! record grants and revocations while self-service
//! in-app consent is a later UI slice, a named guardian
//! must already hold an active `parent_student_links` row
//! to the student, and the center summary is manager-only
//! even though students/parents may list their own rows.
//!
//! RBAC: `privacy-consents:manage` (grant, revoke,
//! summary) goes to `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`; `privacy-consents:read` (list)
//! goes to those three center-wide plus `STUDENT` (own
//! records only) and `PARENT` (actively linked children
//! only), narrowed inside the query. Every handler
//! additionally requires a matrix role plus a center
//! scope, so a custom role holding the permission alone
//! and a platform-level account reach nothing. A consent
//! outside the caller's scope answers
//! `PRIVACY_CONSENT_NOT_FOUND`, never leaking existence.
//! Audit rows carry ids and the purpose only, never names
//! or free-text reasons.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Consent purposes, separate scopes in display order.
const PURPOSES: [&str; 6] = [
    "training_operations",
    "notifications",
    "media",
    "marketing",
    "ai_processing",
    "third_party_sharing",
];
/// Channels a recorded consent may have come from.
const SOURCES: [&str; 4] = ["in_app", "paper_form", "contract", "import_record"];
/// Consent lifecycle states.
const STATUSES: [&str; 2] = ["granted", "revoked"];
/// Roles that record consent and read it center-wide.
const MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may list consent records (managers
/// center-wide, student own, parent linked children).
const READER_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "STUDENT",
    "PARENT",
];

/// Whether a revoke is allowed: only a currently granted
/// consent can be revoked; revoking a revoked row is not
/// a move (re-granting inserts a new history row).
fn revoke_allowed(status: &str) -> bool {
    status == "granted"
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Record one consent grant for one student and purpose.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreatePrivacyConsentRequest {
    /// Student account of this center the consent covers.
    pub student_user_id: String,
    /// Consenting guardian, when the consent came from
    /// one; must be a PARENT of this center actively
    /// linked to the student. Omit when an adult student
    /// consented for themselves.
    pub guardian_user_id: Option<String>,
    /// One of `training_operations`, `notifications`,
    /// `media`, `marketing`, `ai_processing`,
    /// `third_party_sharing`.
    pub purpose: String,
    /// One of `in_app`, `paper_form`, `contract`,
    /// `import_record`.
    pub source: String,
    /// Published privacy policy / terms version the
    /// consent was given against, 1-50 characters.
    pub policy_version: String,
    /// When the consent was actually given, ISO-8601 with
    /// offset, not in the future; defaults to now (a paper
    /// form signed earlier is recorded with its date).
    pub granted_at: Option<String>,
}

/// Record the withdrawal of one granted consent.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RevokePrivacyConsentRequest {
    /// Optional withdrawal reason, at most 500 characters;
    /// stored on the row, never written to the audit log.
    pub reason: Option<String>,
}

/// One consent record (a grant, possibly since revoked).
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyConsent {
    pub id: String,
    pub student_user_id: String,
    pub student_name: String,
    pub guardian_user_id: Option<String>,
    pub guardian_name: Option<String>,
    pub purpose: String,
    /// `granted` while live, `revoked` after withdrawal.
    pub status: String,
    pub source: String,
    pub policy_version: String,
    pub granted_at: String,
    pub revoked_at: Option<String>,
    pub revoke_reason: Option<String>,
    /// Staff account that recorded the grant.
    pub recorded_by: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListPrivacyConsentsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub student_id: Option<String>,
    pub purpose: Option<String>,
    pub status: Option<String>,
}

/// Granted/revoked counts of one purpose.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyConsentPurposeCount {
    pub purpose: String,
    /// Currently granted rows (one per student at most).
    pub granted: i64,
    /// Revoked history rows.
    pub revoked: i64,
    /// Active students of the center with no currently
    /// granted consent for this purpose.
    pub students_without_grant: i64,
}

/// Center-wide consent coverage for the manager board.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyConsentSummary {
    /// Active STUDENT accounts of the center.
    pub total_students: i64,
    /// Zero-filled counts for all six purposes, in
    /// purpose order.
    pub by_purpose: Vec<PrivacyConsentPurposeCount>,
    /// Active students with no granted media consent:
    /// their photo/video must not be published.
    pub students_without_media_consent: i64,
    /// Active students with no granted marketing consent.
    pub students_without_marketing_consent: i64,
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

struct ValidatedGrant {
    student_user_id: String,
    guardian_user_id: Option<String>,
    purpose: String,
    source: String,
    policy_version: String,
    granted_at: Option<String>,
}

fn validate_grant(request: CreatePrivacyConsentRequest) -> Result<ValidatedGrant, ApiError> {
    let student_user_id = validate_uuid(
        "studentUserId must be a student id.",
        &request.student_user_id,
    )?;
    let guardian_user_id = validate_optional_uuid(
        "guardianUserId must be a guardian id.",
        request.guardian_user_id,
    )?;
    if guardian_user_id.as_deref() == Some(student_user_id.as_str()) {
        return Err(ApiError::validation(
            "guardianUserId must differ from studentUserId.",
        ));
    }
    Ok(ValidatedGrant {
        student_user_id,
        guardian_user_id,
        purpose: validate_choice(
            "purpose must be one of training_operations, notifications, media, \
             marketing, ai_processing, third_party_sharing.",
            Some(request.purpose),
            &PURPOSES,
            "training_operations",
        )?,
        source: validate_choice(
            "source must be one of in_app, paper_form, contract, import_record.",
            Some(request.source),
            &SOURCES,
            "in_app",
        )?,
        policy_version: validate_required_text(
            "policyVersion must be 1-50 characters.",
            &request.policy_version,
            50,
        )?,
        granted_at: request
            .granted_at
            .as_deref()
            .map(|value| {
                validate_timestamp(
                    "grantedAt must be an ISO-8601 timestamp with an explicit offset.",
                    value,
                )
            })
            .transpose()?,
    })
}

fn validate_revoke(request: RevokePrivacyConsentRequest) -> Result<Option<String>, ApiError> {
    validate_optional_text(
        "reason must be at most 500 characters.",
        request.reason,
        500,
    )
}

/// Builds the summary from raw aggregates, zero-filling
/// every purpose and deriving the no-grant counts from
/// the active-student total (one granted row per student
/// and purpose at most, so granted never exceeds it).
fn summarize(
    total_students: i64,
    by_purpose: &[(String, i64, i64)],
    generated_at: String,
) -> PrivacyConsentSummary {
    let counts: Vec<PrivacyConsentPurposeCount> = PURPOSES
        .iter()
        .map(|purpose| {
            let (granted, revoked) = by_purpose
                .iter()
                .find(|(name, _, _)| name == purpose)
                .map_or((0, 0), |(_, granted, revoked)| (*granted, *revoked));
            PrivacyConsentPurposeCount {
                purpose: (*purpose).to_string(),
                granted,
                revoked,
                students_without_grant: (total_students - granted).max(0),
            }
        })
        .collect();
    let without = |purpose: &str| {
        counts
            .iter()
            .find(|count| count.purpose == purpose)
            .map_or(total_students, |count| count.students_without_grant)
    };
    PrivacyConsentSummary {
        total_students,
        students_without_media_consent: without("media"),
        students_without_marketing_consent: without("marketing"),
        by_purpose: counts,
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

fn consent_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "PRIVACY_CONSENT_NOT_FOUND",
        "Privacy consent not found.",
    )
}

fn already_granted() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "PRIVACY_CONSENT_ALREADY_GRANTED",
        "This student already has a granted consent for this purpose.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "PRIVACY_CONSENT_INVALID_TRANSITION",
        "Only a granted consent can be revoked.",
    )
}

/// Maps the one-granted-row partial-unique-index race to
/// the same 409 the pre-check returns.
fn map_grant_write_error(error: sqlx::Error) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => already_granted(),
        other => ApiError::from(other),
    }
}

struct Caller {
    authorized: Authorized,
    center_id: String,
    is_manager: bool,
    is_student: bool,
    is_parent: bool,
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
    let has = |role: &str| roles.iter().any(|held| held == role);
    Ok(Caller {
        authorized,
        center_id,
        is_manager: MANAGER_ROLES.iter().any(|role| has(role)),
        is_student: has("STUDENT"),
        is_parent: has("PARENT"),
    })
}

/// Audit row inside the caller's transaction, so a
/// consent change and its audit entry commit or roll back
/// together. Metadata carries the purpose and ids only --
/// never names, contact data or the free-text reason.
async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    action: &str,
    consent_id: &str,
    student_user_id: &str,
    purpose: &str,
) -> Result<(), ApiError> {
    let metadata = serde_json::json!({
        "studentUserId": student_user_id,
        "purpose": purpose,
    })
    .to_string();
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, 'privacy_consent', $4, $5::jsonb)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(consent_id)
    .bind(metadata)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The student must be an active STUDENT account of this
/// center; anything else is a validation error that leaks
/// nothing about other centers' accounts.
async fn require_student(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    student_user_id: &str,
) -> Result<(), ApiError> {
    let ok = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS ( \
             SELECT 1 FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id \
             WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
               AND u.status = 'active' AND r.code = 'STUDENT')",
    )
    .bind(student_user_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    if ok {
        Ok(())
    } else {
        Err(ApiError::validation(
            "studentUserId must be an active student account of this center.",
        ))
    }
}

/// A named guardian must be an active PARENT account of
/// this center with an active parent-student link to the
/// student, so consent is never recorded from an
/// unverified relationship.
async fn require_guardian(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    student_user_id: &str,
    guardian_user_id: Option<&str>,
) -> Result<(), ApiError> {
    let Some(guardian_user_id) = guardian_user_id else {
        return Ok(());
    };
    let ok = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS ( \
             SELECT 1 FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id \
             JOIN parent_student_links l \
               ON l.parent_user_id = u.id \
              AND l.student_user_id = $3::uuid \
              AND l.center_id = $2::uuid \
              AND l.deleted_at IS NULL \
             WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
               AND u.status = 'active' AND r.code = 'PARENT')",
    )
    .bind(guardian_user_id)
    .bind(center_id)
    .bind(student_user_id)
    .fetch_one(&mut **tx)
    .await?;
    if ok {
        Ok(())
    } else {
        Err(ApiError::validation(
            "guardianUserId must be an active parent account of this center \
             linked to the student.",
        ))
    }
}

/// A recorded grant time may be in the past (paper form)
/// but never in the future; offsets make a text compare
/// useless, so the database compares the instants.
async fn require_granted_at(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    granted_at: Option<&str>,
) -> Result<(), ApiError> {
    let Some(granted_at) = granted_at else {
        return Ok(());
    };
    let ok = sqlx::query_scalar::<_, bool>("SELECT $1::timestamptz <= now()")
        .bind(granted_at)
        .fetch_one(&mut **tx)
        .await?;
    if ok {
        Ok(())
    } else {
        Err(ApiError::validation("grantedAt must not be in the future."))
    }
}

const CONSENT_SELECT: &str = "SELECT pc.id::text AS id, \
    pc.student_user_id::text AS student_user_id, \
    student.full_name AS student_name, \
    pc.guardian_user_id::text AS guardian_user_id, \
    guardian.full_name AS guardian_name, \
    pc.purpose, pc.status, pc.source, pc.policy_version, \
    pc.granted_at::text AS granted_at, \
    pc.revoked_at::text AS revoked_at, pc.revoke_reason, \
    pc.recorded_by::text AS recorded_by, \
    pc.created_at::text AS created_at, \
    pc.updated_at::text AS updated_at \
    FROM privacy_consents pc \
    JOIN users student ON student.id = pc.student_user_id \
    LEFT JOIN users guardian ON guardian.id = pc.guardian_user_id";

/// Maps one database row; manual because sqlx is built
/// without the derive feature and the column count
/// exceeds tuple `FromRow`.
fn consent_from_row(row: &sqlx::postgres::PgRow) -> Result<PrivacyConsent, ApiError> {
    use sqlx::Row;
    Ok(PrivacyConsent {
        id: row.try_get("id")?,
        student_user_id: row.try_get("student_user_id")?,
        student_name: row.try_get("student_name")?,
        guardian_user_id: row.try_get("guardian_user_id")?,
        guardian_name: row.try_get("guardian_name")?,
        purpose: row.try_get("purpose")?,
        status: row.try_get("status")?,
        source: row.try_get("source")?,
        policy_version: row.try_get("policy_version")?,
        granted_at: row.try_get("granted_at")?,
        revoked_at: row.try_get("revoked_at")?,
        revoke_reason: row.try_get("revoke_reason")?,
        recorded_by: row.try_get("recorded_by")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_consent(
    pool: &sqlx::PgPool,
    center_id: &str,
    consent_id: &str,
) -> Result<PrivacyConsent, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{CONSENT_SELECT} WHERE pc.id = $1::uuid \
           AND pc.center_id = $2::uuid AND pc.deleted_at IS NULL"
    )))
    .bind(consent_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => consent_from_row(&row),
        None => Err(consent_not_found()),
    }
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/privacy/consents` — records one consent
/// grant for one student and purpose.
#[utoipa::path(
    post,
    path = "/api/v1/privacy/consents",
    tag = "privacy",
    description = "Record one privacy consent grant (phase 1, feature 41): studentUserId must be an active STUDENT of the caller's center, guardianUserId when given an active PARENT of the center actively linked to the student (omit when an adult student consented for themselves), purpose one of training_operations/notifications/media/marketing/ai_processing/third_party_sharing (separate scopes, never one blanket consent), source one of in_app/paper_form/contract/import_record, policyVersion 1-50 characters (the published policy version consented against), optional grantedAt ISO-8601 with offset and not in the future (defaults to now). A second live grant for the same student and purpose answers 409 PRIVACY_CONSENT_ALREADY_GRANTED; revoke first, then a re-grant inserts a new history row. Recording consent only: this does not by itself block media/marketing/AI processing elsewhere yet. Requires permission privacy-consents:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = CreatePrivacyConsentRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded consent grant", body = Envelope<PrivacyConsent>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_privacy_consent(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreatePrivacyConsentRequest>,
) -> Result<(StatusCode, Json<Envelope<PrivacyConsent>>), ApiError> {
    let caller = authorize(&state, &headers, "privacy-consents:manage", &MANAGER_ROLES).await?;
    let grant = validate_grant(request)?;

    let mut tx = state.pool.begin().await?;
    require_student(&mut tx, &caller.center_id, &grant.student_user_id).await?;
    require_guardian(
        &mut tx,
        &caller.center_id,
        &grant.student_user_id,
        grant.guardian_user_id.as_deref(),
    )
    .await?;
    require_granted_at(&mut tx, grant.granted_at.as_deref()).await?;
    let already = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM privacy_consents \
         WHERE center_id = $1::uuid AND student_user_id = $2::uuid \
           AND purpose = $3 AND status = 'granted' \
           AND deleted_at IS NULL)",
    )
    .bind(&caller.center_id)
    .bind(&grant.student_user_id)
    .bind(&grant.purpose)
    .fetch_one(&mut *tx)
    .await?;
    if already {
        return Err(already_granted());
    }
    let consent_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO privacy_consents \
             (center_id, student_user_id, guardian_user_id, purpose, \
              source, policy_version, granted_at, recorded_by, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, \
              COALESCE($7::timestamptz, now()), $8::uuid, $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&grant.student_user_id)
    .bind(grant.guardian_user_id.as_deref())
    .bind(&grant.purpose)
    .bind(&grant.source)
    .bind(&grant.policy_version)
    .bind(grant.granted_at.as_deref())
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(map_grant_write_error)?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "privacy.consent_granted",
        &consent_id,
        &grant.student_user_id,
        &grant.purpose,
    )
    .await?;
    tx.commit().await?;

    let created = fetch_consent(&state.pool, &caller.center_id, &consent_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/privacy/consents` — consent records in
/// the caller's scope, newest grant first.
#[utoipa::path(
    get,
    path = "/api/v1/privacy/consents",
    tag = "privacy",
    description = "List privacy consent records (phase 1, feature 41), newest grant first, paginated (page/perPage, default 20, max 100), optionally filtered by studentId, purpose and status (granted/revoked); revoked history rows stay listed. Scope is narrowed in the query: managers (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR) see the whole center, a STUDENT only their own records, a PARENT only actively linked children's records. Requires permission privacy-consents:read.",
    params(ListPrivacyConsentsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of consent records with meta", body = Envelope<Vec<PrivacyConsent>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_privacy_consents(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPrivacyConsentsQuery>,
) -> Result<Json<Envelope<Vec<PrivacyConsent>>>, ApiError> {
    let caller = authorize(&state, &headers, "privacy-consents:read", &READER_ROLES).await?;
    let student_id = query
        .student_id
        .as_deref()
        .map(|value| validate_uuid("studentId must be a student id.", value))
        .transpose()?;
    let purpose = query
        .purpose
        .map(|value| {
            validate_choice(
                "purpose must be one of training_operations, notifications, media, \
                 marketing, ai_processing, third_party_sharing.",
                Some(value),
                &PURPOSES,
                "training_operations",
            )
        })
        .transpose()?;
    let status = query
        .status
        .map(|value| {
            validate_choice(
                "status must be one of granted, revoked.",
                Some(value),
                &STATUSES,
                "granted",
            )
        })
        .transpose()?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    // Scope inside the query: managers center-wide, a
    // student their own rows, a parent actively linked
    // children's rows; holding several roles unions them.
    let scope = "($5 OR ($6 AND pc.student_user_id = $8::uuid) \
        OR ($7 AND EXISTS (SELECT 1 FROM parent_student_links l \
             WHERE l.center_id = pc.center_id \
               AND l.parent_user_id = $8::uuid \
               AND l.student_user_id = pc.student_user_id \
               AND l.deleted_at IS NULL)))";
    let filters = "pc.center_id = $1::uuid AND pc.deleted_at IS NULL \
        AND ($2::uuid IS NULL OR pc.student_user_id = $2::uuid) \
        AND ($3::text IS NULL OR pc.purpose = $3) \
        AND ($4::text IS NULL OR pc.status = $4)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM privacy_consents pc WHERE {filters} AND {scope}"
    )))
    .bind(&caller.center_id)
    .bind(student_id.as_deref())
    .bind(purpose.as_deref())
    .bind(status.as_deref())
    .bind(caller.is_manager)
    .bind(caller.is_student)
    .bind(caller.is_parent)
    .bind(caller.authorized.user_id())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{CONSENT_SELECT} WHERE {filters} AND {scope} \
         ORDER BY pc.granted_at DESC, pc.created_at DESC \
         LIMIT $9 OFFSET $10"
    )))
    .bind(&caller.center_id)
    .bind(student_id.as_deref())
    .bind(purpose.as_deref())
    .bind(status.as_deref())
    .bind(caller.is_manager)
    .bind(caller.is_student)
    .bind(caller.is_parent)
    .bind(caller.authorized.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.iter()
            .map(consent_from_row)
            .collect::<Result<Vec<_>, _>>()?,
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/privacy/consents/summary` — consent
/// coverage counts of the center.
#[utoipa::path(
    get,
    path = "/api/v1/privacy/consents/summary",
    tag = "privacy",
    description = "Center-wide privacy consent coverage (phase 1, feature 41): totalStudents (active STUDENT accounts), zero-filled granted/revoked counts for all six purposes with studentsWithoutGrant per purpose, and studentsWithoutMediaConsent / studentsWithoutMarketingConsent (active students with no currently granted consent for that purpose). Manager-only even though students/parents may list their own records. Requires permission privacy-consents:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The consent coverage summary", body = Envelope<PrivacyConsentSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn privacy_consent_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<PrivacyConsentSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "privacy-consents:manage", &MANAGER_ROLES).await?;

    let total_students = sqlx::query_scalar::<_, i64>(
        "SELECT count(DISTINCT u.id) FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id \
         WHERE u.center_id = $1::uuid AND u.status = 'active' \
           AND r.code = 'STUDENT'",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    let by_purpose = sqlx::query_as::<_, (String, i64, i64)>(
        "SELECT purpose, \
           count(*) FILTER (WHERE status = 'granted'), \
           count(*) FILTER (WHERE status = 'revoked') \
         FROM privacy_consents \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
         GROUP BY purpose",
    )
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?;
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(summarize(
        total_students,
        &by_purpose,
        generated_at,
    )))
}

/// `POST /api/v1/privacy/consents/{id}/revoke` — records
/// the withdrawal of one granted consent.
#[utoipa::path(
    post,
    path = "/api/v1/privacy/consents/{id}/revoke",
    tag = "privacy",
    description = "Record the withdrawal of one granted privacy consent (phase 1, feature 41): optional reason up to 500 characters, stored on the row and never written to the audit log. The row stays as revoked history; granting again afterwards inserts a new row. Revoking an already revoked consent answers 422 PRIVACY_CONSENT_INVALID_TRANSITION; a missing, other-center or out-of-scope consent answers PRIVACY_CONSENT_NOT_FOUND. Requires permission privacy-consents:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "Privacy consent id")),
    request_body = RevokePrivacyConsentRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The consent after the revoke", body = Envelope<PrivacyConsent>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn revoke_privacy_consent(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(consent_id): Path<String>,
    Json(request): Json<RevokePrivacyConsentRequest>,
) -> Result<Json<Envelope<PrivacyConsent>>, ApiError> {
    let caller = authorize(&state, &headers, "privacy-consents:manage", &MANAGER_ROLES).await?;
    let consent_id = validate_uuid("id must be a privacy consent id.", &consent_id)
        .map_err(|_| consent_not_found())?;
    let reason = validate_revoke(request)?;

    let mut tx = state.pool.begin().await?;
    let current = sqlx::query_as::<_, (String, String, String)>(
        "SELECT status, student_user_id::text, purpose FROM privacy_consents \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&consent_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((status, student_user_id, purpose)) = current else {
        return Err(consent_not_found());
    };
    if !revoke_allowed(&status) {
        return Err(invalid_transition());
    }
    sqlx::query(
        "UPDATE privacy_consents \
         SET status = 'revoked', revoked_at = now(), \
             revoke_reason = $3, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&consent_id)
    .bind(&caller.center_id)
    .bind(reason.as_deref())
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "privacy.consent_revoked",
        &consent_id,
        &student_user_id,
        &purpose,
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_consent(&state.pool, &caller.center_id, &consent_id).await?;
    Ok(Envelope::ok(updated))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant_request() -> CreatePrivacyConsentRequest {
        CreatePrivacyConsentRequest {
            student_user_id: "11111111-1111-4111-8111-111111111111".to_string(),
            guardian_user_id: None,
            purpose: "media".to_string(),
            source: "paper_form".to_string(),
            policy_version: "2026-12".to_string(),
            granted_at: None,
        }
    }

    #[test]
    fn grant_validation_trims_and_accepts_guardian_and_date() {
        let mut request = grant_request();
        request.guardian_user_id = Some("22222222-2222-4222-8222-222222222222".to_string());
        request.policy_version = "  v1.0  ".to_string();
        request.granted_at = Some("2026-12-18T09:30:00+07:00".to_string());
        let validated = validate_grant(request).expect("valid grant");
        assert_eq!(validated.purpose, "media");
        assert_eq!(validated.source, "paper_form");
        assert_eq!(validated.policy_version, "v1.0");
        assert!(validated.guardian_user_id.is_some());
        assert!(validated.granted_at.is_some());
    }

    #[test]
    fn grant_validation_accepts_every_purpose_and_source() {
        for purpose in PURPOSES {
            let mut request = grant_request();
            request.purpose = purpose.to_string();
            assert!(validate_grant(request).is_ok(), "{purpose}");
        }
        for source in SOURCES {
            let mut request = grant_request();
            request.source = source.to_string();
            assert!(validate_grant(request).is_ok(), "{source}");
        }
    }

    #[test]
    fn grant_validation_rejects_bad_input() {
        let mut bad_student = grant_request();
        bad_student.student_user_id = "not-a-uuid".to_string();
        assert!(validate_grant(bad_student).is_err());

        // The guardian can never be the student themselves.
        let mut self_guardian = grant_request();
        self_guardian.guardian_user_id = Some(self_guardian.student_user_id.clone());
        assert!(validate_grant(self_guardian).is_err());

        // No blanket consent: an unknown purpose is refused.
        let mut blanket = grant_request();
        blanket.purpose = "all".to_string();
        assert!(validate_grant(blanket).is_err());

        let mut bad_source = grant_request();
        bad_source.source = "verbal".to_string();
        assert!(validate_grant(bad_source).is_err());

        // The policy version is always recorded.
        let mut no_policy = grant_request();
        no_policy.policy_version = "   ".to_string();
        assert!(validate_grant(no_policy).is_err());

        let mut long_policy = grant_request();
        long_policy.policy_version = "v".repeat(51);
        assert!(validate_grant(long_policy).is_err());

        let mut no_offset = grant_request();
        no_offset.granted_at = Some("2026-12-18T09:30:00".to_string());
        assert!(validate_grant(no_offset).is_err());
    }

    #[test]
    fn revoke_validation_trims_reason() {
        let validated = validate_revoke(RevokePrivacyConsentRequest {
            reason: Some("  Phụ huynh yêu cầu rút  ".to_string()),
        })
        .expect("valid revoke");
        assert_eq!(validated.as_deref(), Some("Phụ huynh yêu cầu rút"));

        let blank = validate_revoke(RevokePrivacyConsentRequest {
            reason: Some("   ".to_string()),
        })
        .expect("valid revoke");
        assert_eq!(blank, None);

        let long = validate_revoke(RevokePrivacyConsentRequest {
            reason: Some("a".repeat(501)),
        });
        assert!(long.is_err());
    }

    #[test]
    fn only_a_granted_consent_can_be_revoked() {
        assert!(revoke_allowed("granted"));
        assert!(!revoke_allowed("revoked"));
        assert!(!revoke_allowed("draft"));
    }

    #[test]
    fn summary_zero_fills_purposes_and_counts_gaps() {
        let summary = summarize(
            10,
            &[
                ("media".to_string(), 4, 1),
                ("marketing".to_string(), 0, 2),
                ("training_operations".to_string(), 10, 0),
            ],
            "2026-12-19T00:00:00Z".to_string(),
        );
        assert_eq!(summary.by_purpose.len(), 6);
        assert_eq!(summary.by_purpose[0].purpose, "training_operations");
        assert_eq!(summary.by_purpose[0].students_without_grant, 0);
        assert_eq!(summary.by_purpose[2].granted, 4);
        assert_eq!(summary.by_purpose[2].revoked, 1);
        assert_eq!(summary.students_without_media_consent, 6);
        assert_eq!(summary.students_without_marketing_consent, 10);
        // A purpose with no rows at all is zero-filled.
        assert_eq!(summary.by_purpose[4].purpose, "ai_processing");
        assert_eq!(summary.by_purpose[4].granted, 0);
        assert_eq!(summary.by_purpose[4].students_without_grant, 10);
    }

    #[test]
    fn summary_never_counts_negative_gaps() {
        // Granted rows of since-deactivated students can
        // outnumber the active total; the gap floors at 0.
        let summary = summarize(
            2,
            &[("media".to_string(), 5, 0)],
            "2026-12-19T00:00:00Z".to_string(),
        );
        assert_eq!(summary.students_without_media_consent, 0);
        assert_eq!(summary.students_without_marketing_consent, 2);
    }
}
