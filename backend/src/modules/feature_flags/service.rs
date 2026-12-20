//! Service layer for feature flags, A/B
//! assignment and the status page (phase 9,
//! feature 81): flag and incident validation, the
//! flag and incident lifecycles, the deterministic
//! bucket assignment and the transactions that keep
//! each write together with its audit row. Handlers
//! authenticate and check the permission; this
//! layer re-checks the matrix role from the
//! caller's roles, so a custom role holding a
//! permission alone reaches nothing.
//!
//! Assumptions pending the owner's word: flag keys
//! are immutable lowercase slugs unique among live
//! flags of a center, lifecycle `draft` -> `active`
//! <-> `paused` -> `archived` (an active flag is
//! paused before archiving, soft-delete only a
//! draft or archived flag, archived is final and
//! locked for edits), rollout and treatment
//! percentages are whole percents, evaluation is a
//! staff preview under the read permission and is
//! not audited (the subject id is never stored),
//! incidents move `investigating`/`identified`/
//! `monitoring` -> `resolved` (resolved is final
//! and kept as history), the overall state is
//! `outage` with an open critical incident,
//! `degraded` with any other open incident and
//! `operational` otherwise, and the roles in the
//! migration. This slice calls no external flag
//! service, sends nothing and publishes no public
//! status page.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::feature_flags::repository::{
    self, FlagFields, FlagFilter, FlagRow, IncidentFields, IncidentFilter, IncidentRow, SummaryRow,
};

pub const FLAG_STATUSES: [&str; 4] = ["draft", "active", "paused", "archived"];
pub const INCIDENT_SEVERITIES: [&str; 3] = ["minor", "major", "critical"];
pub const INCIDENT_STATUSES: [&str; 4] = ["investigating", "identified", "monitoring", "resolved"];

/// Roles that may read flags, evaluate assignments
/// and read the status page.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage flags and incidents.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

/// Authenticated caller with matrix roles, built by
/// the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn has_role(&self, roles: &[&str]) -> bool {
        self.roles.iter().any(|role| roles.contains(&role.as_str()))
    }

    fn is_reader(&self) -> bool {
        self.has_role(&READER_ROLES)
    }

    fn is_manager(&self) -> bool {
        self.has_role(&MANAGER_ROLES)
    }
}

// ---------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn flag_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "FEATURE_FLAG_NOT_FOUND",
        "The requested feature flag does not exist.",
    )
}

fn flag_key_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "FEATURE_FLAG_KEY_ALREADY_EXISTS",
        "Another live feature flag of this center already uses this flag key.",
    )
}

fn flag_invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "FEATURE_FLAG_INVALID_TRANSITION",
        "The feature flag is not in a status that allows this action.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn incident_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "STATUS_INCIDENT_NOT_FOUND",
        "The requested status incident does not exist.",
    )
}

fn incident_invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "STATUS_INCIDENT_INVALID_TRANSITION",
        "The status incident is not in a status that allows this action.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

/// Maps the live-key unique-index race to the same
/// conflict the pre-check returns.
fn map_flag_write_error(error: sqlx::Error) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            flag_key_already_exists()
        }
        other => ApiError::from(other),
    }
}

// ---------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------

/// Canonical UUID text form, so a malformed id
/// answers the same not-found as a foreign one.
pub fn valid_uuid(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.chars().all(|ch| ch.is_ascii_hexdigit()))
}

/// Flag keys are lowercase slugs of 2-64
/// characters starting with a letter, so they stay
/// stable identifiers in code and URLs.
pub fn valid_flag_key(raw: &str) -> bool {
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    (2..=64).contains(&raw.len())
        && raw.chars().all(|ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '_' | '.' | '-')
        })
}

/// FNV-1a 64-bit hash: small, stable across
/// releases and platforms, and good enough to
/// spread subjects over buckets. It is an
/// assignment hash, never a security primitive.
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Deterministic bucket in basis points (0-9999)
/// for one subject under one flag of one center.
/// The rollout bucket and the variant bucket hash
/// different inputs, so raising the rollout never
/// flips a subject between control and treatment.
/// Which of the two independent buckets to hash.
#[derive(Clone, Copy)]
enum BucketKind {
    Rollout,
    Variant,
}

