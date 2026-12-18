//! HTTP handlers for the backup & DR status registry
//! (phase 9, issue #13, FR-BACKUP-01/02, TC-BACKUP-01/02).
//!
//! Boundary: registry only. Nothing here executes
//! `pg_dump`, encrypts a dump, uploads to cloud storage or
//! restores a database; the destination, schedule and
//! credentials of the real backup job are owner
//! infrastructure decisions that have not been made. The
//! external job (or an operator) records each run/drill
//! through these endpoints, and `GET .../backup-status`
//! evaluates the recorded evidence against the FR-BACKUP-02
//! objectives: RPO at most 24 hours, RTO at most 2 hours,
//! daily backups kept 30 days and monthly backups kept
//! 12 months. A healthy status means the recorded evidence
//! is fresh, never that this application took a backup.
//!
//! RBAC: backup metadata covers the whole database (every
//! tenant), so it is platform operations, not tenant data.
//! `backup:read`/`backup:record` are granted only to the
//! system `PLATFORM_ADMIN` role (migration 0066) and every
//! handler passes `rbac::require_platform_permission`, the
//! same gate as service plans: a center admin, a tenant
//! role, or a custom role holding the permission alone
//! reaches nothing. `storageLabel` is a human label only;
//! URL-shaped values are rejected so credentials or signed
//! URLs can never be parked in the registry.

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac;

/// RPO objective of FR-BACKUP-02: the newest successful
/// backup may be at most 24 hours old.
const RPO_HOURS: i64 = 24;
/// RTO objective of FR-BACKUP-02: a restore drill may take
/// at most 2 hours end to end.
const RTO_MINUTES: i64 = 120;
/// Expected restore-drill cadence. FR-BACKUP-02 requires
/// periodic DR testing without naming the period; quarterly
/// is the documented assumption awaiting the owner's word.
const DRILL_INTERVAL_DAYS: i64 = 92;
/// Retention policy of FR-BACKUP-02, reported (not enforced:
/// pruning stored dumps belongs to the external job).
const DAILY_RETENTION_DAYS: i64 = 30;
const MONTHLY_RETENTION_MONTHS: i64 = 12;
/// Clock-skew allowance for recorded timestamps: a job whose
/// clock runs slightly ahead of the server must not be
/// rejected, but a finish time in the real future is a
/// recording error.
const MAX_CLOCK_SKEW_SECONDS: i64 = 300;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListBackupRunsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// Record one finished backup run of the external job.
/// Timestamps are RFC 3339 with an offset (for example
/// `2026-12-18T02:00:00+07:00`); `finishedAt` must not
/// precede `startedAt` or lie in the future beyond a small
/// clock skew. A `succeeded` run must carry `sizeBytes`
/// (> 0), the 64-hex `sha256Checksum`, `schemaVersion` and
/// the label-only `storageLabel`, and no `errorSummary`; a
/// `failed` run must carry `errorSummary`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordBackupRunRequest {
    /// `succeeded` or `failed`.
    pub status: String,
    pub started_at: String,
    pub finished_at: String,
    pub size_bytes: Option<i64>,
    pub sha256_checksum: Option<String>,
    pub schema_version: Option<String>,
    /// Human label of the destination (for example
    /// `s3-backups-prod`); never a URL or credential.
    pub storage_label: Option<String>,
    pub error_summary: Option<String>,
}

/// One recorded backup run.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BackupRun {
    pub id: String,
    /// `succeeded` or `failed`.
    pub status: String,
    pub started_at: String,
    pub finished_at: String,
    pub duration_seconds: i64,
    pub size_bytes: Option<i64>,
    pub sha256_checksum: Option<String>,
    pub schema_version: Option<String>,
    pub storage_label: Option<String>,
    pub error_summary: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Record one restore drill against a recorded backup run.
/// A `succeeded` drill requires every TC-BACKUP-02 check
/// (`loginOk`, `coreTableCountsOk`, `attachmentOpenOk`) to
/// be true; a failed check is recorded as a `failed` drill.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordRestoreDrillRequest {
    pub backup_run_id: String,
    /// `succeeded` or `failed`.
    pub status: String,
    pub started_at: String,
    pub finished_at: String,
    pub login_ok: bool,
    pub core_table_counts_ok: bool,
    pub attachment_open_ok: bool,
    pub notes: Option<String>,
}

/// One recorded restore drill.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RestoreDrill {
    pub id: String,
    pub backup_run_id: String,
    /// `succeeded` or `failed`.
    pub status: String,
    pub started_at: String,
    pub finished_at: String,
    pub duration_seconds: i64,
    pub login_ok: bool,
    pub core_table_counts_ok: bool,
    pub attachment_open_ok: bool,
    pub notes: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One reason behind the overall backup status.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BackupStatusReason {
    /// Stable machine-readable code: `NO_SUCCESSFUL_BACKUP`,
    /// `BACKUP_STALE`, `LATEST_BACKUP_FAILED`,
    /// `NO_RESTORE_DRILL`, `RESTORE_DRILL_OVERDUE`,
    /// `LATEST_RESTORE_DRILL_FAILED` or `RTO_EXCEEDED`.
    pub code: String,
    /// `critical` or `warning`.
    pub severity: String,
}

/// Retention evidence against the FR-BACKUP-02 policy.
/// Counts are reported, not enforced: pruning stored dumps
/// belongs to the external backup job, and a young registry
/// legitimately holds fewer than the full window.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BackupRetention {
    /// Successful backups finished in the last 30 days.
    pub successful_last_30_days: i64,
    /// Distinct calendar months of the last 12 months
    /// (current month included) holding a successful backup.
    pub monthly_coverage_last_12_months: i64,
    pub daily_retention_days: i64,
    pub monthly_retention_months: i64,
}

