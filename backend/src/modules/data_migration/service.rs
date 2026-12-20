//! Service layer for data migration and
//! reconciliation (phase 2, feature 85): batch
//! validation, the lifecycle transitions, the sign-off
//! gate over reconciliation lines, and the transactions
//! that keep batch, minute and audit rows together.
//! Handlers authenticate and check the permission; this
//! layer re-checks the matrix role from the caller's
//! roles, so a custom role holding a permission alone
//! reaches nothing.
//!
//! Assumptions pending the owner's word: the dataset
//! allowlist (`students`, `teachers`, `classes`,
//! `enrollments`, `subjects`, `courses`, `invoices`,
//! `other`), the lifecycle `draft` -> `in_progress` ->
//! `parallel_run` -> `signed_off` with rollback from
//! `in_progress`/`parallel_run`/`signed_off` and cancel
//! from `draft`/`in_progress`, sign-off needs at least one
//! reconciliation line, zero unresolved discrepancies
//! and a signer different from the creator (four eyes),
//! an accepted discrepancy needs a written explanation,
//! counts are whole records (no row-level diff), and
//! minutes are immutable once recorded. This slice is
//! the ledger and gate only: it moves no data and runs
//! no rollback itself.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::data_migration::repository::{
    self, BatchFields, BatchRow, LineRow, MinuteRow, SummaryRow,
};

pub const STATUSES: [&str; 6] = [
    "draft",
    "in_progress",
    "parallel_run",
    "signed_off",
    "rolled_back",
    "cancelled",
];
pub const DATASETS: [&str; 8] = [
    "students",
    "teachers",
    "classes",
    "enrollments",
    "subjects",
    "courses",
    "invoices",
    "other",
];
pub const MINUTE_KINDS: [&str; 4] = ["parallel_run", "sign_off", "rollback", "note"];
pub const MINUTE_OUTCOMES: [&str; 3] = ["passed", "failed", "not_applicable"];

/// Largest source/target count accepted on one line;
/// far above any center register, small enough to catch
/// a pasted phone number or timestamp.
const MAX_COUNT: i64 = 100_000_000;

/// Authenticated caller with matrix roles, built by the
/// handler after the permission check.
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

fn batch_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "DATA_MIGRATION_BATCH_NOT_FOUND",
        "The requested data migration batch does not exist.",
    )
}

fn line_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "DATA_MIGRATION_LINE_NOT_FOUND",
        "The requested reconciliation line does not exist.",
    )
}

fn code_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "DATA_MIGRATION_CODE_ALREADY_EXISTS",
        "Another live data migration batch of this center already uses this code.",
    )
}

fn invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "DATA_MIGRATION_INVALID_TRANSITION",
        "The data migration batch is not in a status that allows this action.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn batch_locked(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "DATA_MIGRATION_BATCH_LOCKED",
        "The data migration batch is closed and can no longer be edited.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

// ---------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------

/// Canonical UUID text form, so a malformed id answers
/// the same not-found as a foreign one.
pub fn valid_uuid(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.chars().all(|ch| ch.is_ascii_hexdigit()))
}

/// Batch codes end up in runbooks and tickets, so keep
/// them shell/URL safe: 2-64 chars of letters, digits,
/// `-`, `_` or `.`, starting alphanumeric.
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

/// Terminal statuses freeze the batch, its lines and
/// new free minutes (a rollback minute is written by
/// the rollback transition itself).
fn is_terminal(status: &str) -> bool {
    matches!(status, "signed_off" | "rolled_back" | "cancelled")
}

/// Whether `action` may run from `status`.
fn transition_allowed(action: &str, status: &str) -> bool {
    match action {
        "start" => status == "draft",
        "parallel_run" => status == "in_progress",
        "sign_off" => matches!(status, "in_progress" | "parallel_run"),
        "rollback" => matches!(status, "in_progress" | "parallel_run" | "signed_off"),
        "cancel" => matches!(status, "draft" | "in_progress"),
        _ => false,
    }
}