fn bucket_basis_points(center_id: &str, flag_key: &str, subject_id: &str, kind: BucketKind) -> i32 {
    let suffix = match kind {
        BucketKind::Rollout => "",
        BucketKind::Variant => ":variant",
    };
    let input = format!("{center_id}:{flag_key}:{subject_id}{suffix}");
    let bucket = fnv1a_64(input.as_bytes()) % 10_000;
    i32::try_from(bucket).unwrap_or(0)
}

/// The evaluated assignment of one subject.
#[derive(Debug)]
pub struct Evaluation {
    pub enabled: bool,
    /// `off`, `control` or `treatment`.
    pub variant: &'static str,
    pub bucket_basis_points: i32,
    pub variant_bucket_basis_points: i32,
}

/// Assigns a subject to a flag: only an `active`
/// flag can enable anyone, the rollout bucket must
/// fall inside the rollout percentage, and the
/// independent variant bucket then splits the
/// enabled subjects by the treatment percentage.
pub fn evaluate_assignment(center_id: &str, flag: &FlagRow, subject_id: &str) -> Evaluation {
    let bucket = bucket_basis_points(center_id, &flag.flag_key, subject_id, BucketKind::Rollout);
    let variant_bucket =
        bucket_basis_points(center_id, &flag.flag_key, subject_id, BucketKind::Variant);
    let enabled = flag.status == "active" && bucket < flag.rollout_percent * 100;
    let variant = if !enabled {
        "off"
    } else if variant_bucket < flag.treatment_percent * 100 {
        "treatment"
    } else {
        "control"
    };
    Evaluation {
        enabled,
        variant,
        bucket_basis_points: bucket,
        variant_bucket_basis_points: variant_bucket,
    }
}

/// Overall status-page state from the open
/// incident severities.
pub fn overall_status(summary: &SummaryRow) -> &'static str {
    if summary.incidents_open_critical > 0 {
        "outage"
    } else if summary.incidents_open > 0 {
        "degraded"
    } else {
        "operational"
    }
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

fn clean_percent(value: Option<i32>, default: i32, message: &'static str) -> Result<i32, ApiError> {
    let percent = value.unwrap_or(default);
    if (0..=100).contains(&percent) {
        Ok(percent)
    } else {
        Err(ApiError::validation(message))
    }
}

fn require_reader(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_reader() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

fn require_manager(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_manager() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

// ---------------------------------------------------------------------
// Flags
// ---------------------------------------------------------------------

/// Validated flag input from the handler DTO. The
/// key is only read at creation.
pub struct FlagInput {
    pub flag_key: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub rollout_percent: Option<i32>,
    pub treatment_percent: Option<i32>,
}

struct CleanedFlag {
    name: String,
    description: Option<String>,
    rollout_percent: i32,
    treatment_percent: i32,
}

fn clean_flag(input: FlagInput) -> Result<CleanedFlag, ApiError> {
    Ok(CleanedFlag {
        name: clean_required(&input.name, 160, "name must be 1-160 characters.")?,
        description: clean_optional(
            input.description,
            1000,
            "description must be at most 1000 characters.",
        )?,
        rollout_percent: clean_percent(
            input.rollout_percent,
            0,
            "rolloutPercent must be between 0 and 100.",
        )?,
        treatment_percent: clean_percent(
            input.treatment_percent,
            50,
            "treatmentPercent must be between 0 and 100.",
        )?,
    })
}

fn clean_flag_key(raw: Option<&str>) -> Result<String, ApiError> {
    let key = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::validation(
                "flagKey is required and must be a lowercase slug of 2-64 characters.",
            )
        })?;
    if valid_flag_key(key) {
        Ok(key.to_string())
    } else {
        Err(ApiError::validation(
            "flagKey must be a lowercase slug of 2-64 characters starting with a letter.",
        ))
    }
}