/// Computed backup & DR status over the recorded evidence.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BackupStatus {
    /// `healthy`, `warning` or `critical`: the worst
    /// severity among `reasons`, healthy when empty.
    pub status: String,
    pub reasons: Vec<BackupStatusReason>,
    pub generated_at: String,
    pub rpo_hours: i64,
    pub rto_minutes: i64,
    /// Assumed quarterly drill cadence (FR-BACKUP-02 says
    /// periodic without naming the period).
    pub drill_interval_days: i64,
    pub latest_run: Option<BackupRun>,
    pub latest_successful_backup: Option<BackupRun>,
    /// Age of the newest successful backup in hours times
    /// 100 (1250 = 12.5 hours); null when none exists.
    pub latest_backup_age_hours_x100: Option<i64>,
    pub latest_successful_drill: Option<RestoreDrill>,
    /// Measured duration of the newest successful drill in
    /// minutes times 100; null when none exists.
    pub latest_drill_duration_minutes_x100: Option<i64>,
    /// Whole days since the newest successful drill
    /// finished; null when none exists.
    pub days_since_latest_successful_drill: Option<i64>,
    pub retention: BackupRetention,
}

// ---------------------------------------------------------------------
// Validation (pure, unit-tested without a database)
// ---------------------------------------------------------------------

/// Days from civil date (Howard Hinnant's algorithm), so
/// RFC 3339 timestamps convert to epoch seconds without a
/// date/time dependency, matching the rest of the backend.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day = i64::from(day);
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Parses a strict RFC 3339 timestamp
/// (`YYYY-MM-DDTHH:MM:SS[.fraction](Z|±HH:MM)`) to epoch
/// seconds; anything else is `None`. A bare local time
/// without offset is rejected: backup evidence must name
/// its timezone.
fn parse_rfc3339_epoch(raw: &str) -> Option<i64> {
    let bytes = raw.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    let digits = |start: usize, len: usize| -> Option<i64> {
        let slice = raw.get(start..start + len)?;
        if slice.bytes().all(|byte| byte.is_ascii_digit()) {
            slice.parse().ok()
        } else {
            None
        }
    };
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b'T' && bytes[10] != b't') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let year = digits(0, 4)?;
    let month = u32::try_from(digits(5, 2)?).ok()?;
    let day = u32::try_from(digits(8, 2)?).ok()?;
    let hour = digits(11, 2)?;
    let minute = digits(14, 2)?;
    let second = digits(17, 2)?;
    if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap_year(year) => 29,
        _ => 28,
    };
    if day == 0 || day > days_in_month {
        return None;
    }
    // Optional fractional seconds, then the offset.
    let mut rest = &raw[19..];
    if let Some(fraction) = rest.strip_prefix('.') {
        let digit_count = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if digit_count == 0 {
            return None;
        }
        rest = &fraction[digit_count..];
    }
    let offset_seconds = if rest == "Z" || rest == "z" {
        0
    } else {
        let sign = match rest.as_bytes().first() {
            Some(b'+') => 1,
            Some(b'-') => -1,
            _ => return None,
        };
        if rest.len() != 6 || rest.as_bytes()[3] != b':' {
            return None;
        }
        let offset_hour: i64 = rest.get(1..3)?.parse().ok()?;
        let offset_minute: i64 = rest.get(4..6)?.parse().ok()?;
        if offset_hour > 23 || offset_minute > 59 {
            return None;
        }
        sign * (offset_hour * 3600 + offset_minute * 60)
    };
    Some(
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second
            - offset_seconds,
    )
}

fn now_epoch_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
        })
}

/// Validates a started/finished pair against each other and
/// the server clock; returns both epoch seconds.
fn validate_time_range(
    started_at: &str,
    finished_at: &str,
    now_epoch: i64,
) -> Result<(i64, i64), ApiError> {
    let started = parse_rfc3339_epoch(started_at.trim()).ok_or_else(|| {
        ApiError::validation("startedAt must be an RFC 3339 timestamp with offset.")
    })?;
    let finished = parse_rfc3339_epoch(finished_at.trim()).ok_or_else(|| {
        ApiError::validation("finishedAt must be an RFC 3339 timestamp with offset.")
    })?;
    if finished < started {
        return Err(ApiError::validation(
            "finishedAt must not be before startedAt.",
        ));
    }
    if finished > now_epoch + MAX_CLOCK_SKEW_SECONDS {
        return Err(ApiError::validation(
            "finishedAt must not be in the future.",
        ));
    }
    Ok((started, finished))
}

fn validate_status(raw: &str) -> Result<String, ApiError> {
    match raw.trim() {
        "succeeded" | "failed" => Ok(raw.trim().to_string()),
        _ => Err(ApiError::validation("status must be succeeded or failed.")),
    }
}

/// Trims an optional text field; blank means absent.
fn optional_text(
    raw: Option<String>,
    max_len: usize,
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) => {
            let value = value.trim().to_string();
            if value.is_empty() {
                Ok(None)
            } else if value.chars().count() > max_len || value.chars().any(char::is_control) {
                Err(ApiError::validation(field))
            } else {
                Ok(Some(value))
            }
        }
    }
}

/// The storage label is a human label only. Anything shaped
/// like a URL (or carrying an `@` credential separator) is
/// rejected so destinations with secrets can never be
/// recorded in the registry.
fn validate_storage_label(raw: Option<String>) -> Result<Option<String>, ApiError> {
    let label = optional_text(
        raw,
        120,
        "storageLabel must be 1-120 characters without control characters.",
    )?;
    if let Some(label) = &label {
        if label.contains("://") || label.contains('@') || label.chars().any(char::is_whitespace) {
            return Err(ApiError::validation(
                "storageLabel must be a plain label, never a URL or credential.",
            ));
        }
    }
    Ok(label)
}