/// Line state shown to managers: counts equal is
/// `matched`, a differing line is `unresolved` until
/// its discrepancy is explicitly accepted.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the accepted flag is the one boolean line fact"
)]
pub fn line_status(source_count: i64, target_count: i64, accepted: bool) -> &'static str {
    if source_count == target_count {
        "matched"
    } else if accepted {
        "accepted"
    } else {
        "unresolved"
    }
}

/// Sign-off gate over the reconciliation totals.
fn sign_off_gate(line_count: i64, unresolved: i64) -> Result<(), ApiError> {
    if line_count == 0 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "DATA_MIGRATION_NO_RECONCILIATION_LINES",
            "Record at least one source-vs-target reconciliation line before sign-off.",
        ));
    }
    if unresolved > 0 {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "DATA_MIGRATION_HAS_UNRESOLVED_DISCREPANCIES",
            "The batch still has unresolved source-vs-target discrepancies.",
        );
        error.details = Some(serde_json::json!({
            "unresolvedDiscrepancies": unresolved,
        }));
        return Err(error);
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

/// Validated batch input from the handler DTO.
pub struct BatchInput {
    pub code: String,
    pub name: String,
    pub source_system: String,
    pub planned_cutover_date: Option<String>,
    pub note: Option<String>,
}

struct CleanedBatch {
    code: String,
    name: String,
    source_system: String,
    planned_cutover_date: Option<String>,
    note: Option<String>,
}

fn clean_batch(input: BatchInput) -> Result<CleanedBatch, ApiError> {
    if !valid_code(&input.code) {
        return Err(ApiError::validation(
            "code must be 2-64 characters of letters, digits, '-', '_' or '.', starting alphanumeric.",
        ));
    }
    let planned_cutover_date = clean_optional(
        input.planned_cutover_date,
        10,
        "plannedCutoverDate is invalid.",
    )?;
    if planned_cutover_date
        .as_deref()
        .is_some_and(|date| !valid_date(date))
    {
        return Err(ApiError::validation(
            "plannedCutoverDate must be a real YYYY-MM-DD date.",
        ));
    }
    Ok(CleanedBatch {
        code: input.code.trim().to_string(),
        name: clean_required(&input.name, 200, "name must be 1-200 characters.")?,
        source_system: clean_required(
            &input.source_system,
            200,
            "sourceSystem must be 1-200 characters.",
        )?,
        planned_cutover_date,
        note: clean_optional(input.note, 2000, "note must be at most 2000 characters.")?,
    })
}

impl CleanedBatch {
    fn fields(&self) -> BatchFields<'_> {
        BatchFields {
            code: &self.code,
            name: &self.name,
            source_system: &self.source_system,
            planned_cutover_date: self.planned_cutover_date.as_deref(),
            note: self.note.as_deref(),
        }
    }
}

async fn fetch_batch_or_404(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
) -> Result<BatchRow, ApiError> {
    if !valid_uuid(batch_id) {
        return Err(batch_not_found());
    }
    repository::fetch_batch(pool, &caller.center_id, batch_id)
        .await?
        .ok_or_else(batch_not_found)
}

/// Locks the batch inside `tx` and returns its status
/// and creator, answering not-found for a foreign,
/// deleted or malformed id.
async fn lock_batch_or_404(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    batch_id: &str,
) -> Result<(String, Option<String>), ApiError> {
    if !valid_uuid(batch_id) {
        return Err(batch_not_found());
    }
    repository::lock_batch(tx, &caller.center_id, batch_id)
        .await?
        .ok_or_else(batch_not_found)
}

// ---------------------------------------------------------------------
// Batches
// ---------------------------------------------------------------------

pub async fn list_batches(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    search: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<BatchRow>, i64), ApiError> {
    require_manager(caller)?;
    let status = match status {
        None => None,
        Some(raw) if STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be draft, in_progress, parallel_run, signed_off, rolled_back or cancelled.",
            ));
        }
    };
    let search = search.map(str::trim).filter(|raw| !raw.is_empty());
    repository::list_batches(pool, &caller.center_id, status, search, limit, offset).await
}

pub async fn get_batch(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
) -> Result<BatchRow, ApiError> {
    require_manager(caller)?;
    fetch_batch_or_404(pool, caller, batch_id).await
}

