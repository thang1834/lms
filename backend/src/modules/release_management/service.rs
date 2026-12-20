//! Service layer for release management and
//! rollback (phase 9, feature 87): release
//! validation, the lifecycle transitions, the
//! approval gate over gate checks and the rollback
//! plan, and the transactions that keep release,
//! minute and audit rows together. Handlers
//! authenticate and check the permission; this layer
//! re-checks the matrix role from the caller's
//! roles, so a custom role holding a permission
//! alone reaches nothing.
//!
//! Assumptions pending the owner's word: the
//! environment allowlist (`production`, `staging`,
//! `desktop`, `mobile`, `other`), the gate-check
//! allowlist (`tests`, `backup`, `migration`,
//! `security_review`, `smoke_test`, `documentation`,
//! `rollback_plan`, `other`), the lifecycle `draft`
//! -> `in_review` -> `approved` -> `released` ->
//! `rolled_back` with return `in_review` -> `draft`
//! and cancel from `draft`/`in_review`/`approved`,
//! approval needs at least one gate check, zero
//! pending/failed checks, a written rollback plan
//! and an approver different from the creator (four
//! eyes), a waived check needs a written
//! explanation, a passed check needs evidence, the
//! person who recorded the release cannot record
//! its rollback alone (four eyes), fields, checks
//! and free minutes freeze once approved, and
//! minutes are immutable once recorded. This slice
//! is the ledger and gate only: it deploys nothing
//! and runs no rollback itself.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::release_management::repository::{
    self, CheckRow, LockedRelease, MinuteRow, ReleaseFields, ReleaseRow, SummaryRow,
};

pub const STATUSES: [&str; 6] = [
    "draft",
    "in_review",
    "approved",
    "released",
    "rolled_back",
    "cancelled",
];
pub const ENVIRONMENTS: [&str; 5] = ["production", "staging", "desktop", "mobile", "other"];
pub const CHECK_CODES: [&str; 8] = [
    "tests",
    "backup",
    "migration",
    "security_review",
    "smoke_test",
    "documentation",
    "rollback_plan",
    "other",
];
pub const CHECK_STATUSES: [&str; 4] = ["pending", "passed", "failed", "waived"];
pub const MINUTE_KINDS: [&str; 5] = ["review", "approval", "release", "rollback", "note"];
pub const MINUTE_OUTCOMES: [&str; 3] = ["passed", "failed", "not_applicable"];

/// Authenticated caller with matrix roles, built by
/// the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn is_manager(&self) -> bool {
        self.roles
            .iter()
            .any(|role| role == "SUPER_ADMIN" || role == "ACADEMIC_MANAGER")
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

fn release_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "RELEASE_NOT_FOUND",
        "The requested release does not exist.",
    )
}

fn check_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "RELEASE_CHECK_NOT_FOUND",
        "The requested gate check does not exist.",
    )
}

fn code_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "RELEASE_CODE_ALREADY_EXISTS",
        "Another live release of this center already uses this code.",
    )
}

fn invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "RELEASE_INVALID_TRANSITION",
        "The release is not in a status that allows this action.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn release_locked(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "RELEASE_LOCKED",
        "The release is approved or closed and can no longer be edited.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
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

/// Release codes end up in runbooks and tickets, so
/// keep them shell/URL safe: 2-64 chars of letters,
/// digits, `-`, `_` or `.`, starting alphanumeric.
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

/// Fields, checks and free minutes may only change
/// while the release is still being prepared; once
/// approved the gate evidence freezes.
fn is_locked(status: &str) -> bool {
    !matches!(status, "draft" | "in_review")
}

/// Whether `action` may run from `status`.
fn transition_allowed(action: &str, status: &str) -> bool {
    match action {
        "submit" => status == "draft",
        "approve" | "return" => status == "in_review",
        "record_release" => status == "approved",
        "rollback" => status == "released",
        "cancel" => matches!(status, "draft" | "in_review" | "approved"),
        _ => false,
    }
}