struct ValidatedBackupRun {
    status: String,
    started_at: String,
    finished_at: String,
    size_bytes: Option<i64>,
    sha256_checksum: Option<String>,
    schema_version: Option<String>,
    storage_label: Option<String>,
    error_summary: Option<String>,
}

fn validate_backup_run(
    request: RecordBackupRunRequest,
    now_epoch: i64,
) -> Result<ValidatedBackupRun, ApiError> {
    let status = validate_status(&request.status)?;
    validate_time_range(&request.started_at, &request.finished_at, now_epoch)?;
    if let Some(size) = request.size_bytes {
        if size <= 0 {
            return Err(ApiError::validation("sizeBytes must be greater than 0."));
        }
    }
    let sha256_checksum = optional_text(
        request.sha256_checksum,
        64,
        "sha256Checksum must be 64 hex characters.",
    )?
    .map(|value| value.to_lowercase());
    if let Some(checksum) = &sha256_checksum {
        if checksum.len() != 64 || !checksum.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ApiError::validation(
                "sha256Checksum must be 64 hex characters.",
            ));
        }
    }
    let schema_version = optional_text(
        request.schema_version,
        50,
        "schemaVersion must be 1-50 characters.",
    )?;
    let storage_label = validate_storage_label(request.storage_label)?;
    let error_summary = optional_text(
        request.error_summary,
        1000,
        "errorSummary must be 1-1000 characters.",
    )?;
    if status == "succeeded" {
        if request.size_bytes.is_none() {
            return Err(ApiError::validation(
                "sizeBytes is required for a succeeded backup run.",
            ));
        }
        if sha256_checksum.is_none() {
            return Err(ApiError::validation(
                "sha256Checksum is required for a succeeded backup run.",
            ));
        }
        if schema_version.is_none() {
            return Err(ApiError::validation(
                "schemaVersion is required for a succeeded backup run.",
            ));
        }
        if storage_label.is_none() {
            return Err(ApiError::validation(
                "storageLabel is required for a succeeded backup run.",
            ));
        }
        if error_summary.is_some() {
            return Err(ApiError::validation(
                "errorSummary must be empty for a succeeded backup run.",
            ));
        }
    } else if error_summary.is_none() {
        return Err(ApiError::validation(
            "errorSummary is required for a failed backup run.",
        ));
    }
    Ok(ValidatedBackupRun {
        status,
        started_at: request.started_at.trim().to_string(),
        finished_at: request.finished_at.trim().to_string(),
        size_bytes: request.size_bytes,
        sha256_checksum,
        schema_version,
        storage_label,
        error_summary,
    })
}

struct ValidatedRestoreDrill {
    backup_run_id: String,
    status: String,
    started_at: String,
    finished_at: String,
    login_ok: bool,
    core_table_counts_ok: bool,
    attachment_open_ok: bool,
    notes: Option<String>,
}

fn validate_restore_drill(
    request: RecordRestoreDrillRequest,
    now_epoch: i64,
) -> Result<ValidatedRestoreDrill, ApiError> {
    let status = validate_status(&request.status)?;
    validate_time_range(&request.started_at, &request.finished_at, now_epoch)?;
    if status == "succeeded"
        && !(request.login_ok && request.core_table_counts_ok && request.attachment_open_ok)
    {
        return Err(ApiError::validation(
            "A succeeded restore drill requires loginOk, coreTableCountsOk and attachmentOpenOk to all be true.",
        ));
    }
    Ok(ValidatedRestoreDrill {
        backup_run_id: request.backup_run_id.trim().to_string(),
        status,
        started_at: request.started_at.trim().to_string(),
        finished_at: request.finished_at.trim().to_string(),
        login_ok: request.login_ok,
        core_table_counts_ok: request.core_table_counts_ok,
        attachment_open_ok: request.attachment_open_ok,
        notes: optional_text(request.notes, 2000, "notes must be 1-2000 characters.")?,
    })
}

// ---------------------------------------------------------------------
// Status evaluation (pure, unit-tested without a database)
// ---------------------------------------------------------------------

/// Recorded evidence the status rules judge, as epoch
/// seconds. `latest_run`/`latest_drill` are the newest
/// records of any status; the success fields are the newest
/// succeeded ones.
#[derive(Default)]
struct StatusInputs {
    now_epoch: i64,
    latest_run: Option<(String, i64)>,
    latest_successful_backup_finished_epoch: Option<i64>,
    latest_drill: Option<(String, i64)>,
    latest_successful_drill: Option<(i64, i64)>, // (finished epoch, duration seconds)
}

/// Judges the evidence. Rules (documented for the owner):
/// no successful backup ever, or the newest success older
/// than the 24-hour RPO, is `critical` — with a daily job
/// an age past 24 hours means a run was missed. The newest
/// run/drill having failed while older evidence is still
/// fresh, no successful drill ever, a drill older than the
/// assumed quarterly cadence, or a drill that took longer
/// than the 2-hour RTO is `warning`. Retention counts are
/// reported only and never drive the status.
fn evaluate_status(inputs: &StatusInputs) -> (String, Vec<BackupStatusReason>) {
    let mut reasons: Vec<BackupStatusReason> = Vec::new();
    let mut push = |code: &str, severity: &str| {
        reasons.push(BackupStatusReason {
            code: code.to_string(),
            severity: severity.to_string(),
        });
    };
    match inputs.latest_successful_backup_finished_epoch {
        None => push("NO_SUCCESSFUL_BACKUP", "critical"),
        Some(finished) if inputs.now_epoch - finished > RPO_HOURS * 3600 => {
            push("BACKUP_STALE", "critical");
        }
        Some(_) => {}
    }
    if let Some((status, _)) = &inputs.latest_run {
        if status == "failed" {
            push("LATEST_BACKUP_FAILED", "warning");
        }
    }
    match inputs.latest_successful_drill {
        None => push("NO_RESTORE_DRILL", "warning"),
        Some((finished, duration_seconds)) => {
            if inputs.now_epoch - finished > DRILL_INTERVAL_DAYS * 86_400 {
                push("RESTORE_DRILL_OVERDUE", "warning");
            }
            if duration_seconds > RTO_MINUTES * 60 {
                push("RTO_EXCEEDED", "warning");
            }
        }
    }
    if let Some((status, _)) = &inputs.latest_drill {
        if status == "failed" {
            push("LATEST_RESTORE_DRILL_FAILED", "warning");
        }
    }
    let status = if reasons.iter().any(|reason| reason.severity == "critical") {
        "critical"
    } else if reasons.is_empty() {
        "healthy"
    } else {
        "warning"
    };
    (status.to_string(), reasons)
}