pub async fn create_batch(
    pool: &PgPool,
    caller: &Caller,
    input: BatchInput,
) -> Result<BatchRow, ApiError> {
    require_manager(caller)?;
    let cleaned = clean_batch(input)?;
    let mut tx = pool.begin().await?;
    let batch_id = repository::insert_batch(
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
        "data_migration.batch_created",
        "data_migration_batch",
        &batch_id,
        serde_json::json!({ "code": cleaned.code, "status": "draft" }),
    )
    .await?;
    tx.commit().await?;
    fetch_batch_or_404(pool, caller, &batch_id).await
}

pub async fn update_batch(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
    input: BatchInput,
) -> Result<BatchRow, ApiError> {
    require_manager(caller)?;
    let cleaned = clean_batch(input)?;
    let mut tx = pool.begin().await?;
    let (status, _) = lock_batch_or_404(&mut tx, caller, batch_id).await?;
    if is_terminal(&status) {
        return Err(batch_locked(&status));
    }
    repository::update_batch_fields(
        &mut tx,
        &caller.center_id,
        batch_id,
        &caller.user_id,
        &cleaned.fields(),
    )
    .await
    .map_err(map_unique_code)?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "data_migration.batch_updated",
        "data_migration_batch",
        batch_id,
        serde_json::json!({ "code": cleaned.code, "status": status }),
    )
    .await?;
    tx.commit().await?;
    fetch_batch_or_404(pool, caller, batch_id).await
}