/// Approval gate over the gate-check totals and the
/// written rollback plan.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the rollback-plan flag is the one boolean gate fact"
)]
fn approval_gate(check_count: i64, blocking: i64, has_rollback_plan: bool) -> Result<(), ApiError> {
    if check_count == 0 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "RELEASE_NO_GATE_CHECKS",
            "Record at least one pre-release gate check before approval.",
        ));
    }
    if blocking > 0 {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "RELEASE_GATE_CHECKS_BLOCKING",
            "The release still has pending or failed gate checks.",
        );
        error.details = Some(serde_json::json!({
            "blockingChecks": blocking,
        }));
        return Err(error);
    }
    if !has_rollback_plan {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "RELEASE_ROLLBACK_PLAN_REQUIRED",
            "Write the rollback plan before approval.",
        ));
    }
    Ok(())
}

fn require_manager(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_manager() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

fn map_unique_code(error: sqlx::Error) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => code_already_exists(),
        other => ApiError::from(other),
    }
}

/// Validated release input from the handler DTO.
pub struct ReleaseInput {
    pub code: String,
    pub version_label: String,
    pub title: String,
    pub environment: Option<String>,
    pub planned_release_date: Option<String>,
    pub previous_version_label: Option<String>,
    pub rollback_plan: Option<String>,
    pub note: Option<String>,
}

struct CleanedRelease {
    code: String,
    version_label: String,
    title: String,
    environment: String,
    planned_release_date: Option<String>,
    previous_version_label: Option<String>,
    rollback_plan: Option<String>,
    note: Option<String>,
}

fn clean_release(input: ReleaseInput) -> Result<CleanedRelease, ApiError> {
    if !valid_code(&input.code) {
        return Err(ApiError::validation(
            "code must be 2-64 characters of letters, digits, '-', '_' or '.', starting alphanumeric.",
        ));
    }
    let environment = input
        .environment
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or("production")
        .to_string();
    if !ENVIRONMENTS.contains(&environment.as_str()) {
        return Err(ApiError::validation(
            "environment must be production, staging, desktop, mobile or other.",
        ));
    }
    let planned_release_date = clean_optional(
        input.planned_release_date,
        10,
        "plannedReleaseDate is invalid.",
    )?;
    if planned_release_date
        .as_deref()
        .is_some_and(|date| !valid_date(date))
    {
        return Err(ApiError::validation(
            "plannedReleaseDate must be a real YYYY-MM-DD date.",
        ));
    }
    Ok(CleanedRelease {
        code: input.code.trim().to_string(),
        version_label: clean_required(
            &input.version_label,
            100,
            "versionLabel must be 1-100 characters.",
        )?,
        title: clean_required(&input.title, 200, "title must be 1-200 characters.")?,
        environment,
        planned_release_date,
        previous_version_label: clean_optional(
            input.previous_version_label,
            100,
            "previousVersionLabel must be at most 100 characters.",
        )?,
        rollback_plan: clean_optional(
            input.rollback_plan,
            4000,
            "rollbackPlan must be at most 4000 characters.",
        )?,
        note: clean_optional(input.note, 2000, "note must be at most 2000 characters.")?,
    })
}

impl CleanedRelease {
    fn fields(&self) -> ReleaseFields<'_> {
        ReleaseFields {
            code: &self.code,
            version_label: &self.version_label,
            title: &self.title,
            environment: &self.environment,
            planned_release_date: self.planned_release_date.as_deref(),
            previous_version_label: self.previous_version_label.as_deref(),
            rollback_plan: self.rollback_plan.as_deref(),
            note: self.note.as_deref(),
        }
    }
}

async fn fetch_release_or_404(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
) -> Result<ReleaseRow, ApiError> {
    if !valid_uuid(release_id) {
        return Err(release_not_found());
    }
    repository::fetch_release(pool, &caller.center_id, release_id)
        .await?
        .ok_or_else(release_not_found)
}

/// Locks the release inside `tx`, answering
/// not-found for a foreign, deleted or malformed id.
async fn lock_release_or_404(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    release_id: &str,
) -> Result<LockedRelease, ApiError> {
    if !valid_uuid(release_id) {
        return Err(release_not_found());
    }
    repository::lock_release(tx, &caller.center_id, release_id)
        .await?
        .ok_or_else(release_not_found)
}