// ---------------------------------------------------------------------
// Persistence helpers
// ---------------------------------------------------------------------

/// Backup run row: id, status, started/finished, duration
/// seconds, size, checksum, schema version, storage label,
/// error summary, timestamps.
type BackupRunRow = (
    String,
    String,
    String,
    String,
    i64,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    String,
);

const BACKUP_RUN_SELECT: &str = "SELECT id::text, status, \
    started_at::text, finished_at::text, \
    extract(epoch FROM finished_at - started_at)::bigint, \
    size_bytes, sha256_checksum, schema_version, storage_label, \
    error_summary, created_at::text, updated_at::text \
    FROM backup_runs";

fn to_backup_run(row: BackupRunRow) -> BackupRun {
    BackupRun {
        id: row.0,
        status: row.1,
        started_at: row.2,
        finished_at: row.3,
        duration_seconds: row.4,
        size_bytes: row.5,
        sha256_checksum: row.6,
        schema_version: row.7,
        storage_label: row.8,
        error_summary: row.9,
        created_at: row.10,
        updated_at: row.11,
    }
}

/// Restore drill row: id, backup run id, status,
/// started/finished, duration seconds, the three checks,
/// notes, timestamps.
type RestoreDrillRow = (
    String,
    String,
    String,
    String,
    String,
    i64,
    bool,
    bool,
    bool,
    Option<String>,
    String,
    String,
);

const RESTORE_DRILL_SELECT: &str = "SELECT id::text, \
    backup_run_id::text, status, started_at::text, \
    finished_at::text, \
    extract(epoch FROM finished_at - started_at)::bigint, \
    login_ok, core_table_counts_ok, attachment_open_ok, notes, \
    created_at::text, updated_at::text \
    FROM restore_drills";

fn to_restore_drill(row: RestoreDrillRow) -> RestoreDrill {
    RestoreDrill {
        id: row.0,
        backup_run_id: row.1,
        status: row.2,
        started_at: row.3,
        finished_at: row.4,
        duration_seconds: row.5,
        login_ok: row.6,
        core_table_counts_ok: row.7,
        attachment_open_ok: row.8,
        notes: row.9,
        created_at: row.10,
        updated_at: row.11,
    }
}

fn backup_run_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "BACKUP_RUN_NOT_FOUND",
        "Backup run was not found.",
    )
}

async fn load_backup_run(pool: &sqlx::PgPool, run_id: &str) -> Result<BackupRun, ApiError> {
    let row = sqlx::query_as::<_, BackupRunRow>(sqlx::AssertSqlSafe(format!(
        "{BACKUP_RUN_SELECT} WHERE id = $1::uuid AND deleted_at IS NULL"
    )))
    .bind(run_id)
    .fetch_optional(pool)
    .await?;
    row.map(to_backup_run).ok_or_else(backup_run_not_found)
}

async fn load_restore_drill(pool: &sqlx::PgPool, drill_id: &str) -> Result<RestoreDrill, ApiError> {
    let row = sqlx::query_as::<_, RestoreDrillRow>(sqlx::AssertSqlSafe(format!(
        "{RESTORE_DRILL_SELECT} WHERE id = $1::uuid AND deleted_at IS NULL"
    )))
    .bind(drill_id)
    .fetch_optional(pool)
    .await?;
    row.map(to_restore_drill).ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "RESTORE_DRILL_NOT_FOUND",
            "Restore drill was not found.",
        )
    })
}

