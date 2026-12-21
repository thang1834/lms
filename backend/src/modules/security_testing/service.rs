//! Service layer for the security testing
//! and recovery-drill registry (feature 84):
//! security test campaigns, findings with
//! severity-based remediation deadlines and
//! overdue tracking, and center-level recovery
//! exercises with RTO targets and cadence.
//! Handlers authenticate and check the
//! permission; this layer re-checks the matrix
//! role from the caller's roles, so a custom
//! role holding a permission alone reaches
//! nothing.
//!
//! Boundary: the registry never runs a
//! penetration test, never scans anything and
//! never restores a backup. Campaigns,
//! findings and drills are records staff enter
//! after testing or exercising elsewhere
//! (local, CI or staging), never against
//! production. This complements the platform
//! backup/restore registry (migration 0066)
//! and the security testing plan in docs.
//! Audit rows carry kinds, severities,
//! statuses and counts only -- never titles
//! or descriptions.
//!
//! Assumptions pending the owner's word: the
//! campaign kinds, finding categories, SLA
//! defaults (critical 7, high 30, medium 90,
//! low 180, info 365 days), drill kinds,
//! RTO/cadence defaults and the roles.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::security_testing::repository::{
    self, CampaignFields, CampaignRow, DrillFields, DrillRow, FindingFields, FindingRow, SummaryRow,
};

pub const CAMPAIGN_KINDS: [&str; 6] = [
    "pentest",
    "vulnerability_scan",
    "asvs_review",
    "rbac_idor",
    "dependency_audit",
    "code_review",
];
pub const TARGET_KINDS: [&str; 5] = ["api", "web", "mobile", "desktop", "system"];
pub const ENVIRONMENTS: [&str; 3] = ["local", "ci", "staging"];
pub const CAMPAIGN_STATUSES: [&str; 4] = ["planned", "in_progress", "completed", "cancelled"];
pub const FINDING_CATEGORIES: [&str; 11] = [
    "authentication",
    "authorization",
    "idor",
    "injection",
    "xss",
    "csrf",
    "secrets",
    "dependency",
    "configuration",
    "crypto",
    "other",
];
pub const SEVERITIES: [&str; 5] = ["critical", "high", "medium", "low", "info"];
pub const FINDING_STATUSES: [&str; 5] = [
    "open",
    "in_remediation",
    "resolved",
    "accepted_risk",
    "false_positive",
];
pub const DRILL_KINDS: [&str; 4] = ["restore", "tabletop", "failover", "backup_verify"];
pub const DRILL_STATUSES: [&str; 4] = ["planned", "completed", "failed", "cancelled"];
pub const DRILL_OUTCOMES: [&str; 2] = ["passed", "failed"];

/// Default remediation deadline for `info`
/// findings; the other severities take the
/// campaign SLA settings.
pub const INFO_SLA_DAYS: i32 = 365;

/// Roles that may read or manage the registry:
/// finding detail is sensitive, so
/// coordinators are not readers here.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

/// Authenticated caller with matrix roles, built
/// by the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn has_role(&self, roles: &[&str]) -> bool {
        self.roles.iter().any(|role| roles.contains(&role.as_str()))
    }

    pub fn is_manager(&self) -> bool {
        self.has_role(&MANAGER_ROLES)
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
// Errors
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn campaign_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SECURITY_CAMPAIGN_NOT_FOUND",
        "The requested security test campaign does not exist.",
    )
}

fn finding_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SECURITY_FINDING_NOT_FOUND",
        "The requested security finding does not exist.",
    )
}

fn drill_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SECURITY_DRILL_NOT_FOUND",
        "The requested recovery drill does not exist.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SECURITY_INVALID_TRANSITION",
        "The campaign, finding or drill cannot move to that state from its current state.",
    )
}

fn slug_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "SECURITY_SLUG_ALREADY_EXISTS",
        "Another campaign or drill of this center already uses that slug.",
    )
}

fn campaign_closed() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SECURITY_CAMPAIGN_NOT_IN_PROGRESS",
        "Findings can only be recorded on an in-progress campaign.",
    )
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

/// One security test campaign stated by staff.
pub struct CampaignInput {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: Option<String>,
    pub target_kind: Option<String>,
    pub environment: Option<String>,
    pub critical_sla_days: Option<i32>,
    pub high_sla_days: Option<i32>,
    pub medium_sla_days: Option<i32>,
    pub low_sla_days: Option<i32>,
    pub planned_at: Option<String>,
}

/// One finding recorded on a campaign. The SLA
/// and due time are derived by the server from
/// the campaign settings and the severity.
pub struct FindingInput {
    pub title: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub severity: Option<String>,
}

/// One center-level recovery exercise.
pub struct DrillInput {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: Option<String>,
    pub environment: Option<String>,
    pub rto_target_minutes: Option<i32>,
    pub cadence_days: Option<i32>,
    pub planned_at: Option<String>,
}

/// The recorded outcome of one planned drill.
pub struct DrillOutcomeInput {
    pub outcome: String,
    pub actual_minutes: Option<i32>,
}

// ---------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------