// ---------------------------------------------------------------------
// Releases
// ---------------------------------------------------------------------

pub async fn list_releases(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    search: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ReleaseRow>, i64), ApiError> {
    require_manager(caller)?;
    let status = match status {
        None => None,
        Some(raw) if STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be draft, in_review, approved, released, rolled_back or cancelled.",
            ));
        }
    };
    let search = search.map(str::trim).filter(|raw| !raw.is_empty());
    repository::list_releases(pool, &caller.center_id, status, search, limit, offset).await
}

pub async fn get_release(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
) -> Result<ReleaseRow, ApiError> {
    require_manager(caller)?;
    fetch_release_or_404(pool, caller, release_id).await
}

pub async fn create_release(
    pool: &PgPool,
    caller: &Caller,
    input: ReleaseInput,
) -> Result<ReleaseRow, ApiError> {
    require_manager(caller)?;
    let cleaned = clean_release(input)?;
    let mut tx = pool.begin().await?;
    let release_id = repository::insert_release(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &cleaned.fields(),
    )
    .await
    .map_err(map_unique_code)?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "release.record_created",
        "release_record",
        &release_id,
        serde_json::json!({
            "code": cleaned.code,
            "environment": cleaned.environment,
            "status": "draft",
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_release_or_404(pool, caller, &release_id).await
}

pub async fn update_release(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
    input: ReleaseInput,
) -> Result<ReleaseRow, ApiError> {
    require_manager(caller)?;
    let cleaned = clean_release(input)?;
    let mut tx = pool.begin().await?;
    let locked = lock_release_or_404(&mut tx, caller, release_id).await?;
    if is_locked(&locked.status) {
        return Err(release_locked(&locked.status));
    }
    repository::update_release_fields(
        &mut tx,
        &caller.center_id,
        release_id,
        &caller.user_id,
        &cleaned.fields(),
    )
    .await
    .map_err(map_unique_code)?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "release.record_updated",
        "release_record",
        release_id,
        serde_json::json!({
            "code": cleaned.code,
            "environment": cleaned.environment,
            "status": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_release_or_404(pool, caller, release_id).await
}

/// Only a draft release may be removed; once it is
/// in review the ledger keeps it (cancel instead).
pub async fn delete_release(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
) -> Result<(), ApiError> {
    require_manager(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_release_or_404(&mut tx, caller, release_id).await?;
    if locked.status != "draft" {
        return Err(invalid_transition(&locked.status));
    }
    repository::soft_delete_release(&mut tx, &caller.center_id, release_id, &caller.user_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "release.record_deleted",
        "release_record",
        release_id,
        serde_json::json!({ "status": locked.status }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_manager(caller)?;
    repository::summary(pool, &caller.center_id).await
}

// ---------------------------------------------------------------------
// Lifecycle transitions
// ---------------------------------------------------------------------

/// One lifecycle action plus the minute it records.
struct Transition {
    action: &'static str,
    status: &'static str,
    stamp: &'static str,
    minute_kind: Option<&'static str>,
    minute_title: &'static str,
    minute_content: String,
    minute_outcome: &'static str,
    rollback_reason: Option<String>,
}

async fn run_transition(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
    transition: Transition,
) -> Result<ReleaseRow, ApiError> {
    let mut tx = pool.begin().await?;
    let locked = lock_release_or_404(&mut tx, caller, release_id).await?;
    if !transition_allowed(transition.action, &locked.status) {
        return Err(invalid_transition(&locked.status));
    }
    if transition.action == "approve" {
        // Four eyes: the manager who created the
        // release does not approve it alone.
        if locked.created_by.as_deref() == Some(caller.user_id.as_str()) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "RELEASE_SELF_APPROVAL",
                "The release creator cannot approve their own release.",
            ));
        }
        let (check_count, blocking) =
            repository::check_totals(&mut tx, &caller.center_id, release_id).await?;
        approval_gate(check_count, blocking, locked.has_rollback_plan)?;
    }
    if transition.action == "rollback"
        && locked.released_by.as_deref() == Some(caller.user_id.as_str())
    {
        // Four eyes: whoever recorded the release
        // does not record its rollback alone.
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "RELEASE_SELF_ROLLBACK",
            "The person who recorded the release cannot record its rollback alone.",
        ));
    }
    repository::apply_transition(
        &mut tx,
        &caller.center_id,
        release_id,
        &caller.user_id,
        transition.status,
        transition.stamp,
        transition.rollback_reason.as_deref(),
    )
    .await?;
    if let Some(kind) = transition.minute_kind {
        repository::insert_minute(
            &mut tx,
            &caller.center_id,
            release_id,
            &caller.user_id,
            kind,
            transition.minute_title,
            &transition.minute_content,
            transition.minute_outcome,
        )
        .await?;
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        match transition.action {
            "submit" => "release.submitted",
            "approve" => "release.approved",
            "return" => "release.returned",
            "record_release" => "release.recorded",
            "rollback" => "release.rolled_back",
            _ => "release.cancelled",
        },
        "release_record",
        release_id,
        serde_json::json!({
            "fromStatus": locked.status,
            "status": transition.status,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_release_or_404(pool, caller, release_id).await
}

/// Submits a draft for review and records the
/// opening review minute in the same transaction.
pub async fn submit_release(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
    note: Option<String>,
) -> Result<ReleaseRow, ApiError> {
    require_manager(caller)?;
    let content = clean_optional(note, 4000, "note must be at most 4000 characters.")?
        .unwrap_or_else(|| "Release submitted for review.".to_string());
    run_transition(
        pool,
        caller,
        release_id,
        Transition {
            action: "submit",
            status: "in_review",
            stamp: "submitted",
            minute_kind: Some("review"),
            minute_title: "Release submitted for review",
            minute_content: content,
            minute_outcome: "not_applicable",
            rollback_reason: None,
        },
    )
    .await
}

/// Approves a release once the gate is green; the
/// approval minute closes the review.
pub async fn approve_release(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
    note: Option<String>,
) -> Result<ReleaseRow, ApiError> {
    require_manager(caller)?;
    let content = clean_optional(note, 4000, "note must be at most 4000 characters.")?
        .unwrap_or_else(|| "Release approved.".to_string());
    run_transition(
        pool,
        caller,
        release_id,
        Transition {
            action: "approve",
            status: "approved",
            stamp: "approved",
            minute_kind: Some("approval"),
            minute_title: "Release approved",
            minute_content: content,
            minute_outcome: "passed",
            rollback_reason: None,
        },
    )
    .await
}

/// Returns a release under review to draft for
/// changes, keeping the review minute.
pub async fn return_release(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
    note: Option<String>,
) -> Result<ReleaseRow, ApiError> {
    require_manager(caller)?;
    let content = clean_optional(note, 4000, "note must be at most 4000 characters.")?
        .unwrap_or_else(|| "Release returned for changes.".to_string());
    run_transition(
        pool,
        caller,
        release_id,
        Transition {
            action: "return",
            status: "draft",
            stamp: "returned",
            minute_kind: Some("review"),
            minute_title: "Release returned for changes",
            minute_content: content,
            minute_outcome: "failed",
            rollback_reason: None,
        },
    )
    .await
}

/// Records that an approved release went out. The
/// deploy itself stays with operator tooling; this
/// only writes the release minute and status.
pub async fn record_release(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
    note: Option<String>,
) -> Result<ReleaseRow, ApiError> {
    require_manager(caller)?;
    let content = clean_optional(note, 4000, "note must be at most 4000 characters.")?
        .unwrap_or_else(|| "Release recorded.".to_string());
    run_transition(
        pool,
        caller,
        release_id,
        Transition {
            action: "record_release",
            status: "released",
            stamp: "released",
            minute_kind: Some("release"),
            minute_title: "Release recorded",
            minute_content: content,
            minute_outcome: "passed",
            rollback_reason: None,
        },
    )
    .await
}

/// Records the rollback decision with its mandatory
/// reason as a rollback minute. Executing the
/// rollback itself stays with operator tooling.
pub async fn rollback_release(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
    reason: &str,
) -> Result<ReleaseRow, ApiError> {
    require_manager(caller)?;
    let reason = clean_required(reason, 4000, "reason must be 1-4000 characters.")?;
    run_transition(
        pool,
        caller,
        release_id,
        Transition {
            action: "rollback",
            status: "rolled_back",
            stamp: "rolled_back",
            minute_kind: Some("rollback"),
            minute_title: "Release rolled back",
            minute_content: reason.clone(),
            minute_outcome: "failed",
            rollback_reason: Some(reason),
        },
    )
    .await
}

pub async fn cancel_release(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
    note: Option<String>,
) -> Result<ReleaseRow, ApiError> {
    require_manager(caller)?;
    let content = clean_optional(note, 4000, "note must be at most 4000 characters.")?;
    run_transition(
        pool,
        caller,
        release_id,
        Transition {
            action: "cancel",
            status: "cancelled",
            stamp: "none",
            minute_kind: content.as_ref().map(|_| "note"),
            minute_title: "Release cancelled",
            minute_content: content.unwrap_or_default(),
            minute_outcome: "not_applicable",
            rollback_reason: None,
        },
    )
    .await
}

// ---------------------------------------------------------------------
// Gate checks
// ---------------------------------------------------------------------

pub async fn list_checks(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
) -> Result<Vec<CheckRow>, ApiError> {
    require_manager(caller)?;
    fetch_release_or_404(pool, caller, release_id).await?;
    repository::list_checks(pool, &caller.center_id, release_id).await
}

/// Validated gate-check input.
pub struct CheckInput {
    pub check_code: String,
    pub status: String,
    pub evidence_note: Option<String>,
    pub explanation: Option<String>,
}

/// Records (or replaces) one gate check while the
/// release is still being prepared.
pub async fn upsert_check(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
    input: CheckInput,
) -> Result<CheckRow, ApiError> {
    require_manager(caller)?;
    if !CHECK_CODES.contains(&input.check_code.as_str()) {
        return Err(ApiError::validation(
            "checkCode must be tests, backup, migration, security_review, smoke_test, documentation, rollback_plan or other.",
        ));
    }
    if !CHECK_STATUSES.contains(&input.status.as_str()) {
        return Err(ApiError::validation(
            "status must be pending, passed, failed or waived.",
        ));
    }
    let evidence_note = clean_optional(
        input.evidence_note,
        2000,
        "evidenceNote must be at most 2000 characters.",
    )?;
    let explanation = clean_optional(
        input.explanation,
        2000,
        "explanation must be at most 2000 characters.",
    )?;
    if input.status == "passed" && evidence_note.is_none() {
        return Err(ApiError::validation(
            "evidenceNote is required when a gate check passes.",
        ));
    }
    if input.status == "waived" && explanation.is_none() {
        return Err(ApiError::validation(
            "explanation is required when a gate check is waived.",
        ));
    }
    let mut tx = pool.begin().await?;
    let locked = lock_release_or_404(&mut tx, caller, release_id).await?;
    if is_locked(&locked.status) {
        return Err(release_locked(&locked.status));
    }
    let check_id = repository::upsert_check(
        &mut tx,
        &caller.center_id,
        release_id,
        &caller.user_id,
        &input.check_code,
        &input.status,
        evidence_note.as_deref(),
        explanation.as_deref(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "release.gate_check_recorded",
        "release_gate_check",
        &check_id,
        serde_json::json!({
            "releaseId": release_id,
            "checkCode": input.check_code,
            "checkStatus": input.status,
        }),
    )
    .await?;
    tx.commit().await?;
    let checks = repository::list_checks(pool, &caller.center_id, release_id).await?;
    checks
        .into_iter()
        .find(|check| check.id == check_id)
        .ok_or_else(check_not_found)
}

pub async fn delete_check(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
    check_id: &str,
) -> Result<(), ApiError> {
    require_manager(caller)?;
    if !valid_uuid(check_id) {
        return Err(check_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = lock_release_or_404(&mut tx, caller, release_id).await?;
    if is_locked(&locked.status) {
        return Err(release_locked(&locked.status));
    }
    let removed = repository::soft_delete_check(
        &mut tx,
        &caller.center_id,
        release_id,
        check_id,
        &caller.user_id,
    )
    .await?;
    if !removed {
        return Err(check_not_found());
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "release.gate_check_deleted",
        "release_gate_check",
        check_id,
        serde_json::json!({ "releaseId": release_id }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Minutes
// ---------------------------------------------------------------------

pub async fn list_minutes(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MinuteRow>, i64), ApiError> {
    require_manager(caller)?;
    fetch_release_or_404(pool, caller, release_id).await?;
    repository::list_minutes(pool, &caller.center_id, release_id, limit, offset).await
}

/// Validated minute input.
pub struct MinuteInput {
    pub kind: String,
    pub title: String,
    pub content: String,
    pub outcome: Option<String>,
}

/// Records one immutable minute. Approval, release
/// and rollback minutes are written by their
/// transitions, so the free endpoint accepts review
/// and note minutes on an open release only.
pub async fn create_minute(
    pool: &PgPool,
    caller: &Caller,
    release_id: &str,
    input: MinuteInput,
) -> Result<MinuteRow, ApiError> {
    require_manager(caller)?;
    if !matches!(input.kind.as_str(), "review" | "note") {
        return Err(ApiError::validation(
            "kind must be review or note; approval, release and rollback minutes are recorded by those actions.",
        ));
    }
    let outcome = input
        .outcome
        .unwrap_or_else(|| "not_applicable".to_string());
    if !MINUTE_OUTCOMES.contains(&outcome.as_str()) {
        return Err(ApiError::validation(
            "outcome must be passed, failed or not_applicable.",
        ));
    }
    let title = clean_required(&input.title, 200, "title must be 1-200 characters.")?;
    let content = clean_required(&input.content, 8000, "content must be 1-8000 characters.")?;
    let mut tx = pool.begin().await?;
    let locked = lock_release_or_404(&mut tx, caller, release_id).await?;
    if is_locked(&locked.status) {
        return Err(release_locked(&locked.status));
    }
    let minute_id = repository::insert_minute(
        &mut tx,
        &caller.center_id,
        release_id,
        &caller.user_id,
        &input.kind,
        &title,
        &content,
        &outcome,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "release.minute_recorded",
        "release_minute",
        &minute_id,
        serde_json::json!({
            "releaseId": release_id,
            "kind": input.kind,
            "outcome": outcome,
        }),
    )
    .await?;
    tx.commit().await?;
    let (minutes, _) =
        repository::list_minutes(pool, &caller.center_id, release_id, 100, 0).await?;
    minutes
        .into_iter()
        .find(|minute| minute.id == minute_id)
        .ok_or_else(release_not_found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_codes_stay_runbook_safe() {
        assert!(valid_code("REL-2026-01"));
        assert!(valid_code("web_v1.2.3"));
        assert!(!valid_code("x"));
        assert!(!valid_code("-leading"));
        assert!(!valid_code("has space"));
        assert!(!valid_code("mã-01"));
    }

    #[test]
    fn planned_dates_must_be_real() {
        assert!(valid_date("2026-12-20"));
        assert!(valid_date("2028-02-29"));
        assert!(!valid_date("2026-02-29"));
        assert!(!valid_date("2026-13-01"));
        assert!(!valid_date("20/12/2026"));
    }

    #[test]
    fn lifecycle_transitions_are_gated() {
        assert!(transition_allowed("submit", "draft"));
        assert!(!transition_allowed("submit", "in_review"));
        assert!(transition_allowed("approve", "in_review"));
        assert!(!transition_allowed("approve", "draft"));
        assert!(transition_allowed("return", "in_review"));
        assert!(transition_allowed("record_release", "approved"));
        assert!(!transition_allowed("record_release", "in_review"));
        assert!(transition_allowed("rollback", "released"));
        assert!(!transition_allowed("rollback", "approved"));
        assert!(transition_allowed("cancel", "approved"));
        assert!(!transition_allowed("cancel", "released"));
        assert!(is_locked("approved"));
        assert!(is_locked("released"));
        assert!(!is_locked("in_review"));
        assert!(!is_locked("draft"));
    }

    #[test]
    fn approval_gate_blocks_empty_blocking_and_missing_plan() {
        let empty = approval_gate(0, 0, true).expect_err("no checks must block");
        assert_eq!(empty.code, "RELEASE_NO_GATE_CHECKS");
        let blocking = approval_gate(3, 1, true).expect_err("blocking check must block");
        assert_eq!(blocking.code, "RELEASE_GATE_CHECKS_BLOCKING");
        assert_eq!(blocking.details.expect("details")["blockingChecks"], 1);
        let no_plan = approval_gate(3, 0, false).expect_err("missing plan must block");
        assert_eq!(no_plan.code, "RELEASE_ROLLBACK_PLAN_REQUIRED");
        approval_gate(3, 0, true).expect("green gate with plan approves");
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
        creator_id: String,
        approver_id: String,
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
        let slug = format!("release-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) VALUES ('Release Test', $1) \
             RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for name in ["creator", "approver"] {
            let email = format!("{name}-{suffix}@example.com");
            user_ids.push(
                insert_id(
                    pool,
                    "INSERT INTO users (center_id, email, password_hash, full_name) \
                     VALUES ($1::uuid, $2, 'test-only', $3) RETURNING id::text",
                    &[&center_id, &email, name],
                )
                .await,
            );
        }
        Fixture {
            center_id,
            creator_id: user_ids[0].clone(),
            approver_id: user_ids[1].clone(),
        }
    }

    fn caller(fixture: &Fixture, user_id: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec!["SUPER_ADMIN".to_string()],
        }
    }

    fn release_input(code: &str) -> ReleaseInput {
        ReleaseInput {
            code: code.to_string(),
            version_label: "v1.2.3".to_string(),
            title: "December release".to_string(),
            environment: Some("production".to_string()),
            planned_release_date: Some("2027-01-15".to_string()),
            previous_version_label: Some("v1.2.2".to_string()),
            rollback_plan: Some("Redeploy v1.2.2 and restore the pre-release backup.".to_string()),
            note: None,
        }
    }

    fn check(code: &str, status: &str) -> CheckInput {
        CheckInput {
            check_code: code.to_string(),
            status: status.to_string(),
            evidence_note: (status == "passed").then(|| "CI run green.".to_string()),
            explanation: (status == "waived").then(|| "Not applicable this release.".to_string()),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn approval_blocked_until_gate_is_green() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let creator = caller(&fixture, &fixture.creator_id);
        let approver = caller(&fixture, &fixture.approver_id);

        let release = create_release(&pool, &creator, release_input("REL-01"))
            .await
            .expect("create release");
        assert_eq!(release.status, "draft");

        let duplicate = create_release(&pool, &creator, release_input("REL-01"))
            .await
            .expect_err("duplicate live code must be refused");
        assert_eq!(duplicate.code, "RELEASE_CODE_ALREADY_EXISTS");

        let early = approve_release(&pool, &approver, &release.id, None)
            .await
            .expect_err("draft cannot be approved");
        assert_eq!(early.code, "RELEASE_INVALID_TRANSITION");

        submit_release(&pool, &creator, &release.id, None)
            .await
            .expect("submit release");

        let empty = approve_release(&pool, &approver, &release.id, None)
            .await
            .expect_err("no gate checks must block approval");
        assert_eq!(empty.code, "RELEASE_NO_GATE_CHECKS");

        upsert_check(&pool, &creator, &release.id, check("tests", "failed"))
            .await
            .expect("record failed tests check");
        upsert_check(&pool, &creator, &release.id, check("backup", "passed"))
            .await
            .expect("record passed backup check");

        let blocking = approve_release(&pool, &approver, &release.id, None)
            .await
            .expect_err("failed check must block approval");
        assert_eq!(blocking.code, "RELEASE_GATE_CHECKS_BLOCKING");

        let self_approve = approve_release(&pool, &creator, &release.id, None)
            .await
            .expect_err("creator cannot approve alone");
        assert_eq!(self_approve.code, "RELEASE_SELF_APPROVAL");

        // Fix the failing check, waive documentation
        // with an explanation, then approval closes
        // the review and freezes the evidence.
        upsert_check(&pool, &creator, &release.id, check("tests", "passed"))
            .await
            .expect("fix tests check");
        let waived = upsert_check(
            &pool,
            &creator,
            &release.id,
            check("documentation", "waived"),
        )
        .await
        .expect("waive documentation check");
        assert_eq!(waived.status, "waived");

        let after_approval = approve_release(&pool, &approver, &release.id, None)
            .await
            .expect("approve green release");
        assert_eq!(after_approval.status, "approved");
        assert!(after_approval.approved_at.is_some());
        assert_eq!(after_approval.blocking_checks, 0);
        assert_eq!(after_approval.waived_checks, 1);

        let locked = upsert_check(&pool, &creator, &release.id, check("smoke_test", "passed"))
            .await
            .expect_err("approved release evidence is locked");
        assert_eq!(locked.code, "RELEASE_LOCKED");

        let released = record_release(&pool, &approver, &release.id, None)
            .await
            .expect("record release");
        assert_eq!(released.status, "released");
        assert!(released.released_at.is_some());

        let self_rollback = rollback_release(&pool, &approver, &release.id, "Bad build.")
            .await
            .expect_err("releaser cannot record rollback alone");
        assert_eq!(self_rollback.code, "RELEASE_SELF_ROLLBACK");

        let rolled = rollback_release(
            &pool,
            &creator,
            &release.id,
            "Smoke test failed after release.",
        )
        .await
        .expect("record rollback");
        assert_eq!(rolled.status, "rolled_back");
        assert_eq!(
            rolled.rollback_reason.as_deref(),
            Some("Smoke test failed after release.")
        );

        let (minutes, total) = list_minutes(&pool, &creator, &release.id, 20, 0)
            .await
            .expect("list minutes");
        assert_eq!(total, 4);
        for kind in ["review", "approval", "release", "rollback"] {
            assert!(
                minutes.iter().any(|minute| minute.kind == kind),
                "missing {kind} minute"
            );
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn rollback_plan_required_and_foreign_center_is_hidden() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let creator = caller(&fixture, &fixture.creator_id);
        let approver = caller(&fixture, &fixture.approver_id);
        let foreign = caller(&other, &other.creator_id);

        let mut input = release_input("REL-02");
        input.rollback_plan = None;
        let release = create_release(&pool, &creator, input)
            .await
            .expect("create release without plan");

        let hidden = get_release(&pool, &foreign, &release.id)
            .await
            .expect_err("foreign release must read as missing");
        assert_eq!(hidden.code, "RELEASE_NOT_FOUND");

        let teacher = Caller {
            user_id: fixture.creator_id.clone(),
            center_id: fixture.center_id.clone(),
            roles: vec!["TEACHER".to_string()],
        };
        let denied = list_releases(&pool, &teacher, None, None, 20, 0)
            .await
            .expect_err("non-manager role reaches nothing");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        submit_release(&pool, &creator, &release.id, None)
            .await
            .expect("submit release");
        upsert_check(&pool, &creator, &release.id, check("tests", "passed"))
            .await
            .expect("record passed check");

        let no_plan = approve_release(&pool, &approver, &release.id, None)
            .await
            .expect_err("missing rollback plan must block approval");
        assert_eq!(no_plan.code, "RELEASE_ROLLBACK_PLAN_REQUIRED");

        let returned = return_release(
            &pool,
            &approver,
            &release.id,
            Some("Write the rollback plan first.".to_string()),
        )
        .await
        .expect("return release");
        assert_eq!(returned.status, "draft");

        let summary = summary(&pool, &creator).await.expect("summary");
        assert_eq!(summary.total, 1);
        assert_eq!(summary.draft, 1);
        assert_eq!(summary.blocking_checks, 0);
    }
}