/// Audit row inside the caller's transaction, so a registry
/// record and its audit entry commit or roll back together.
/// `center_id` stays null: backup evidence is platform
/// operations, not tenant data (same shape as platform
/// plan changes).
async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    actor_user_id: &str,
    action: &str,
    entity: &str,
    entity_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id) \
         VALUES (NULL, $1::uuid, $2, $3, $4)",
    )
    .bind(actor_user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Computed status snapshot for the background backup
/// overdue alert (scheduler): the same judgement
/// `GET .../backup-status` serves, plus the two evidence
/// ages the alert message quotes. Loaded inside the
/// caller's transaction so the alert decision and the
/// notification rows commit or roll back together.
pub(crate) struct BackupAlertSnapshot {
    /// `healthy`, `warning` or `critical`.
    pub status: String,
    pub reasons: Vec<BackupStatusReason>,
    /// Age of the newest successful backup in whole hours;
    /// `None` when no successful backup is recorded.
    pub latest_backup_age_hours: Option<i64>,
    /// Whole days since the newest successful restore
    /// drill; `None` when none is recorded.
    pub days_since_latest_successful_drill: Option<i64>,
}

pub(crate) async fn load_alert_snapshot_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
) -> Result<BackupAlertSnapshot, ApiError> {
    // Same evidence subqueries as the status endpoint,
    // minus the display/retention fields the alert does
    // not quote.
    let evidence = sqlx::query_as::<
        _,
        (
            i64,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
        ),
    >(
        "SELECT extract(epoch FROM now())::bigint, \
            (SELECT status FROM backup_runs WHERE deleted_at IS NULL \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1), \
            (SELECT extract(epoch FROM finished_at)::bigint \
             FROM backup_runs WHERE deleted_at IS NULL \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1), \
            (SELECT extract(epoch FROM finished_at)::bigint \
             FROM backup_runs \
             WHERE deleted_at IS NULL AND status = 'succeeded' \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1), \
            (SELECT status FROM restore_drills WHERE deleted_at IS NULL \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1), \
            (SELECT extract(epoch FROM finished_at)::bigint \
             FROM restore_drills WHERE deleted_at IS NULL \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1), \
            (SELECT extract(epoch FROM finished_at)::bigint \
             FROM restore_drills \
             WHERE deleted_at IS NULL AND status = 'succeeded' \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1), \
            (SELECT extract(epoch FROM finished_at - started_at)::bigint \
             FROM restore_drills \
             WHERE deleted_at IS NULL AND status = 'succeeded' \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1)",
    )
    .fetch_one(&mut **tx)
    .await?;
    let (
        now_epoch,
        latest_run_status,
        latest_run_finished,
        latest_success_finished,
        latest_drill_status,
        latest_drill_finished,
        latest_drill_success_finished,
        latest_drill_success_duration,
    ) = evidence;
    let inputs = StatusInputs {
        now_epoch,
        latest_run: latest_run_status.zip(latest_run_finished),
        latest_successful_backup_finished_epoch: latest_success_finished,
        latest_drill: latest_drill_status.zip(latest_drill_finished),
        latest_successful_drill: latest_drill_success_finished.zip(latest_drill_success_duration),
    };
    let (status, reasons) = evaluate_status(&inputs);
    Ok(BackupAlertSnapshot {
        status,
        reasons,
        latest_backup_age_hours: latest_success_finished
            .map(|finished| (now_epoch - finished).max(0) / 3600),
        days_since_latest_successful_drill: latest_drill_success_finished
            .map(|finished| (now_epoch - finished).max(0) / 86_400),
    })
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/admin/backup-runs` — records one finished
/// run of the external backup job. Registry only: this
/// endpoint takes no backup itself.
#[utoipa::path(
    post,
    path = "/api/v1/admin/backup-runs",
    tag = "backup",
    description = "Record one finished backup run of the external backup job (FR-BACKUP-01 registry; this endpoint runs no pg_dump, encryption or upload). status succeeded/failed with RFC 3339 startedAt/finishedAt (finished not before started, not in the future beyond 5 minutes clock skew). A succeeded run requires sizeBytes > 0, 64-hex sha256Checksum, schemaVersion and a label-only storageLabel (URLs/credentials rejected) and no errorSummary; a failed run requires errorSummary. Platform operator only; requires permission backup:record.",
    request_body = RecordBackupRunRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded backup run", body = Envelope<BackupRun>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn record_backup_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RecordBackupRunRequest>,
) -> Result<(StatusCode, Json<Envelope<BackupRun>>), ApiError> {
    let caller = rbac::require_platform_permission(&state, &headers, "backup:record").await?;
    let run = validate_backup_run(request, now_epoch_seconds())?;

    let mut tx = state.pool.begin().await?;
    let run_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO backup_runs \
             (status, started_at, finished_at, size_bytes, \
              sha256_checksum, schema_version, storage_label, \
              error_summary, created_by, updated_by) \
         VALUES ($1, $2::timestamptz, $3::timestamptz, $4, $5, \
                 $6, $7, $8, $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(&run.status)
    .bind(&run.started_at)
    .bind(&run.finished_at)
    .bind(run.size_bytes)
    .bind(run.sha256_checksum.as_deref())
    .bind(run.schema_version.as_deref())
    .bind(run.storage_label.as_deref())
    .bind(run.error_summary.as_deref())
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        caller.user_id(),
        "backup.run_recorded",
        "backup_run",
        &run_id,
    )
    .await?;
    tx.commit().await?;

    let created = load_backup_run(&state.pool, &run_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/admin/backup-runs` — registry list, newest
/// finished first.
#[utoipa::path(
    get,
    path = "/api/v1/admin/backup-runs",
    tag = "backup",
    description = "List recorded backup runs, newest finished first, paginated (page/perPage, default 20, max 100). Platform operator only; requires permission backup:read.",
    params(ListBackupRunsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of backup runs with meta", body = Envelope<Vec<BackupRun>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_backup_runs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListBackupRunsQuery>,
) -> Result<Json<Envelope<Vec<BackupRun>>>, ApiError> {
    rbac::require_platform_permission(&state, &headers, "backup:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total =
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM backup_runs WHERE deleted_at IS NULL")
            .fetch_one(&state.pool)
            .await?;
    let rows = sqlx::query_as::<_, BackupRunRow>(sqlx::AssertSqlSafe(format!(
        "{BACKUP_RUN_SELECT} WHERE deleted_at IS NULL \
         ORDER BY finished_at DESC, created_at DESC \
         LIMIT $1 OFFSET $2"
    )))
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.into_iter().map(to_backup_run).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/admin/restore-drills` — records one
/// restore drill against a recorded backup run.
#[utoipa::path(
    post,
    path = "/api/v1/admin/restore-drills",
    tag = "backup",
    description = "Record one restore drill (FR-BACKUP-02/TC-BACKUP-02) against an existing backupRunId (unknown id returns BACKUP_RUN_NOT_FOUND). status succeeded/failed with RFC 3339 startedAt/finishedAt (finished not before started, not in the future beyond 5 minutes clock skew); a succeeded drill requires loginOk, coreTableCountsOk and attachmentOpenOk all true. Registry only: this endpoint restores nothing. Platform operator only; requires permission backup:record.",
    request_body = RecordRestoreDrillRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded restore drill", body = Envelope<RestoreDrill>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn record_restore_drill(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RecordRestoreDrillRequest>,
) -> Result<(StatusCode, Json<Envelope<RestoreDrill>>), ApiError> {
    let caller = rbac::require_platform_permission(&state, &headers, "backup:record").await?;
    let drill = validate_restore_drill(request, now_epoch_seconds())?;
    if uuid::Uuid::parse_str(&drill.backup_run_id).is_err() {
        return Err(backup_run_not_found());
    }

    let mut tx = state.pool.begin().await?;
    let run_exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM backup_runs \
         WHERE id = $1::uuid AND deleted_at IS NULL)",
    )
    .bind(&drill.backup_run_id)
    .fetch_one(&mut *tx)
    .await?;
    if !run_exists {
        return Err(backup_run_not_found());
    }
    let drill_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO restore_drills \
             (backup_run_id, status, started_at, finished_at, \
              login_ok, core_table_counts_ok, attachment_open_ok, \
              notes, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3::timestamptz, $4::timestamptz, \
                 $5, $6, $7, $8, $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(&drill.backup_run_id)
    .bind(&drill.status)
    .bind(&drill.started_at)
    .bind(&drill.finished_at)
    .bind(drill.login_ok)
    .bind(drill.core_table_counts_ok)
    .bind(drill.attachment_open_ok)
    .bind(drill.notes.as_deref())
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        caller.user_id(),
        "backup.restore_drill_recorded",
        "restore_drill",
        &drill_id,
    )
    .await?;
    tx.commit().await?;

    let created = load_restore_drill(&state.pool, &drill_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/admin/backup-status` — computed RPO/RTO/
/// retention status over the recorded evidence.
#[utoipa::path(
    get,
    path = "/api/v1/admin/backup-status",
    tag = "backup",
    description = "Computed backup & DR status (FR-BACKUP-02) over the recorded registry evidence: overall healthy/warning/critical with machine-readable reasons, newest run and newest successful backup with its age against the 24-hour RPO, newest successful restore drill with measured duration against the 2-hour RTO and days since it finished (quarterly drill cadence is a documented assumption), and retention evidence (successful backups in the last 30 days, distinct months covered in the last 12 months). No successful backup ever or a newest success older than 24 hours is critical; a failed newest run/drill, no successful drill, an overdue drill or an RTO-exceeding drill is warning. Platform operator only; requires permission backup:read.",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Backup & DR status", body = Envelope<BackupStatus>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn backup_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<BackupStatus>>, ApiError> {
    rbac::require_platform_permission(&state, &headers, "backup:read").await?;

    // One aggregate row of epoch evidence; the latest
    // run/drill rows themselves load separately for display.
    let evidence = sqlx::query_as::<
        _,
        (
            String,
            i64,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            i64,
            i64,
        ),
    >(
        "SELECT now()::text, extract(epoch FROM now())::bigint, \
            (SELECT status FROM backup_runs WHERE deleted_at IS NULL \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1), \
            (SELECT extract(epoch FROM finished_at)::bigint \
             FROM backup_runs WHERE deleted_at IS NULL \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1), \
            (SELECT extract(epoch FROM finished_at)::bigint \
             FROM backup_runs \
             WHERE deleted_at IS NULL AND status = 'succeeded' \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1), \
            (SELECT status FROM restore_drills WHERE deleted_at IS NULL \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1), \
            (SELECT extract(epoch FROM finished_at)::bigint \
             FROM restore_drills WHERE deleted_at IS NULL \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1), \
            (SELECT extract(epoch FROM finished_at)::bigint \
             FROM restore_drills \
             WHERE deleted_at IS NULL AND status = 'succeeded' \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1), \
            (SELECT extract(epoch FROM finished_at - started_at)::bigint \
             FROM restore_drills \
             WHERE deleted_at IS NULL AND status = 'succeeded' \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1), \
            (SELECT count(*) FROM backup_runs \
             WHERE deleted_at IS NULL AND status = 'succeeded' \
               AND finished_at >= now() - make_interval(days => 30)), \
            (SELECT count(DISTINCT date_trunc('month', finished_at)) \
             FROM backup_runs \
             WHERE deleted_at IS NULL AND status = 'succeeded' \
               AND finished_at >= date_trunc('month', now()) \
                   - make_interval(months => 11))",
    )
    .fetch_one(&state.pool)
    .await?;
    let (
        generated_at,
        now_epoch,
        latest_run_status,
        latest_run_finished,
        latest_success_finished,
        latest_drill_status,
        latest_drill_finished,
        latest_drill_success_finished,
        latest_drill_success_duration,
        successful_last_30_days,
        monthly_coverage,
    ) = evidence;

    let inputs = StatusInputs {
        now_epoch,
        latest_run: latest_run_status.zip(latest_run_finished),
        latest_successful_backup_finished_epoch: latest_success_finished,
        latest_drill: latest_drill_status.zip(latest_drill_finished),
        latest_successful_drill: latest_drill_success_finished.zip(latest_drill_success_duration),
    };
    let (status, reasons) = evaluate_status(&inputs);

    let latest_run_row = sqlx::query_as::<_, BackupRunRow>(sqlx::AssertSqlSafe(format!(
        "{BACKUP_RUN_SELECT} WHERE deleted_at IS NULL \
         ORDER BY finished_at DESC, created_at DESC LIMIT 1"
    )))
    .fetch_optional(&state.pool)
    .await?;
    let latest_success_row = sqlx::query_as::<_, BackupRunRow>(sqlx::AssertSqlSafe(format!(
        "{BACKUP_RUN_SELECT} WHERE deleted_at IS NULL AND status = 'succeeded' \
         ORDER BY finished_at DESC, created_at DESC LIMIT 1"
    )))
    .fetch_optional(&state.pool)
    .await?;
    let latest_drill_row = sqlx::query_as::<_, RestoreDrillRow>(sqlx::AssertSqlSafe(format!(
        "{RESTORE_DRILL_SELECT} WHERE deleted_at IS NULL AND status = 'succeeded' \
             ORDER BY finished_at DESC, created_at DESC LIMIT 1"
    )))
    .fetch_optional(&state.pool)
    .await?;

    Ok(Envelope::ok(BackupStatus {
        status,
        reasons,
        generated_at,
        rpo_hours: RPO_HOURS,
        rto_minutes: RTO_MINUTES,
        drill_interval_days: DRILL_INTERVAL_DAYS,
        latest_run: latest_run_row.map(to_backup_run),
        latest_successful_backup: latest_success_row.map(to_backup_run),
        latest_backup_age_hours_x100: latest_success_finished
            .map(|finished| (now_epoch - finished).max(0) * 100 / 3600),
        latest_successful_drill: latest_drill_row.map(to_restore_drill),
        latest_drill_duration_minutes_x100: latest_drill_success_duration
            .map(|duration| duration.max(0) * 100 / 60),
        days_since_latest_successful_drill: latest_drill_success_finished
            .map(|finished| (now_epoch - finished).max(0) / 86_400),
        retention: BackupRetention {
            successful_last_30_days,
            monthly_coverage_last_12_months: monthly_coverage,
            daily_retention_days: DAILY_RETENTION_DAYS,
            monthly_retention_months: MONTHLY_RETENTION_MONTHS,
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-18T12:00:00+07:00 as epoch seconds.
    const NOW: i64 = 1_797_570_000;

    fn succeeded_run() -> RecordBackupRunRequest {
        RecordBackupRunRequest {
            status: "succeeded".to_string(),
            started_at: "2026-12-18T02:00:00+07:00".to_string(),
            finished_at: "2026-12-18T02:10:00+07:00".to_string(),
            size_bytes: Some(1_234_567),
            sha256_checksum: Some("a".repeat(64)),
            schema_version: Some("0066".to_string()),
            storage_label: Some("s3-backups-prod".to_string()),
            error_summary: None,
        }
    }

    fn succeeded_drill() -> RecordRestoreDrillRequest {
        RecordRestoreDrillRequest {
            backup_run_id: "00000000-0000-4000-8000-000000000001".to_string(),
            status: "succeeded".to_string(),
            started_at: "2026-12-17T09:00:00+07:00".to_string(),
            finished_at: "2026-12-17T09:45:00+07:00".to_string(),
            login_ok: true,
            core_table_counts_ok: true,
            attachment_open_ok: true,
            notes: None,
        }
    }

    fn healthy_inputs() -> StatusInputs {
        StatusInputs {
            now_epoch: NOW,
            latest_run: Some(("succeeded".to_string(), NOW - 3600)),
            latest_successful_backup_finished_epoch: Some(NOW - 3600),
            latest_drill: Some(("succeeded".to_string(), NOW - 86_400)),
            latest_successful_drill: Some((NOW - 86_400, 45 * 60)),
        }
    }

    fn reason_codes(reasons: &[BackupStatusReason]) -> Vec<&str> {
        reasons.iter().map(|reason| reason.code.as_str()).collect()
    }

    #[test]
    fn rfc3339_parser_handles_offsets_and_rejects_naive_times() {
        assert_eq!(parse_rfc3339_epoch("2026-12-18T12:00:00+07:00"), Some(NOW));
        assert_eq!(parse_rfc3339_epoch("2026-12-18T05:00:00Z"), Some(NOW));
        assert_eq!(parse_rfc3339_epoch("2026-12-18T05:00:00.500Z"), Some(NOW));
        assert_eq!(parse_rfc3339_epoch("2026-12-18T12:00:00"), None);
        assert_eq!(parse_rfc3339_epoch("2026-02-30T12:00:00Z"), None);
        assert_eq!(
            parse_rfc3339_epoch("2024-02-29T00:00:00Z"),
            Some(1_709_164_800)
        );
        assert_eq!(parse_rfc3339_epoch("not-a-time"), None);
    }

    #[test]
    fn succeeded_run_requires_full_evidence() {
        assert!(validate_backup_run(succeeded_run(), NOW).is_ok());

        let mut missing_size = succeeded_run();
        missing_size.size_bytes = None;
        assert!(validate_backup_run(missing_size, NOW).is_err());

        let mut zero_size = succeeded_run();
        zero_size.size_bytes = Some(0);
        assert!(validate_backup_run(zero_size, NOW).is_err());

        let mut bad_checksum = succeeded_run();
        bad_checksum.sha256_checksum = Some("xyz".to_string());
        assert!(validate_backup_run(bad_checksum, NOW).is_err());

        // Uppercase hex is accepted and normalized.
        let mut upper = succeeded_run();
        upper.sha256_checksum = Some("AB".repeat(32));
        let validated = validate_backup_run(upper, NOW).expect("uppercase checksum");
        assert_eq!(
            validated.sha256_checksum.as_deref(),
            Some("ab".repeat(32).as_str())
        );

        let mut with_error = succeeded_run();
        with_error.error_summary = Some("disk full".to_string());
        assert!(validate_backup_run(with_error, NOW).is_err());
    }

    #[test]
    fn failed_run_requires_error_summary_and_label_stays_label_only() {
        let mut failed = succeeded_run();
        failed.status = "failed".to_string();
        assert!(validate_backup_run(failed, NOW).is_err());

        let mut failed = succeeded_run();
        failed.status = "failed".to_string();
        failed.size_bytes = None;
        failed.sha256_checksum = None;
        failed.schema_version = None;
        failed.storage_label = None;
        failed.error_summary = Some("pg_dump exited 1".to_string());
        assert!(validate_backup_run(failed, NOW).is_ok());

        let mut url_label = succeeded_run();
        url_label.storage_label = Some("s3://bucket/key".to_string());
        assert!(validate_backup_run(url_label, NOW).is_err());

        let mut credential_label = succeeded_run();
        credential_label.storage_label = Some("user:pass@host".to_string());
        assert!(validate_backup_run(credential_label, NOW).is_err());
    }

    #[test]
    fn time_range_rejects_inverted_and_future_timestamps() {
        let mut inverted = succeeded_run();
        inverted.finished_at = "2026-12-18T01:00:00+07:00".to_string();
        assert!(validate_backup_run(inverted, NOW).is_err());

        let mut future = succeeded_run();
        future.started_at = "2026-12-18T13:00:00+07:00".to_string();
        future.finished_at = "2026-12-18T13:10:00+07:00".to_string();
        assert!(validate_backup_run(future, NOW).is_err());

        // Within the 5-minute clock skew is accepted.
        let mut skewed = succeeded_run();
        skewed.started_at = "2026-12-18T11:58:00+07:00".to_string();
        skewed.finished_at = "2026-12-18T12:04:00+07:00".to_string();
        assert!(validate_backup_run(skewed, NOW).is_ok());
    }

    #[test]
    fn succeeded_drill_requires_every_check() {
        assert!(validate_restore_drill(succeeded_drill(), NOW).is_ok());

        let mut unchecked = succeeded_drill();
        unchecked.attachment_open_ok = false;
        assert!(validate_restore_drill(unchecked, NOW).is_err());

        let mut failed = succeeded_drill();
        failed.status = "failed".to_string();
        failed.login_ok = false;
        failed.notes = Some("login returned 500".to_string());
        assert!(validate_restore_drill(failed, NOW).is_ok());
    }

    #[test]
    fn status_no_backup_ever_is_critical() {
        let inputs = StatusInputs {
            now_epoch: NOW,
            ..StatusInputs::default()
        };
        let (status, reasons) = evaluate_status(&inputs);
        assert_eq!(status, "critical");
        assert!(reason_codes(&reasons).contains(&"NO_SUCCESSFUL_BACKUP"));
        assert!(reason_codes(&reasons).contains(&"NO_RESTORE_DRILL"));
    }

    #[test]
    fn status_stale_backup_past_rpo_is_critical() {
        let mut inputs = healthy_inputs();
        inputs.latest_successful_backup_finished_epoch = Some(NOW - 25 * 3600);
        inputs.latest_run = Some(("succeeded".to_string(), NOW - 25 * 3600));
        let (status, reasons) = evaluate_status(&inputs);
        assert_eq!(status, "critical");
        assert_eq!(reason_codes(&reasons), vec!["BACKUP_STALE"]);

        // Exactly at the 24-hour RPO is still healthy.
        let mut inputs = healthy_inputs();
        inputs.latest_successful_backup_finished_epoch = Some(NOW - RPO_HOURS * 3600);
        let (status, reasons) = evaluate_status(&inputs);
        assert_eq!(status, "healthy");
        assert_eq!(reasons.len(), 0);
    }

    #[test]
    fn status_failed_latest_run_is_warning_while_success_is_fresh() {
        let mut inputs = healthy_inputs();
        inputs.latest_run = Some(("failed".to_string(), NOW - 600));
        let (status, reasons) = evaluate_status(&inputs);
        assert_eq!(status, "warning");
        assert_eq!(reason_codes(&reasons), vec!["LATEST_BACKUP_FAILED"]);
    }

    #[test]
    fn status_drill_overdue_and_never_run_are_warnings() {
        let mut inputs = healthy_inputs();
        let overdue = NOW - (DRILL_INTERVAL_DAYS + 1) * 86_400;
        inputs.latest_drill = Some(("succeeded".to_string(), overdue));
        inputs.latest_successful_drill = Some((overdue, 45 * 60));
        let (status, reasons) = evaluate_status(&inputs);
        assert_eq!(status, "warning");
        assert_eq!(reason_codes(&reasons), vec!["RESTORE_DRILL_OVERDUE"]);

        let mut inputs = healthy_inputs();
        inputs.latest_drill = None;
        inputs.latest_successful_drill = None;
        let (status, reasons) = evaluate_status(&inputs);
        assert_eq!(status, "warning");
        assert_eq!(reason_codes(&reasons), vec!["NO_RESTORE_DRILL"]);
    }

    #[test]
    fn status_rto_exceeded_and_failed_latest_drill_are_warnings() {
        let mut inputs = healthy_inputs();
        inputs.latest_successful_drill = Some((NOW - 86_400, (RTO_MINUTES + 1) * 60));
        let (status, reasons) = evaluate_status(&inputs);
        assert_eq!(status, "warning");
        assert_eq!(reason_codes(&reasons), vec!["RTO_EXCEEDED"]);

        let mut inputs = healthy_inputs();
        inputs.latest_drill = Some(("failed".to_string(), NOW - 3600));
        let (status, reasons) = evaluate_status(&inputs);
        assert_eq!(status, "warning");
        assert_eq!(reason_codes(&reasons), vec!["LATEST_RESTORE_DRILL_FAILED"]);
    }

    #[test]
    fn status_all_healthy_has_no_reasons() {
        let (status, reasons) = evaluate_status(&healthy_inputs());
        assert_eq!(status, "healthy");
        assert_eq!(reasons.len(), 0);
    }
}