fn clean_label(value: &str, max: usize, message: &'static str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if cleaned.is_empty() || cleaned.chars().count() > max {
        return Err(ApiError::validation(message));
    }
    Ok(cleaned)
}

fn clean_optional(
    value: Option<String>,
    max: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if cleaned.is_empty() {
                Ok(None)
            } else if cleaned.chars().count() > max {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(cleaned))
            }
        }
    }
}

fn clean_choice(
    value: Option<String>,
    allowed: &[&str],
    default: &str,
    message: &'static str,
) -> Result<String, ApiError> {
    match value {
        None => Ok(default.to_string()),
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if allowed.contains(&cleaned.as_str()) {
                Ok(cleaned)
            } else {
                Err(ApiError::validation(message))
            }
        }
    }
}

fn clean_required_choice(
    value: &str,
    allowed: &[&str],
    message: &'static str,
) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if allowed.contains(&cleaned.as_str()) {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(message))
    }
}

fn clean_range(
    value: Option<i32>,
    default: i32,
    min: i32,
    max: i32,
    message: &'static str,
) -> Result<i32, ApiError> {
    let value = value.unwrap_or(default);
    if (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(ApiError::validation(message))
    }
}

fn parse_id(value: &str) -> Result<String, ApiError> {
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation("The id must be a UUID."))
    }
}

/// Registry slugs are stable machine names:
/// lowercase letters, digits, underscores and
/// dashes, starting with a letter or digit.
pub fn clean_slug(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_ascii_lowercase();
    let valid = (2..=80).contains(&cleaned.chars().count())
        && cleaned
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
        && cleaned
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        && !cleaned.ends_with('_')
        && !cleaned.ends_with('-');
    if valid {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "slug must be 2-80 lowercase letters, digits, underscores or dashes.",
        ))
    }
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Days from the civil date to the Unix epoch
/// (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = i64::from((month + 9) % 12);
    let day_of_year = (153 * month_prime + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Parses a strict RFC 3339 timestamp
/// (`YYYY-MM-DDTHH:MM:SS[.fraction](Z|±HH:MM)`)
/// to epoch seconds; anything else is `None`.
/// A bare local time without offset is
/// rejected: planned times must name their
/// timezone.
pub fn parse_rfc3339_epoch(raw: &str) -> Option<i64> {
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

fn clean_planned_at(value: Option<String>) -> Result<Option<i64>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let cleaned = raw.trim();
            if cleaned.is_empty() {
                return Ok(None);
            }
            parse_rfc3339_epoch(cleaned).map(Some).ok_or_else(|| {
                ApiError::validation(
                    "plannedAt must be an RFC 3339 timestamp with a timezone offset.",
                )
            })
        }
    }
}

/// The remediation deadline in days for one
/// severity under the campaign SLA settings;
/// `info` findings take the fixed default.
pub fn sla_days_for(severity: &str, critical: i32, high: i32, medium: i32, low: i32) -> i32 {
    match severity {
        "critical" => critical,
        "high" => high,
        "medium" => medium,
        "low" => low,
        _ => INFO_SLA_DAYS,
    }
}

/// Whether a finding may move from its current
/// status to the target: open findings start
/// remediation or close as resolved, accepted
/// risk or false positive; closed findings may
/// reopen. Same-status moves are rejected.
pub fn finding_transition_allowed(from: &str, to: &str) -> bool {
    match from {
        "open" => matches!(
            to,
            "in_remediation" | "resolved" | "accepted_risk" | "false_positive"
        ),
        "in_remediation" => {
            matches!(to, "open" | "resolved" | "accepted_risk" | "false_positive")
        }
        "resolved" | "accepted_risk" | "false_positive" => to == "open",
        _ => false,
    }
}

/// Whether a campaign may move from its current
/// status to the target.
pub fn campaign_transition_allowed(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("planned", "in_progress" | "cancelled") | ("in_progress", "completed" | "cancelled")
    )
}

async fn validate_campaign_fields(
    pool: &PgPool,
    caller: &Caller,
    input: CampaignInput,
    except_id: Option<&str>,
) -> Result<CampaignFields, ApiError> {
    let slug = clean_slug(&input.slug)?;
    if repository::campaign_slug_taken(pool, &caller.center_id, &slug, except_id).await? {
        return Err(slug_already_exists());
    }
    let critical_sla_days = clean_range(
        input.critical_sla_days,
        7,
        1,
        3650,
        "criticalSlaDays must be between 1 and 3650.",
    )?;
    let high_sla_days = clean_range(
        input.high_sla_days,
        30,
        1,
        3650,
        "highSlaDays must be between 1 and 3650.",
    )?;
    let medium_sla_days = clean_range(
        input.medium_sla_days,
        90,
        1,
        3650,
        "mediumSlaDays must be between 1 and 3650.",
    )?;
    let low_sla_days = clean_range(
        input.low_sla_days,
        180,
        1,
        3650,
        "lowSlaDays must be between 1 and 3650.",
    )?;
    if critical_sla_days > high_sla_days
        || high_sla_days > medium_sla_days
        || medium_sla_days > low_sla_days
    {
        return Err(ApiError::validation(
            "SLA days must not shrink as severity falls: critical <= high <= medium <= low.",
        ));
    }
    Ok(CampaignFields {
        slug,
        name: clean_label(&input.name, 160, "name must be 1-160 characters.")?,
        description: clean_optional(
            input.description,
            500,
            "description must be at most 500 characters.",
        )?,
        kind: clean_choice(
            input.kind,
            &CAMPAIGN_KINDS,
            "pentest",
            "kind must be pentest, vulnerability_scan, asvs_review, rbac_idor, dependency_audit or code_review.",
        )?,
        target_kind: clean_choice(
            input.target_kind,
            &TARGET_KINDS,
            "api",
            "targetKind must be api, web, mobile, desktop or system.",
        )?,
        environment: clean_choice(
            input.environment,
            &ENVIRONMENTS,
            "staging",
            "environment must be local, ci or staging.",
        )?,
        critical_sla_days,
        high_sla_days,
        medium_sla_days,
        low_sla_days,
        planned_at_epoch: clean_planned_at(input.planned_at)?,
    })
}