/// Only a draft batch may be removed; once work has
/// started the ledger keeps the batch (cancel it
/// instead).
pub async fn delete_batch(pool: &PgPool, caller: &Caller, batch_id: &str) -> Result<(), ApiError> {
    require_manager(caller)?;
    let mut tx = pool.begin().await?;
    let (status, _) = lock_batch_or_404(&mut tx, caller, batch_id).await?;
    if status != "draft" {
        return Err(invalid_transition(&status));
    }
    repository::soft_delete_batch(&mut tx, &caller.center_id, batch_id, &caller.user_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "data_migration.batch_deleted",
        "data_migration_batch",
        batch_id,
        serde_json::json!({ "status": status }),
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
    batch_id: &str,
    transition: Transition,
) -> Result<BatchRow, ApiError> {
    let mut tx = pool.begin().await?;
    let (status, created_by) = lock_batch_or_404(&mut tx, caller, batch_id).await?;
    if !transition_allowed(transition.action, &status) {
        return Err(invalid_transition(&status));
    }
    if transition.action == "sign_off" {
        // Four eyes: the manager who created the batch
        // does not sign it off alone.
        if created_by.as_deref() == Some(caller.user_id.as_str()) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "DATA_MIGRATION_SELF_SIGN_OFF",
                "The batch creator cannot sign off their own batch.",
            ));
        }
        let (line_count, unresolved) =
            repository::line_totals(&mut tx, &caller.center_id, batch_id).await?;
        sign_off_gate(line_count, unresolved)?;
    }
    repository::apply_transition(
        &mut tx,
        &caller.center_id,
        batch_id,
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
            batch_id,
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
            "start" => "data_migration.batch_started",
            "parallel_run" => "data_migration.parallel_run_started",
            "sign_off" => "data_migration.batch_signed_off",
            "rollback" => "data_migration.batch_rolled_back",
            _ => "data_migration.batch_cancelled",
        },
        "data_migration_batch",
        batch_id,
        serde_json::json!({
            "fromStatus": status,
            "status": transition.status,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_batch_or_404(pool, caller, batch_id).await
}

pub async fn start_batch(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
) -> Result<BatchRow, ApiError> {
    require_manager(caller)?;
    run_transition(
        pool,
        caller,
        batch_id,
        Transition {
            action: "start",
            status: "in_progress",
            stamp: "started",
            minute_kind: None,
            minute_title: "",
            minute_content: String::new(),
            minute_outcome: "not_applicable",
            rollback_reason: None,
        },
    )
    .await
}

/// Starts the parallel run and records its opening
/// minute in the same transaction.
pub async fn start_parallel_run(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
    note: Option<String>,
) -> Result<BatchRow, ApiError> {
    require_manager(caller)?;
    let content = clean_optional(note, 4000, "note must be at most 4000 characters.")?
        .unwrap_or_else(|| "Parallel run started.".to_string());
    run_transition(
        pool,
        caller,
        batch_id,
        Transition {
            action: "parallel_run",
            status: "parallel_run",
            stamp: "parallel_run",
            minute_kind: Some("parallel_run"),
            minute_title: "Parallel run started",
            minute_content: content,
            minute_outcome: "not_applicable",
            rollback_reason: None,
        },
    )
    .await
}

/// Signs the batch off once reconciliation is clean;
/// the sign-off minute closes the ledger.
pub async fn sign_off_batch(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
    note: Option<String>,
) -> Result<BatchRow, ApiError> {
    require_manager(caller)?;
    let content = clean_optional(note, 4000, "note must be at most 4000 characters.")?
        .unwrap_or_else(|| "Reconciliation signed off.".to_string());
    run_transition(
        pool,
        caller,
        batch_id,
        Transition {
            action: "sign_off",
            status: "signed_off",
            stamp: "signed_off",
            minute_kind: Some("sign_off"),
            minute_title: "Batch signed off",
            minute_content: content,
            minute_outcome: "passed",
            rollback_reason: None,
        },
    )
    .await
}

/// Records the rollback decision with its mandatory
/// reason as a rollback minute. Executing the rollback
/// itself stays with the operator tooling.
pub async fn rollback_batch(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
    reason: &str,
) -> Result<BatchRow, ApiError> {
    require_manager(caller)?;
    let reason = clean_required(reason, 4000, "reason must be 1-4000 characters.")?;
    run_transition(
        pool,
        caller,
        batch_id,
        Transition {
            action: "rollback",
            status: "rolled_back",
            stamp: "rolled_back",
            minute_kind: Some("rollback"),
            minute_title: "Batch rolled back",
            minute_content: reason.clone(),
            minute_outcome: "failed",
            rollback_reason: Some(reason),
        },
    )
    .await
}

pub async fn cancel_batch(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
    note: Option<String>,
) -> Result<BatchRow, ApiError> {
    require_manager(caller)?;
    let content = clean_optional(note, 4000, "note must be at most 4000 characters.")?;
    run_transition(
        pool,
        caller,
        batch_id,
        Transition {
            action: "cancel",
            status: "cancelled",
            stamp: "none",
            minute_kind: content.as_ref().map(|_| "note"),
            minute_title: "Batch cancelled",
            minute_content: content.unwrap_or_default(),
            minute_outcome: "not_applicable",
            rollback_reason: None,
        },
    )
    .await
}

// ---------------------------------------------------------------------
// Reconciliation lines
// ---------------------------------------------------------------------

pub async fn list_lines(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
) -> Result<Vec<LineRow>, ApiError> {
    require_manager(caller)?;
    fetch_batch_or_404(pool, caller, batch_id).await?;
    repository::list_lines(pool, &caller.center_id, batch_id).await
}

/// Validated reconciliation line input.
pub struct LineInput {
    pub dataset_code: String,
    pub source_count: i64,
    pub target_count: i64,
    pub accepted_discrepancy: bool,
    pub explanation: Option<String>,
}

/// Records (or replaces) the source-vs-target counts
/// of one dataset while the batch is still open.
pub async fn upsert_line(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
    input: LineInput,
) -> Result<LineRow, ApiError> {
    require_manager(caller)?;
    if !DATASETS.contains(&input.dataset_code.as_str()) {
        return Err(ApiError::validation(
            "datasetCode must be students, teachers, classes, enrollments, subjects, courses, invoices or other.",
        ));
    }
    if !(0..=MAX_COUNT).contains(&input.source_count)
        || !(0..=MAX_COUNT).contains(&input.target_count)
    {
        return Err(ApiError::validation(
            "sourceCount and targetCount must be between 0 and 100000000.",
        ));
    }
    let explanation = clean_optional(
        input.explanation,
        2000,
        "explanation must be at most 2000 characters.",
    )?;
    if input.accepted_discrepancy {
        if input.source_count == input.target_count {
            return Err(ApiError::validation(
                "acceptedDiscrepancy only applies when sourceCount and targetCount differ.",
            ));
        }
        if explanation.is_none() {
            return Err(ApiError::validation(
                "explanation is required when a discrepancy is accepted.",
            ));
        }
    }
    let mut tx = pool.begin().await?;
    let (status, _) = lock_batch_or_404(&mut tx, caller, batch_id).await?;
    if is_terminal(&status) {
        return Err(batch_locked(&status));
    }
    let line_id = repository::upsert_line(
        &mut tx,
        &caller.center_id,
        batch_id,
        &caller.user_id,
        &input.dataset_code,
        input.source_count,
        input.target_count,
        input.accepted_discrepancy,
        explanation.as_deref(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "data_migration.line_recorded",
        "data_migration_reconciliation_line",
        &line_id,
        serde_json::json!({
            "batchId": batch_id,
            "datasetCode": input.dataset_code,
            "sourceCount": input.source_count,
            "targetCount": input.target_count,
            "lineStatus": line_status(
                input.source_count,
                input.target_count,
                input.accepted_discrepancy,
            ),
        }),
    )
    .await?;
    tx.commit().await?;
    let lines = repository::list_lines(pool, &caller.center_id, batch_id).await?;
    lines
        .into_iter()
        .find(|line| line.id == line_id)
        .ok_or_else(line_not_found)
}

pub async fn delete_line(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
    line_id: &str,
) -> Result<(), ApiError> {
    require_manager(caller)?;
    if !valid_uuid(line_id) {
        return Err(line_not_found());
    }
    let mut tx = pool.begin().await?;
    let (status, _) = lock_batch_or_404(&mut tx, caller, batch_id).await?;
    if is_terminal(&status) {
        return Err(batch_locked(&status));
    }
    let removed = repository::soft_delete_line(
        &mut tx,
        &caller.center_id,
        batch_id,
        line_id,
        &caller.user_id,
    )
    .await?;
    if !removed {
        return Err(line_not_found());
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "data_migration.line_deleted",
        "data_migration_reconciliation_line",
        line_id,
        serde_json::json!({ "batchId": batch_id }),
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
    batch_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MinuteRow>, i64), ApiError> {
    require_manager(caller)?;
    fetch_batch_or_404(pool, caller, batch_id).await?;
    repository::list_minutes(pool, &caller.center_id, batch_id, limit, offset).await
}

/// Validated minute input.
pub struct MinuteInput {
    pub kind: String,
    pub title: String,
    pub content: String,
    pub outcome: Option<String>,
}

/// Records one immutable minute. Sign-off and rollback
/// minutes are written by their transitions, so the
/// free endpoint accepts parallel-run and note minutes
/// on an open batch only.
pub async fn create_minute(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
    input: MinuteInput,
) -> Result<MinuteRow, ApiError> {
    require_manager(caller)?;
    if !matches!(input.kind.as_str(), "parallel_run" | "note") {
        return Err(ApiError::validation(
            "kind must be parallel_run or note; sign-off and rollback minutes are recorded by those actions.",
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
    let (status, _) = lock_batch_or_404(&mut tx, caller, batch_id).await?;
    if is_terminal(&status) {
        return Err(batch_locked(&status));
    }
    let minute_id = repository::insert_minute(
        &mut tx,
        &caller.center_id,
        batch_id,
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
        "data_migration.minute_recorded",
        "data_migration_minute",
        &minute_id,
        serde_json::json!({
            "batchId": batch_id,
            "kind": input.kind,
            "outcome": outcome,
        }),
    )
    .await?;
    tx.commit().await?;
    let (minutes, _) = repository::list_minutes(pool, &caller.center_id, batch_id, 100, 0).await?;
    minutes
        .into_iter()
        .find(|minute| minute.id == minute_id)
        .ok_or_else(batch_not_found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_codes_stay_runbook_safe() {
        assert!(valid_code("MIG-2026-01"));
        assert!(valid_code("legacy_import.v2"));
        assert!(!valid_code("x"));
        assert!(!valid_code("-leading"));
        assert!(!valid_code("has space"));
        assert!(!valid_code("mã-01"));
    }

    #[test]
    fn cutover_dates_must_be_real() {
        assert!(valid_date("2026-12-20"));
        assert!(valid_date("2028-02-29"));
        assert!(!valid_date("2026-02-29"));
        assert!(!valid_date("2026-13-01"));
        assert!(!valid_date("20/12/2026"));
    }

    #[test]
    fn lifecycle_transitions_are_gated() {
        assert!(transition_allowed("start", "draft"));
        assert!(!transition_allowed("start", "in_progress"));
        assert!(transition_allowed("parallel_run", "in_progress"));
        assert!(!transition_allowed("parallel_run", "draft"));
        assert!(transition_allowed("sign_off", "parallel_run"));
        assert!(!transition_allowed("sign_off", "draft"));
        assert!(transition_allowed("rollback", "signed_off"));
        assert!(!transition_allowed("rollback", "draft"));
        assert!(transition_allowed("cancel", "draft"));
        assert!(!transition_allowed("cancel", "parallel_run"));
        assert!(is_terminal("signed_off"));
        assert!(is_terminal("rolled_back"));
        assert!(!is_terminal("parallel_run"));
    }

    #[test]
    fn line_status_derives_from_counts() {
        assert_eq!(line_status(120, 120, false), "matched");
        assert_eq!(line_status(120, 118, false), "unresolved");
        assert_eq!(line_status(120, 118, true), "accepted");
        assert_eq!(line_status(0, 0, false), "matched");
    }

    #[test]
    fn sign_off_gate_blocks_empty_and_unresolved() {
        let empty = sign_off_gate(0, 0).expect_err("no lines must block");
        assert_eq!(empty.code, "DATA_MIGRATION_NO_RECONCILIATION_LINES");
        let unresolved = sign_off_gate(3, 1).expect_err("unresolved must block");
        assert_eq!(
            unresolved.code,
            "DATA_MIGRATION_HAS_UNRESOLVED_DISCREPANCIES"
        );
        assert_eq!(
            unresolved.details.expect("details")["unresolvedDiscrepancies"],
            1
        );
        sign_off_gate(3, 0).expect("clean reconciliation signs off");
    }
}

/// Database-backed scenario tests. They are ignored in
/// the plain unit run and executed by the CI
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
        let slug = format!("migration-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) VALUES ('Migration Test', $1) \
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

    fn batch_input(code: &str) -> BatchInput {
        BatchInput {
            code: code.to_string(),
            name: "Legacy import".to_string(),
            source_system: "Legacy spreadsheet".to_string(),
            planned_cutover_date: Some("2027-01-15".to_string()),
            note: None,
        }
    }

    fn line(dataset: &str, source: i64, target: i64) -> LineInput {
        LineInput {
            dataset_code: dataset.to_string(),
            source_count: source,
            target_count: target,
            accepted_discrepancy: false,
            explanation: None,
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn sign_off_blocked_until_discrepancies_resolve() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let creator = caller(&fixture, &fixture.creator_id);
        let approver = caller(&fixture, &fixture.approver_id);

        let batch = create_batch(&pool, &creator, batch_input("MIG-01"))
            .await
            .expect("create batch");
        assert_eq!(batch.status, "draft");

        let duplicate = create_batch(&pool, &creator, batch_input("MIG-01"))
            .await
            .expect_err("duplicate live code must be refused");
        assert_eq!(duplicate.code, "DATA_MIGRATION_CODE_ALREADY_EXISTS");

        let early = sign_off_batch(&pool, &approver, &batch.id, None)
            .await
            .expect_err("draft cannot sign off");
        assert_eq!(early.code, "DATA_MIGRATION_INVALID_TRANSITION");

        start_batch(&pool, &creator, &batch.id)
            .await
            .expect("start batch");

        let empty = sign_off_batch(&pool, &approver, &batch.id, None)
            .await
            .expect_err("no lines must block sign-off");
        assert_eq!(empty.code, "DATA_MIGRATION_NO_RECONCILIATION_LINES");

        upsert_line(&pool, &creator, &batch.id, line("students", 120, 118))
            .await
            .expect("record students line");
        upsert_line(&pool, &creator, &batch.id, line("classes", 12, 12))
            .await
            .expect("record classes line");

        let unresolved = sign_off_batch(&pool, &approver, &batch.id, None)
            .await
            .expect_err("unresolved discrepancy must block sign-off");
        assert_eq!(
            unresolved.code,
            "DATA_MIGRATION_HAS_UNRESOLVED_DISCREPANCIES"
        );

        let self_sign = sign_off_batch(&pool, &creator, &batch.id, None)
            .await
            .expect_err("creator cannot sign off alone");
        assert_eq!(self_sign.code, "DATA_MIGRATION_SELF_SIGN_OFF");

        // Accept the gap with an explanation, then the
        // parallel run and sign-off close the batch.
        let mut accepted = line("students", 120, 118);
        accepted.accepted_discrepancy = true;
        accepted.explanation = Some("Two test accounts removed.".to_string());
        let recorded = upsert_line(&pool, &creator, &batch.id, accepted)
            .await
            .expect("accept discrepancy");
        assert!(recorded.accepted_discrepancy);

        let parallel = start_parallel_run(
            &pool,
            &creator,
            &batch.id,
            Some("Running both systems this week.".to_string()),
        )
        .await
        .expect("start parallel run");
        assert_eq!(parallel.status, "parallel_run");
        assert_eq!(parallel.unresolved_discrepancies, 0);
        assert_eq!(parallel.accepted_discrepancies, 1);

        let signed = sign_off_batch(&pool, &approver, &batch.id, None)
            .await
            .expect("sign off clean batch");
        assert_eq!(signed.status, "signed_off");
        assert!(signed.signed_off_at.is_some());

        let locked = upsert_line(&pool, &creator, &batch.id, line("courses", 5, 5))
            .await
            .expect_err("signed-off batch is locked");
        assert_eq!(locked.code, "DATA_MIGRATION_BATCH_LOCKED");

        let (minutes, total) = list_minutes(&pool, &creator, &batch.id, 20, 0)
            .await
            .expect("list minutes");
        assert_eq!(total, 2);
        assert!(minutes.iter().any(|minute| minute.kind == "parallel_run"));
        assert!(minutes.iter().any(|minute| minute.kind == "sign_off"));
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn rollback_records_minute_and_foreign_center_is_hidden() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let creator = caller(&fixture, &fixture.creator_id);
        let foreign = caller(&other, &other.creator_id);

        let batch = create_batch(&pool, &creator, batch_input("MIG-02"))
            .await
            .expect("create batch");

        let hidden = get_batch(&pool, &foreign, &batch.id)
            .await
            .expect_err("foreign batch must read as missing");
        assert_eq!(hidden.code, "DATA_MIGRATION_BATCH_NOT_FOUND");

        let teacher = Caller {
            user_id: fixture.creator_id.clone(),
            center_id: fixture.center_id.clone(),
            roles: vec!["TEACHER".to_string()],
        };
        let denied = list_batches(&pool, &teacher, None, None, 20, 0)
            .await
            .expect_err("non-manager role reaches nothing");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        start_batch(&pool, &creator, &batch.id)
            .await
            .expect("start batch");
        let rolled = rollback_batch(
            &pool,
            &creator,
            &batch.id,
            "Counts diverged during parallel run.",
        )
        .await
        .expect("rollback batch");
        assert_eq!(rolled.status, "rolled_back");
        assert_eq!(
            rolled.rollback_reason.as_deref(),
            Some("Counts diverged during parallel run.")
        );

        let (minutes, total) = list_minutes(&pool, &creator, &batch.id, 20, 0)
            .await
            .expect("list minutes");
        assert_eq!(total, 1);
        assert_eq!(minutes[0].kind, "rollback");

        let summary = summary(&pool, &creator).await.expect("summary");
        assert_eq!(summary.total, 1);
        assert_eq!(summary.rolled_back, 1);
    }
}