/// Flag list query, already split by the handler.
pub struct FlagListQuery<'a> {
    pub status: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_flags(
    pool: &PgPool,
    caller: &Caller,
    query: FlagListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<FlagRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if FLAG_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be draft, active, paused or archived.",
            ));
        }
    };
    let search = query.search.map(str::trim).filter(|raw| !raw.is_empty());
    if search.is_some_and(|raw| raw.chars().count() > 160) {
        return Err(ApiError::validation(
            "search must be at most 160 characters.",
        ));
    }
    repository::list_flags(
        pool,
        &caller.center_id,
        &FlagFilter { status, search },
        limit,
        offset,
    )
    .await
}

async fn fetch_flag_or_404(
    pool: &PgPool,
    caller: &Caller,
    flag_id: &str,
) -> Result<FlagRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(flag_id) {
        return Err(flag_not_found());
    }
    repository::fetch_flag(pool, &caller.center_id, flag_id)
        .await?
        .ok_or_else(flag_not_found)
}

pub async fn get_flag(pool: &PgPool, caller: &Caller, flag_id: &str) -> Result<FlagRow, ApiError> {
    fetch_flag_or_404(pool, caller, flag_id).await
}

/// Creates a draft flag; activation is a separate
/// audited step so a flag never rolls out by
/// accident at creation time.
pub async fn create_flag(
    pool: &PgPool,
    caller: &Caller,
    input: FlagInput,
) -> Result<FlagRow, ApiError> {
    require_manager(caller)?;
    let flag_key = clean_flag_key(input.flag_key.as_deref())?;
    let cleaned = clean_flag(input)?;
    if repository::fetch_flag_by_key(pool, &caller.center_id, &flag_key)
        .await?
        .is_some()
    {
        return Err(flag_key_already_exists());
    }
    let mut tx = pool.begin().await?;
    let flag_id = repository::insert_flag(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &flag_key,
        &FlagFields {
            name: &cleaned.name,
            description: cleaned.description.as_deref(),
            rollout_percent: cleaned.rollout_percent,
            treatment_percent: cleaned.treatment_percent,
        },
    )
    .await
    .map_err(map_flag_write_error)?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "feature_flag.created",
        "feature_flag",
        &flag_id,
        serde_json::json!({
            "flagKey": flag_key,
            "status": "draft",
            "rolloutPercent": cleaned.rollout_percent,
            "treatmentPercent": cleaned.treatment_percent,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_flag_or_404(pool, caller, &flag_id).await
}

/// Locks the flag for a manager write; another
/// center's flag reads as missing.
async fn lock_flag(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    flag_id: &str,
) -> Result<repository::LockedFlag, ApiError> {
    if !valid_uuid(flag_id) {
        return Err(flag_not_found());
    }
    repository::lock_flag(tx, &caller.center_id, flag_id)
        .await?
        .ok_or_else(flag_not_found)
}

/// Replaces the editable fields. The key never
/// changes, and an archived flag is locked.
pub async fn update_flag(
    pool: &PgPool,
    caller: &Caller,
    flag_id: &str,
    input: FlagInput,
) -> Result<FlagRow, ApiError> {
    require_manager(caller)?;
    let cleaned = clean_flag(input)?;
    let mut tx = pool.begin().await?;
    let locked = lock_flag(&mut tx, caller, flag_id).await?;
    if locked.status == "archived" {
        return Err(flag_invalid_transition(&locked.status));
    }
    repository::update_flag(
        &mut tx,
        &caller.center_id,
        flag_id,
        &caller.user_id,
        &FlagFields {
            name: &cleaned.name,
            description: cleaned.description.as_deref(),
            rollout_percent: cleaned.rollout_percent,
            treatment_percent: cleaned.treatment_percent,
        },
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "feature_flag.updated",
        "feature_flag",
        flag_id,
        serde_json::json!({
            "flagKey": locked.flag_key,
            "status": locked.status,
            "rolloutPercent": cleaned.rollout_percent,
            "treatmentPercent": cleaned.treatment_percent,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_flag_or_404(pool, caller, flag_id).await
}

/// One lifecycle step of a flag, with the statuses
/// it may start from.
async fn transition_flag(
    pool: &PgPool,
    caller: &Caller,
    flag_id: &str,
    action: &str,
    from: &[&str],
    to: &str,
) -> Result<FlagRow, ApiError> {
    require_manager(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_flag(&mut tx, caller, flag_id).await?;
    if !from.contains(&locked.status.as_str()) {
        return Err(flag_invalid_transition(&locked.status));
    }
    repository::set_flag_status(&mut tx, &caller.center_id, flag_id, &caller.user_id, to).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        action,
        "feature_flag",
        flag_id,
        serde_json::json!({
            "flagKey": locked.flag_key,
            "fromStatus": locked.status,
            "status": to,
            "rolloutPercent": locked.rollout_percent,
            "treatmentPercent": locked.treatment_percent,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_flag_or_404(pool, caller, flag_id).await
}

pub async fn activate_flag(
    pool: &PgPool,
    caller: &Caller,
    flag_id: &str,
) -> Result<FlagRow, ApiError> {
    transition_flag(
        pool,
        caller,
        flag_id,
        "feature_flag.activated",
        &["draft", "paused"],
        "active",
    )
    .await
}

pub async fn pause_flag(
    pool: &PgPool,
    caller: &Caller,
    flag_id: &str,
) -> Result<FlagRow, ApiError> {
    transition_flag(
        pool,
        caller,
        flag_id,
        "feature_flag.paused",
        &["active"],
        "paused",
    )
    .await
}

pub async fn archive_flag(
    pool: &PgPool,
    caller: &Caller,
    flag_id: &str,
) -> Result<FlagRow, ApiError> {
    transition_flag(
        pool,
        caller,
        flag_id,
        "feature_flag.archived",
        &["draft", "paused"],
        "archived",
    )
    .await
}

/// Only a draft or archived flag may be removed,
/// so a live rollout is never deleted by mistake.
pub async fn delete_flag(pool: &PgPool, caller: &Caller, flag_id: &str) -> Result<(), ApiError> {
    require_manager(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_flag(&mut tx, caller, flag_id).await?;
    if !matches!(locked.status.as_str(), "draft" | "archived") {
        return Err(flag_invalid_transition(&locked.status));
    }
    repository::soft_delete_flag(&mut tx, &caller.center_id, flag_id, &caller.user_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "feature_flag.deleted",
        "feature_flag",
        flag_id,
        serde_json::json!({
            "flagKey": locked.flag_key,
            "status": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Evaluates one flag for one subject. The subject
/// id is used for the bucket hash only: it is never
/// stored and the evaluation is not audited.
pub async fn evaluate_flag(
    pool: &PgPool,
    caller: &Caller,
    flag_key: &str,
    subject_id: &str,
) -> Result<(FlagRow, Evaluation), ApiError> {
    require_reader(caller)?;
    let subject = subject_id.trim();
    if subject.is_empty() || subject.chars().count() > 128 {
        return Err(ApiError::validation("subjectId must be 1-128 characters."));
    }
    if !valid_flag_key(flag_key.trim()) {
        return Err(flag_not_found());
    }
    let flag = repository::fetch_flag_by_key(pool, &caller.center_id, flag_key.trim())
        .await?
        .ok_or_else(flag_not_found)?;
    let evaluation = evaluate_assignment(&caller.center_id, &flag, subject);
    Ok((flag, evaluation))
}

// ---------------------------------------------------------------------
// Incidents and the status page
// ---------------------------------------------------------------------

/// Incident input from the handler DTO.
pub struct IncidentInput {
    pub title: String,
    pub message: Option<String>,
    pub severity: Option<String>,
    pub status: Option<String>,
}

struct CleanedIncident {
    title: String,
    message: Option<String>,
    severity: String,
    status: String,
}

fn clean_incident(input: IncidentInput) -> Result<CleanedIncident, ApiError> {
    let severity = input
        .severity
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or("minor")
        .to_string();
    if !INCIDENT_SEVERITIES.contains(&severity.as_str()) {
        return Err(ApiError::validation(
            "severity must be minor, major or critical.",
        ));
    }
    let status = input
        .status
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or("investigating")
        .to_string();
    if !INCIDENT_STATUSES.contains(&status.as_str()) || status == "resolved" {
        return Err(ApiError::validation(
            "status must be investigating, identified or monitoring at creation.",
        ));
    }
    Ok(CleanedIncident {
        title: clean_required(&input.title, 200, "title must be 1-200 characters.")?,
        message: clean_optional(
            input.message,
            2000,
            "message must be at most 2000 characters.",
        )?,
        severity,
        status,
    })
}

/// Incident list query, already split by the
/// handler.
pub struct IncidentListQuery<'a> {
    pub status: Option<&'a str>,
    pub severity: Option<&'a str>,
}

pub async fn list_incidents(
    pool: &PgPool,
    caller: &Caller,
    query: IncidentListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<IncidentRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if INCIDENT_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be investigating, identified, monitoring or resolved.",
            ));
        }
    };
    let severity = match query.severity {
        None => None,
        Some(raw) if INCIDENT_SEVERITIES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "severity must be minor, major or critical.",
            ));
        }
    };
    repository::list_incidents(
        pool,
        &caller.center_id,
        &IncidentFilter { status, severity },
        limit,
        offset,
    )
    .await
}

async fn fetch_incident_or_404(
    pool: &PgPool,
    caller: &Caller,
    incident_id: &str,
) -> Result<IncidentRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(incident_id) {
        return Err(incident_not_found());
    }
    repository::fetch_incident(pool, &caller.center_id, incident_id)
        .await?
        .ok_or_else(incident_not_found)
}

pub async fn create_incident(
    pool: &PgPool,
    caller: &Caller,
    input: IncidentInput,
) -> Result<IncidentRow, ApiError> {
    require_manager(caller)?;
    let cleaned = clean_incident(input)?;
    let mut tx = pool.begin().await?;
    let incident_id = repository::insert_incident(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &IncidentFields {
            title: &cleaned.title,
            message: cleaned.message.as_deref(),
            severity: &cleaned.severity,
            status: &cleaned.status,
        },
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "status_incident.created",
        "status_incident",
        &incident_id,
        serde_json::json!({
            "severity": cleaned.severity,
            "status": cleaned.status,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_incident_or_404(pool, caller, &incident_id).await
}

/// Moves an open incident to a new status,
/// including resolving it. A resolved incident is
/// final and kept as history.
pub async fn set_incident_status(
    pool: &PgPool,
    caller: &Caller,
    incident_id: &str,
    status: &str,
) -> Result<IncidentRow, ApiError> {
    require_manager(caller)?;
    let status = status.trim();
    if !INCIDENT_STATUSES.contains(&status) {
        return Err(ApiError::validation(
            "status must be investigating, identified, monitoring or resolved.",
        ));
    }
    let mut tx = pool.begin().await?;
    if !valid_uuid(incident_id) {
        return Err(incident_not_found());
    }
    let locked = repository::lock_incident(&mut tx, &caller.center_id, incident_id)
        .await?
        .ok_or_else(incident_not_found)?;
    if locked.status == "resolved" || locked.status == status {
        return Err(incident_invalid_transition(&locked.status));
    }
    repository::set_incident_status(
        &mut tx,
        &caller.center_id,
        incident_id,
        &caller.user_id,
        status,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "status_incident.status_changed",
        "status_incident",
        incident_id,
        serde_json::json!({
            "severity": locked.severity,
            "fromStatus": locked.status,
            "status": status,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_incident_or_404(pool, caller, incident_id).await
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flag(status: &str, rollout: i32, treatment: i32) -> FlagRow {
        FlagRow {
            id: "00000000-0000-4000-8000-000000000001".to_string(),
            flag_key: "new_dashboard".to_string(),
            name: "New dashboard".to_string(),
            description: None,
            status: status.to_string(),
            rollout_percent: rollout,
            treatment_percent: treatment,
            created_by_name: None,
            activated_at: None,
            archived_at: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn flag_key_rules_hold() {
        assert!(valid_flag_key("new_dashboard"));
        assert!(valid_flag_key("checkout.v2-beta"));
        assert!(!valid_flag_key("a"));
        assert!(!valid_flag_key("New_Dashboard"));
        assert!(!valid_flag_key("1st_flag"));
        assert!(!valid_flag_key("has space"));
        assert!(!valid_flag_key(&"a".repeat(65)));
    }

    #[test]
    fn assignment_is_deterministic_and_bounded() {
        let center = "00000000-0000-4000-8000-0000000000aa";
        let first = evaluate_assignment(center, &flag("active", 100, 100), "student-1");
        let second = evaluate_assignment(center, &flag("active", 100, 100), "student-1");
        assert!(first.enabled);
        assert_eq!(first.variant, "treatment");
        assert_eq!(first.bucket_basis_points, second.bucket_basis_points);
        assert!((0..10_000).contains(&first.bucket_basis_points));

        // Full rollout with no treatment share is
        // always control; zero rollout is always off.
        let control = evaluate_assignment(center, &flag("active", 100, 0), "student-1");
        assert!(control.enabled);
        assert_eq!(control.variant, "control");
        let off = evaluate_assignment(center, &flag("active", 0, 100), "student-1");
        assert!(!off.enabled);
        assert_eq!(off.variant, "off");

        // Only an active flag enables anyone.
        for status in ["draft", "paused", "archived"] {
            let result = evaluate_assignment(center, &flag(status, 100, 100), "student-1");
            assert!(!result.enabled, "{status} must stay off");
            assert_eq!(result.variant, "off");
        }
    }

    #[test]
    fn rollout_growth_never_disables_or_flips_variant() {
        let center = "00000000-0000-4000-8000-0000000000aa";
        for index in 0..200 {
            let subject = format!("subject-{index}");
            let small = evaluate_assignment(center, &flag("active", 10, 50), &subject);
            let large = evaluate_assignment(center, &flag("active", 90, 50), &subject);
            if small.enabled {
                assert!(large.enabled, "{subject} lost access on rollout growth");
                assert_eq!(small.variant, large.variant, "{subject} flipped variant");
            }
        }
    }

    #[test]
    fn overall_status_follows_open_severity() {
        let mut summary = SummaryRow::default();
        assert_eq!(overall_status(&summary), "operational");
        summary.incidents_open = 1;
        summary.incidents_open_minor = 1;
        assert_eq!(overall_status(&summary), "degraded");
        summary.incidents_open_critical = 1;
        assert_eq!(overall_status(&summary), "outage");
    }

    #[test]
    fn flag_and_incident_validation_rules_hold() {
        let input = |rollout: Option<i32>| FlagInput {
            flag_key: Some("new_dashboard".to_string()),
            name: "New dashboard".to_string(),
            description: None,
            rollout_percent: rollout,
            treatment_percent: None,
        };
        let cleaned = clean_flag(input(None)).expect("defaults apply");
        assert_eq!(
            (cleaned.rollout_percent, cleaned.treatment_percent),
            (0, 50)
        );
        assert!(clean_flag(input(Some(101))).is_err());
        assert!(clean_flag_key(Some("Bad Key")).is_err());
        assert!(clean_flag_key(None).is_err());

        let incident = |status: Option<&str>| IncidentInput {
            title: "Slow reports".to_string(),
            message: None,
            severity: None,
            status: status.map(str::to_string),
        };
        let cleaned = clean_incident(incident(None)).expect("defaults apply");
        assert_eq!(
            (cleaned.severity.as_str(), cleaned.status.as_str()),
            ("minor", "investigating")
        );
        assert!(clean_incident(incident(Some("resolved"))).is_err());
    }
}

/// Database-backed scenario tests. They are ignored
/// in the plain unit run and executed by the CI
/// `Integration (real PostgreSQL)` job against its
/// ephemeral database (`DATABASE_URL`), where startup
/// has already applied every migration. Each test
/// seeds its own center so tests stay parallel-safe.
#[cfg(test)]
mod integration_tests {
    use super::*;

    #[expect(
        clippy::struct_field_names,
        reason = "every fixture field is the id of the seeded row it names"
    )]
    struct Fixture {
        center_id: String,
        manager_id: String,
        coordinator_id: String,
    }

    async fn pool() -> PgPool {
        let url = std::env::var("DATABASE_URL")
            .expect("DATABASE_URL must point at the CI PostgreSQL service");
        PgPool::connect(&url).await.expect("connect test database")
    }

    async fn insert_id(pool: &PgPool, sql: &str, binds: &[&str]) -> String {
        let mut query = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_string()));
        for bind in binds {
            query = query.bind(*bind);
        }
        query.fetch_one(pool).await.expect("seed insert")
    }

    async fn seed(pool: &PgPool) -> Fixture {
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("feature-flags-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Feature Flags Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [
            ("manager", "ACADEMIC_MANAGER"),
            ("coordinator", "CLASS_COORDINATOR"),
        ] {
            let email = format!("{name}-{suffix}@example.com");
            let user_id = insert_id(
                pool,
                "INSERT INTO users \
                     (center_id, email, password_hash, full_name) \
                 VALUES ($1::uuid, $2, 'test-only', $3) \
                 RETURNING id::text",
                &[&center_id, &email, name],
            )
            .await;
            sqlx::query(
                "INSERT INTO user_roles (user_id, role_id) \
                 SELECT $1::uuid, id FROM roles WHERE code = $2",
            )
            .bind(&user_id)
            .bind(role)
            .execute(pool)
            .await
            .expect("seed role");
            user_ids.push(user_id);
        }
        Fixture {
            center_id,
            manager_id: user_ids[0].clone(),
            coordinator_id: user_ids[1].clone(),
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, role: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec![role.to_string()],
        }
    }

    fn flag_input(rollout: i32, treatment: i32) -> FlagInput {
        FlagInput {
            flag_key: Some("new_dashboard".to_string()),
            name: "New dashboard".to_string(),
            description: Some("Roll out the new dashboard".to_string()),
            rollout_percent: Some(rollout),
            treatment_percent: Some(treatment),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn flag_lifecycle_evaluation_and_incidents() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // The coordinator reads and evaluates but
        // never manages.
        let denied = create_flag(&pool, &coordinator, flag_input(100, 100))
            .await
            .expect_err("coordinator cannot create a flag");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let created = create_flag(&pool, &manager, flag_input(100, 100))
            .await
            .expect("manager creates flag");
        assert_eq!(created.status, "draft");

        // The live key is unique inside the center.
        let duplicate = create_flag(&pool, &manager, flag_input(10, 50))
            .await
            .expect_err("duplicate live key conflicts");
        assert_eq!(duplicate.code, "FEATURE_FLAG_KEY_ALREADY_EXISTS");

        // A draft flag evaluates off for everyone.
        let (_, evaluation) = evaluate_flag(&pool, &coordinator, "new_dashboard", "student-1")
            .await
            .expect("evaluate draft flag");
        assert!(!evaluation.enabled);
        assert_eq!(evaluation.variant, "off");

        let active = activate_flag(&pool, &manager, &created.id)
            .await
            .expect("activate flag");
        assert_eq!(active.status, "active");
        assert!(active.activated_at.is_some());
        let (_, evaluation) = evaluate_flag(&pool, &coordinator, "new_dashboard", "student-1")
            .await
            .expect("evaluate active flag");
        assert!(evaluation.enabled);
        assert_eq!(evaluation.variant, "treatment");

        // An active flag cannot be archived or
        // deleted before it is paused.
        let blocked_archive = archive_flag(&pool, &manager, &created.id)
            .await
            .expect_err("active flag must pause first");
        assert_eq!(blocked_archive.code, "FEATURE_FLAG_INVALID_TRANSITION");
        let blocked_delete = delete_flag(&pool, &manager, &created.id)
            .await
            .expect_err("active flag cannot be deleted");
        assert_eq!(blocked_delete.code, "FEATURE_FLAG_INVALID_TRANSITION");

        // Rollout edits keep the key and take effect
        // on the next evaluation.
        let updated = update_flag(&pool, &manager, &created.id, flag_input(0, 50))
            .await
            .expect("update rollout");
        assert_eq!(updated.flag_key, "new_dashboard");
        assert_eq!(updated.rollout_percent, 0);
        let (_, evaluation) = evaluate_flag(&pool, &manager, "new_dashboard", "student-1")
            .await
            .expect("evaluate zero rollout");
        assert!(!evaluation.enabled);

        let paused = pause_flag(&pool, &manager, &created.id)
            .await
            .expect("pause flag");
        assert_eq!(paused.status, "paused");
        let archived = archive_flag(&pool, &manager, &created.id)
            .await
            .expect("archive paused flag");
        assert_eq!(archived.status, "archived");
        let locked = update_flag(&pool, &manager, &created.id, flag_input(50, 50))
            .await
            .expect_err("archived flag is locked");
        assert_eq!(locked.code, "FEATURE_FLAG_INVALID_TRANSITION");

        // Incidents drive the overall status until
        // they resolve; resolved is final.
        let incident = create_incident(
            &pool,
            &manager,
            IncidentInput {
                title: "Reports are slow".to_string(),
                message: Some("Investigating report latency".to_string()),
                severity: Some("critical".to_string()),
                status: None,
            },
        )
        .await
        .expect("create incident");
        let summary_open = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary_open.flags_archived, 1);
        assert_eq!(summary_open.incidents_open_critical, 1);
        assert_eq!(overall_status(&summary_open), "outage");

        let monitoring = set_incident_status(&pool, &manager, &incident.id, "monitoring")
            .await
            .expect("monitor incident");
        assert_eq!(monitoring.status, "monitoring");
        let resolved = set_incident_status(&pool, &manager, &incident.id, "resolved")
            .await
            .expect("resolve incident");
        assert!(resolved.resolved_at.is_some());
        let reopened = set_incident_status(&pool, &manager, &incident.id, "investigating")
            .await
            .expect_err("resolved incident is final");
        assert_eq!(reopened.code, "STATUS_INCIDENT_INVALID_TRANSITION");
        let summary_after = summary(&pool, &manager)
            .await
            .expect("summary after resolve");
        assert_eq!(overall_status(&summary_after), "operational");
        assert_eq!(summary_after.incidents_resolved, 1);

        // Deleting the archived flag frees its key.
        delete_flag(&pool, &manager, &created.id)
            .await
            .expect("delete archived flag");
        let gone = get_flag(&pool, &manager, &created.id)
            .await
            .expect_err("deleted flag reads as missing");
        assert_eq!(gone.code, "FEATURE_FLAG_NOT_FOUND");
        let recreated = create_flag(&pool, &manager, flag_input(10, 50))
            .await
            .expect("key is free after delete");
        assert_eq!(recreated.flag_key, "new_dashboard");
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn foreign_center_is_hidden() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let created = create_flag(&pool, &manager, flag_input(100, 100))
            .await
            .expect("create flag");

        let foreign = Caller {
            user_id: other.manager_id.clone(),
            center_id: other.center_id.clone(),
            roles: vec!["ACADEMIC_MANAGER".to_string()],
        };
        let hidden = get_flag(&pool, &foreign, &created.id)
            .await
            .expect_err("foreign flag must read as missing");
        assert_eq!(hidden.code, "FEATURE_FLAG_NOT_FOUND");
        let hidden_eval = evaluate_flag(&pool, &foreign, "new_dashboard", "student-1")
            .await
            .expect_err("foreign flag key must read as missing");
        assert_eq!(hidden_eval.code, "FEATURE_FLAG_NOT_FOUND");

        // The same key in another center is its own
        // flag, not a conflict.
        let own = create_flag(&pool, &foreign, flag_input(100, 100))
            .await
            .expect("same key in another center");
        assert_ne!(own.id, created.id);
    }
}