async fn validate_drill_fields(
    pool: &PgPool,
    caller: &Caller,
    input: DrillInput,
    except_id: Option<&str>,
) -> Result<DrillFields, ApiError> {
    let slug = clean_slug(&input.slug)?;
    if repository::drill_slug_taken(pool, &caller.center_id, &slug, except_id).await? {
        return Err(slug_already_exists());
    }
    Ok(DrillFields {
        slug,
        name: clean_label(&input.name, 160, "name must be 1-160 characters.")?,
        description: clean_optional(
            input.description,
            500,
            "description must be at most 500 characters.",
        )?,
        kind: clean_choice(
            input.kind,
            &DRILL_KINDS,
            "restore",
            "kind must be restore, tabletop, failover or backup_verify.",
        )?,
        environment: clean_choice(
            input.environment,
            &ENVIRONMENTS,
            "staging",
            "environment must be local, ci or staging.",
        )?,
        rto_target_minutes: clean_range(
            input.rto_target_minutes,
            120,
            1,
            10_080,
            "rtoTargetMinutes must be between 1 and 10080.",
        )?,
        cadence_days: clean_range(
            input.cadence_days,
            92,
            1,
            3650,
            "cadenceDays must be between 1 and 3650.",
        )?,
        planned_at_epoch: clean_planned_at(input.planned_at)?,
    })
}

// ---------------------------------------------------------------------
// Campaigns
// ---------------------------------------------------------------------

pub async fn list_campaigns(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<CampaignRow>, i64), ApiError> {
    require_manager(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &CAMPAIGN_STATUSES,
            "status must be planned, in_progress, completed or cancelled.",
        )?;
    }
    if let Some(kind) = kind {
        clean_required_choice(
            kind,
            &CAMPAIGN_KINDS,
            "kind must be pentest, vulnerability_scan, asvs_review, rbac_idor, dependency_audit or code_review.",
        )?;
    }
    repository::list_campaigns(pool, &caller.center_id, status, kind, limit, offset).await
}

pub async fn get_campaign(
    pool: &PgPool,
    caller: &Caller,
    campaign_id: &str,
) -> Result<CampaignRow, ApiError> {
    require_manager(caller)?;
    let campaign_id = parse_id(campaign_id).map_err(|_| campaign_not_found())?;
    repository::get_campaign(pool, &caller.center_id, &campaign_id)
        .await?
        .ok_or_else(campaign_not_found)
}

pub async fn create_campaign(
    pool: &PgPool,
    caller: &Caller,
    input: CampaignInput,
) -> Result<CampaignRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_campaign_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let campaign_id =
        repository::insert_campaign_tx(&mut tx, &caller.center_id, &caller.user_id, &fields)
            .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "security_testing.campaign_created",
        "security_test_campaign",
        &campaign_id,
        serde_json::json!({
            "kind": fields.kind,
            "targetKind": fields.target_kind,
            "environment": fields.environment,
            "criticalSlaDays": fields.critical_sla_days,
            "status": "planned",
        }),
    )
    .await?;
    tx.commit().await?;
    get_campaign(pool, caller, &campaign_id).await
}

pub async fn update_campaign(
    pool: &PgPool,
    caller: &Caller,
    campaign_id: &str,
    input: CampaignInput,
) -> Result<CampaignRow, ApiError> {
    require_manager(caller)?;
    let campaign_id = parse_id(campaign_id).map_err(|_| campaign_not_found())?;
    let existing = repository::get_campaign(pool, &caller.center_id, &campaign_id)
        .await?
        .ok_or_else(campaign_not_found)?;
    if !matches!(existing.status.as_str(), "planned" | "in_progress") {
        return Err(invalid_transition());
    }
    let fields = validate_campaign_fields(pool, caller, input, Some(&campaign_id)).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_campaign_tx(&mut tx, &caller.center_id, &campaign_id)
        .await?
        .ok_or_else(campaign_not_found)?;
    if !matches!(locked.status.as_str(), "planned" | "in_progress") {
        return Err(invalid_transition());
    }
    repository::update_campaign_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &campaign_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "security_testing.campaign_updated",
        "security_test_campaign",
        &campaign_id,
        serde_json::json!({
            "kind": fields.kind,
            "targetKind": fields.target_kind,
            "environment": fields.environment,
            "criticalSlaDays": fields.critical_sla_days,
            "status": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    get_campaign(pool, caller, &campaign_id).await
}

/// Starts, completes or cancels one campaign
/// along its lifecycle.
pub async fn set_campaign_status(
    pool: &PgPool,
    caller: &Caller,
    campaign_id: &str,
    target: &str,
) -> Result<CampaignRow, ApiError> {
    require_manager(caller)?;
    let campaign_id = parse_id(campaign_id).map_err(|_| campaign_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_campaign_tx(&mut tx, &caller.center_id, &campaign_id)
        .await?
        .ok_or_else(campaign_not_found)?;
    if !campaign_transition_allowed(&locked.status, target) {
        return Err(invalid_transition());
    }
    repository::set_campaign_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &campaign_id,
        target,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        match target {
            "in_progress" => "security_testing.campaign_started",
            "completed" => "security_testing.campaign_completed",
            _ => "security_testing.campaign_cancelled",
        },
        "security_test_campaign",
        &campaign_id,
        serde_json::json!({
            "kind": locked.kind,
            "environment": locked.environment,
            "fromStatus": locked.status,
            "toStatus": target,
        }),
    )
    .await?;
    tx.commit().await?;
    get_campaign(pool, caller, &campaign_id).await
}

/// Soft-deletes one planned or cancelled
/// campaign; findings stay as history.
pub async fn delete_campaign(
    pool: &PgPool,
    caller: &Caller,
    campaign_id: &str,
) -> Result<CampaignRow, ApiError> {
    require_manager(caller)?;
    let campaign_id = parse_id(campaign_id).map_err(|_| campaign_not_found())?;
    let campaign = get_campaign(pool, caller, &campaign_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_campaign_tx(&mut tx, &caller.center_id, &campaign_id)
        .await?
        .ok_or_else(campaign_not_found)?;
    if !matches!(locked.status.as_str(), "planned" | "cancelled") {
        return Err(invalid_transition());
    }
    repository::delete_campaign_tx(&mut tx, &caller.center_id, &caller.user_id, &campaign_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "security_testing.campaign_deleted",
        "security_test_campaign",
        &campaign_id,
        serde_json::json!({
            "kind": locked.kind,
            "environment": locked.environment,
            "status": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(campaign)
}

// ---------------------------------------------------------------------
// Findings
// ---------------------------------------------------------------------

pub async fn list_campaign_findings(
    pool: &PgPool,
    caller: &Caller,
    campaign_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<FindingRow>, i64), ApiError> {
    require_manager(caller)?;
    let campaign = get_campaign(pool, caller, campaign_id).await?;
    repository::list_campaign_findings(pool, &caller.center_id, &campaign.id, limit, offset).await
}

pub async fn list_findings(
    pool: &PgPool,
    caller: &Caller,
    severity: Option<&str>,
    status: Option<&str>,
    overdue: Option<bool>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<FindingRow>, i64), ApiError> {
    require_manager(caller)?;
    if let Some(severity) = severity {
        clean_required_choice(
            severity,
            &SEVERITIES,
            "severity must be critical, high, medium, low or info.",
        )?;
    }
    if let Some(status) = status {
        clean_required_choice(
            status,
            &FINDING_STATUSES,
            "status must be open, in_remediation, resolved, accepted_risk or false_positive.",
        )?;
    }
    repository::list_findings(
        pool,
        &caller.center_id,
        severity,
        status,
        overdue,
        limit,
        offset,
    )
    .await
}

pub async fn get_finding(
    pool: &PgPool,
    caller: &Caller,
    finding_id: &str,
) -> Result<FindingRow, ApiError> {
    require_manager(caller)?;
    let finding_id = parse_id(finding_id).map_err(|_| finding_not_found())?;
    repository::get_finding(pool, &caller.center_id, &finding_id)
        .await?
        .ok_or_else(finding_not_found)
}

/// Records one finding on an in-progress
/// campaign; the server derives the SLA and
/// due time from the campaign settings.
pub async fn create_finding(
    pool: &PgPool,
    caller: &Caller,
    campaign_id: &str,
    input: FindingInput,
) -> Result<FindingRow, ApiError> {
    require_manager(caller)?;
    let title = clean_label(&input.title, 200, "title must be 1-200 characters.")?;
    let description = clean_optional(
        input.description,
        1000,
        "description must be at most 1000 characters.",
    )?;
    let category = clean_choice(
        input.category,
        &FINDING_CATEGORIES,
        "other",
        "category must be authentication, authorization, idor, injection, xss, csrf, secrets, dependency, configuration, crypto or other.",
    )?;
    let severity = clean_choice(
        input.severity,
        &SEVERITIES,
        "medium",
        "severity must be critical, high, medium, low or info.",
    )?;
    let campaign_id = parse_id(campaign_id).map_err(|_| campaign_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_campaign_tx(&mut tx, &caller.center_id, &campaign_id)
        .await?
        .ok_or_else(campaign_not_found)?;
    if locked.status != "in_progress" {
        return Err(campaign_closed());
    }
    let sla_days = sla_days_for(
        &severity,
        locked.critical_sla_days,
        locked.high_sla_days,
        locked.medium_sla_days,
        locked.low_sla_days,
    );
    let fields = FindingFields {
        title,
        description,
        category: category.clone(),
        severity: severity.clone(),
        sla_days,
    };
    let finding_id = repository::insert_finding_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &campaign_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "security_testing.finding_created",
        "security_finding",
        &finding_id,
        serde_json::json!({
            "campaignKind": locked.kind,
            "category": category,
            "severity": severity,
            "slaDays": sla_days,
            "status": "open",
        }),
    )
    .await?;
    tx.commit().await?;
    get_finding(pool, caller, &finding_id).await
}

/// Moves one finding along its remediation
/// lifecycle.
pub async fn set_finding_status(
    pool: &PgPool,
    caller: &Caller,
    finding_id: &str,
    target: &str,
) -> Result<FindingRow, ApiError> {
    require_manager(caller)?;
    let target = clean_required_choice(
        target,
        &FINDING_STATUSES,
        "status must be open, in_remediation, resolved, accepted_risk or false_positive.",
    )?;
    let finding_id = parse_id(finding_id).map_err(|_| finding_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_finding_tx(&mut tx, &caller.center_id, &finding_id)
        .await?
        .ok_or_else(finding_not_found)?;
    if !finding_transition_allowed(&locked.status, &target) {
        return Err(invalid_transition());
    }
    repository::set_finding_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &finding_id,
        &target,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "security_testing.finding_status_changed",
        "security_finding",
        &finding_id,
        serde_json::json!({
            "category": locked.category,
            "severity": locked.severity,
            "fromStatus": locked.status,
            "toStatus": target,
        }),
    )
    .await?;
    tx.commit().await?;
    get_finding(pool, caller, &finding_id).await
}

// ---------------------------------------------------------------------
// Recovery drills
// ---------------------------------------------------------------------

pub async fn list_drills(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<DrillRow>, i64), ApiError> {
    require_manager(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &DRILL_STATUSES,
            "status must be planned, completed, failed or cancelled.",
        )?;
    }
    if let Some(kind) = kind {
        clean_required_choice(
            kind,
            &DRILL_KINDS,
            "kind must be restore, tabletop, failover or backup_verify.",
        )?;
    }
    repository::list_drills(pool, &caller.center_id, status, kind, limit, offset).await
}

pub async fn get_drill(
    pool: &PgPool,
    caller: &Caller,
    drill_id: &str,
) -> Result<DrillRow, ApiError> {
    require_manager(caller)?;
    let drill_id = parse_id(drill_id).map_err(|_| drill_not_found())?;
    repository::get_drill(pool, &caller.center_id, &drill_id)
        .await?
        .ok_or_else(drill_not_found)
}

pub async fn create_drill(
    pool: &PgPool,
    caller: &Caller,
    input: DrillInput,
) -> Result<DrillRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_drill_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let drill_id =
        repository::insert_drill_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "security_testing.drill_created",
        "recovery_drill",
        &drill_id,
        serde_json::json!({
            "kind": fields.kind,
            "environment": fields.environment,
            "rtoTargetMinutes": fields.rto_target_minutes,
            "cadenceDays": fields.cadence_days,
            "status": "planned",
        }),
    )
    .await?;
    tx.commit().await?;
    get_drill(pool, caller, &drill_id).await
}

pub async fn update_drill(
    pool: &PgPool,
    caller: &Caller,
    drill_id: &str,
    input: DrillInput,
) -> Result<DrillRow, ApiError> {
    require_manager(caller)?;
    let drill_id = parse_id(drill_id).map_err(|_| drill_not_found())?;
    let existing = repository::get_drill(pool, &caller.center_id, &drill_id)
        .await?
        .ok_or_else(drill_not_found)?;
    if existing.status != "planned" {
        return Err(invalid_transition());
    }
    let fields = validate_drill_fields(pool, caller, input, Some(&drill_id)).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_drill_tx(&mut tx, &caller.center_id, &drill_id)
        .await?
        .ok_or_else(drill_not_found)?;
    if locked.status != "planned" {
        return Err(invalid_transition());
    }
    repository::update_drill_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &drill_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "security_testing.drill_updated",
        "recovery_drill",
        &drill_id,
        serde_json::json!({
            "kind": fields.kind,
            "environment": fields.environment,
            "rtoTargetMinutes": fields.rto_target_minutes,
            "cadenceDays": fields.cadence_days,
            "status": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    get_drill(pool, caller, &drill_id).await
}

/// Records the outcome of one planned drill:
/// passed completes it, failed marks it failed;
/// either way the next cadence due time is
/// stamped from the completion time.
pub async fn complete_drill(
    pool: &PgPool,
    caller: &Caller,
    drill_id: &str,
    input: DrillOutcomeInput,
) -> Result<DrillRow, ApiError> {
    require_manager(caller)?;
    let outcome = clean_required_choice(
        &input.outcome,
        &DRILL_OUTCOMES,
        "outcome must be passed or failed.",
    )?;
    let actual_minutes = clean_range(
        input.actual_minutes,
        0,
        1,
        10_080,
        "actualMinutes must be between 1 and 10080.",
    )?;
    let drill_id = parse_id(drill_id).map_err(|_| drill_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_drill_tx(&mut tx, &caller.center_id, &drill_id)
        .await?
        .ok_or_else(drill_not_found)?;
    if locked.status != "planned" {
        return Err(invalid_transition());
    }
    repository::complete_drill_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &drill_id,
        &outcome,
        actual_minutes,
        locked.cadence_days,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "security_testing.drill_completed",
        "recovery_drill",
        &drill_id,
        serde_json::json!({
            "kind": locked.kind,
            "environment": locked.environment,
            "outcome": outcome,
            "actualMinutes": actual_minutes,
            "rtoTargetMinutes": locked.rto_target_minutes,
            "withinRto": actual_minutes <= locked.rto_target_minutes,
        }),
    )
    .await?;
    tx.commit().await?;
    get_drill(pool, caller, &drill_id).await
}

pub async fn cancel_drill(
    pool: &PgPool,
    caller: &Caller,
    drill_id: &str,
) -> Result<DrillRow, ApiError> {
    require_manager(caller)?;
    let drill_id = parse_id(drill_id).map_err(|_| drill_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_drill_tx(&mut tx, &caller.center_id, &drill_id)
        .await?
        .ok_or_else(drill_not_found)?;
    if locked.status != "planned" {
        return Err(invalid_transition());
    }
    repository::cancel_drill_tx(&mut tx, &caller.center_id, &caller.user_id, &drill_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "security_testing.drill_cancelled",
        "recovery_drill",
        &drill_id,
        serde_json::json!({
            "kind": locked.kind,
            "environment": locked.environment,
            "status": "cancelled",
        }),
    )
    .await?;
    tx.commit().await?;
    get_drill(pool, caller, &drill_id).await
}

/// Soft-deletes one planned or cancelled drill.
pub async fn delete_drill(
    pool: &PgPool,
    caller: &Caller,
    drill_id: &str,
) -> Result<DrillRow, ApiError> {
    require_manager(caller)?;
    let drill_id = parse_id(drill_id).map_err(|_| drill_not_found())?;
    let drill = get_drill(pool, caller, &drill_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_drill_tx(&mut tx, &caller.center_id, &drill_id)
        .await?
        .ok_or_else(drill_not_found)?;
    if !matches!(locked.status.as_str(), "planned" | "cancelled") {
        return Err(invalid_transition());
    }
    repository::delete_drill_tx(&mut tx, &caller.center_id, &caller.user_id, &drill_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "security_testing.drill_deleted",
        "recovery_drill",
        &drill_id,
        serde_json::json!({
            "kind": locked.kind,
            "environment": locked.environment,
            "status": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(drill)
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_manager(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_validation() {
        assert_eq!(clean_slug(" Pentest_Q4 ").unwrap(), "pentest_q4");
        assert_eq!(clean_slug("dr-restore").unwrap(), "dr-restore");
        assert!(clean_slug("_private").is_err());
        assert!(clean_slug("trailing-").is_err());
        assert!(clean_slug("có dấu").is_err());
        assert!(clean_slug("x").is_err());
    }

    #[test]
    fn sla_days_follow_severity() {
        assert_eq!(sla_days_for("critical", 7, 30, 90, 180), 7);
        assert_eq!(sla_days_for("high", 7, 30, 90, 180), 30);
        assert_eq!(sla_days_for("medium", 7, 30, 90, 180), 90);
        assert_eq!(sla_days_for("low", 7, 30, 90, 180), 180);
        assert_eq!(sla_days_for("info", 7, 30, 90, 180), INFO_SLA_DAYS);
        // Custom campaign settings are honoured.
        assert_eq!(sla_days_for("critical", 3, 14, 60, 120), 3);
    }

    #[test]
    fn finding_lifecycle() {
        assert!(finding_transition_allowed("open", "in_remediation"));
        assert!(finding_transition_allowed("open", "resolved"));
        assert!(finding_transition_allowed("open", "accepted_risk"));
        assert!(finding_transition_allowed("in_remediation", "resolved"));
        assert!(finding_transition_allowed("resolved", "open"));
        assert!(finding_transition_allowed("false_positive", "open"));
        // Same-status and skipping reopen are
        // rejected.
        assert!(!finding_transition_allowed("open", "open"));
        assert!(!finding_transition_allowed("resolved", "in_remediation"));
        assert!(!finding_transition_allowed("accepted_risk", "resolved"));
    }

    #[test]
    fn campaign_lifecycle() {
        assert!(campaign_transition_allowed("planned", "in_progress"));
        assert!(campaign_transition_allowed("planned", "cancelled"));
        assert!(campaign_transition_allowed("in_progress", "completed"));
        assert!(campaign_transition_allowed("in_progress", "cancelled"));
        assert!(!campaign_transition_allowed("planned", "completed"));
        assert!(!campaign_transition_allowed("completed", "in_progress"));
        assert!(!campaign_transition_allowed("cancelled", "in_progress"));
    }

    #[test]
    fn planned_at_requires_offset() {
        // 2026-12-21T12:00:00+07:00 is
        // 2026-12-21T05:00:00Z.
        assert_eq!(
            parse_rfc3339_epoch("2026-12-21T12:00:00+07:00"),
            parse_rfc3339_epoch("2026-12-21T05:00:00Z")
        );
        assert!(parse_rfc3339_epoch("2026-12-21T12:00:00").is_none());
        assert!(parse_rfc3339_epoch("2026-02-30T12:00:00Z").is_none());
        assert!(parse_rfc3339_epoch("not a date").is_none());
    }
}

/// Database-backed scenario tests. They are
/// ignored in the plain unit run and executed by
/// the CI `Integration (real PostgreSQL)` job
/// against its ephemeral database
/// (`DATABASE_URL`), where startup has already
/// applied every migration. Each test seeds its
/// own center so tests stay parallel-safe.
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
        let slug = format!("security-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Security Test', $1) RETURNING id::text",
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

    fn campaign_input(slug: &str) -> CampaignInput {
        CampaignInput {
            slug: slug.to_string(),
            name: "Quarterly pentest".to_string(),
            description: None,
            kind: Some("pentest".to_string()),
            target_kind: Some("api".to_string()),
            environment: Some("staging".to_string()),
            critical_sla_days: Some(7),
            high_sla_days: Some(30),
            medium_sla_days: Some(90),
            low_sla_days: Some(180),
            planned_at: None,
        }
    }

    fn finding_input(severity: &str) -> FindingInput {
        FindingInput {
            title: "IDOR on gradebook export".to_string(),
            description: None,
            category: Some("idor".to_string()),
            severity: Some(severity.to_string()),
        }
    }

    fn drill_input(slug: &str) -> DrillInput {
        DrillInput {
            slug: slug.to_string(),
            name: "Quarterly restore drill".to_string(),
            description: None,
            kind: Some("restore".to_string()),
            environment: Some("staging".to_string()),
            rto_target_minutes: Some(120),
            cadence_days: Some(92),
            planned_at: Some("2020-01-01T00:00:00Z".to_string()),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn campaign_finding_and_drill_flow() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // Coordinators neither read nor manage:
        // finding detail is sensitive.
        let denied = create_campaign(&pool, &coordinator, campaign_input("pentest_q4"))
            .await
            .expect_err("coordinator cannot manage campaigns");
        assert_eq!(denied.code, "PERMISSION_DENIED");
        let denied = summary(&pool, &coordinator)
            .await
            .expect_err("coordinator cannot read the registry");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let campaign = create_campaign(&pool, &manager, campaign_input("pentest_q4"))
            .await
            .expect("create campaign");
        assert_eq!(campaign.status, "planned");
        let duplicate = create_campaign(&pool, &manager, campaign_input("pentest_q4"))
            .await
            .expect_err("duplicate slug rejected");
        assert_eq!(duplicate.code, "SECURITY_SLUG_ALREADY_EXISTS");

        // Findings need an in-progress campaign.
        let blocked = create_finding(&pool, &manager, &campaign.id, finding_input("critical"))
            .await
            .expect_err("planned campaign rejects findings");
        assert_eq!(blocked.code, "SECURITY_CAMPAIGN_NOT_IN_PROGRESS");
        let blocked = set_campaign_status(&pool, &manager, &campaign.id, "completed")
            .await
            .expect_err("planned campaign cannot complete directly");
        assert_eq!(blocked.code, "SECURITY_INVALID_TRANSITION");

        let campaign = set_campaign_status(&pool, &manager, &campaign.id, "in_progress")
            .await
            .expect("start campaign");
        assert!(campaign.started_at.is_some());

        let critical = create_finding(&pool, &manager, &campaign.id, finding_input("critical"))
            .await
            .expect("record critical finding");
        assert_eq!(critical.status, "open");
        assert_eq!(critical.sla_days, 7);
        assert!(!critical.overdue);
        let info = create_finding(&pool, &manager, &campaign.id, finding_input("info"))
            .await
            .expect("record info finding");
        assert_eq!(info.sla_days, INFO_SLA_DAYS);

        // Backdate the critical finding past its
        // deadline: overdue tracking picks it up.
        sqlx::query(
            "UPDATE security_findings \
             SET due_at = now() - interval '3 days' \
             WHERE id = $1::uuid",
        )
        .bind(&critical.id)
        .execute(&pool)
        .await
        .expect("backdate finding");
        let overdue = get_finding(&pool, &manager, &critical.id)
            .await
            .expect("read overdue finding");
        assert!(overdue.overdue);
        assert_eq!(overdue.days_overdue, 3);
        let (overdue_list, total) = list_findings(&pool, &manager, None, None, Some(true), 20, 0)
            .await
            .expect("list overdue findings");
        assert_eq!(total, 1);
        assert_eq!(overdue_list[0].id, critical.id);

        // Remediation lifecycle, then resolve:
        // overdue clears once closed.
        let finding = set_finding_status(&pool, &manager, &critical.id, "in_remediation")
            .await
            .expect("start remediation");
        assert!(finding.overdue);
        let finding = set_finding_status(&pool, &manager, &critical.id, "resolved")
            .await
            .expect("resolve finding");
        assert!(!finding.overdue);
        assert!(finding.resolved_at.is_some());
        let blocked = set_finding_status(&pool, &manager, &critical.id, "in_remediation")
            .await
            .expect_err("resolved finding must reopen first");
        assert_eq!(blocked.code, "SECURITY_INVALID_TRANSITION");
        let finding = set_finding_status(&pool, &manager, &critical.id, "open")
            .await
            .expect("reopen finding");
        assert!(finding.resolved_at.is_none());
        set_finding_status(&pool, &manager, &critical.id, "accepted_risk")
            .await
            .expect("accept risk");

        let campaign = set_campaign_status(&pool, &manager, &campaign.id, "completed")
            .await
            .expect("complete campaign");
        assert_eq!(campaign.findings_total, 2);
        assert_eq!(campaign.findings_open, 1);
        let blocked = delete_campaign(&pool, &manager, &campaign.id)
            .await
            .expect_err("completed campaign cannot be deleted");
        assert_eq!(blocked.code, "SECURITY_INVALID_TRANSITION");

        // Recovery drill: planned in the past is
        // overdue until its outcome is recorded.
        let drill = create_drill(&pool, &manager, drill_input("restore_q4"))
            .await
            .expect("create drill");
        assert_eq!(drill.status, "planned");
        assert!(drill.overdue);
        let drill = complete_drill(
            &pool,
            &manager,
            &drill.id,
            DrillOutcomeInput {
                outcome: "passed".to_string(),
                actual_minutes: Some(95),
            },
        )
        .await
        .expect("complete drill");
        assert_eq!(drill.status, "completed");
        assert_eq!(drill.within_rto, Some(true));
        assert!(drill.next_due_at.is_some());
        assert!(!drill.overdue);
        let blocked = complete_drill(
            &pool,
            &manager,
            &drill.id,
            DrillOutcomeInput {
                outcome: "passed".to_string(),
                actual_minutes: Some(10),
            },
        )
        .await
        .expect_err("completed drill cannot complete again");
        assert_eq!(blocked.code, "SECURITY_INVALID_TRANSITION");

        let failed = create_drill(&pool, &manager, drill_input("failover_q4"))
            .await
            .expect("create second drill");
        let failed = complete_drill(
            &pool,
            &manager,
            &failed.id,
            DrillOutcomeInput {
                outcome: "failed".to_string(),
                actual_minutes: Some(200),
            },
        )
        .await
        .expect("fail drill");
        assert_eq!(failed.status, "failed");
        assert_eq!(failed.within_rto, Some(false));

        let summary = summary(&pool, &manager).await.expect("summary");
        assert_eq!(summary.campaigns_total, 1);
        assert_eq!(summary.campaigns_completed, 1);
        assert_eq!(summary.findings_total, 2);
        assert_eq!(summary.findings_open, 1);
        assert_eq!(summary.findings_overdue, 0);
        assert_eq!(summary.drills_total, 2);
        assert_eq!(summary.drills_passed, 1);
        assert_eq!(summary.drills_failed, 1);
        assert!(summary.next_drill_due_at.is_some());
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn other_center_is_isolated() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let other_manager = caller(&other, &other.manager_id, "ACADEMIC_MANAGER");

        let campaign = create_campaign(&pool, &manager, campaign_input("pentest_q4"))
            .await
            .expect("create campaign");
        set_campaign_status(&pool, &manager, &campaign.id, "in_progress")
            .await
            .expect("start campaign");
        let finding = create_finding(&pool, &manager, &campaign.id, finding_input("high"))
            .await
            .expect("record finding");
        let drill = create_drill(&pool, &manager, drill_input("restore_q4"))
            .await
            .expect("create drill");

        let hidden = get_campaign(&pool, &other_manager, &campaign.id)
            .await
            .expect_err("other center cannot see the campaign");
        assert_eq!(hidden.code, "SECURITY_CAMPAIGN_NOT_FOUND");
        let hidden = get_finding(&pool, &other_manager, &finding.id)
            .await
            .expect_err("other center cannot see the finding");
        assert_eq!(hidden.code, "SECURITY_FINDING_NOT_FOUND");
        let hidden = get_drill(&pool, &other_manager, &drill.id)
            .await
            .expect_err("other center cannot see the drill");
        assert_eq!(hidden.code, "SECURITY_DRILL_NOT_FOUND");

        // The same slugs are free in the other
        // center.
        create_campaign(&pool, &other_manager, campaign_input("pentest_q4"))
            .await
            .expect("same campaign slug in other center");
        create_drill(&pool, &other_manager, drill_input("restore_q4"))
            .await
            .expect("same drill slug in other center");
    }
}
