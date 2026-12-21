//! Service layer for account sharing
//! protection (feature 67): the per-center
//! policy, the anomaly case lifecycle, the
//! enforcement action registry, a deterministic
//! risk evaluation over stated signals and the
//! watermark preview text. Handlers authenticate
//! and check the permission; this layer
//! re-checks the matrix role from the caller's
//! roles, so a custom role holding a permission
//! alone reaches nothing.
//!
//! Boundary: nothing here locks an account,
//! revokes a real session or renders content.
//! Applying an enforcement action only stamps
//! the registry; the thresholds and the real
//! enforcement step are owner decisions that are
//! still open, so the default mode is observe.
//!
//! Assumptions pending the owner's word: the
//! caps and defaults in the migration, the risk
//! score weights below, the enforcement modes
//! and the roles.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::account_protection::repository::{
    self, ActionFields, ActionRow, EventFields, EventRow, SettingsFields, SettingsRow, SummaryRow,
};

pub const EVENT_KINDS: [&str; 6] = [
    "concurrent_sessions",
    "many_devices",
    "rapid_location_change",
    "impossible_travel",
    "repeated_revoked_session",
    "manual_report",
];
pub const EVENT_STATUSES: [&str; 4] = ["open", "reviewing", "confirmed", "dismissed"];
pub const SEVERITIES: [&str; 3] = ["low", "medium", "high"];
pub const DEVICE_TYPES: [&str; 3] = ["mobile", "tablet", "pc"];
pub const ACTION_KINDS: [&str; 4] = ["warn", "restrict_content", "revoke_sessions", "monitor"];
pub const ACTION_STATUSES: [&str; 3] = ["recorded", "applied", "cancelled"];
pub const ENFORCEMENT_MODES: [&str; 3] = ["observe", "warn", "restrict"];
pub const WATERMARK_PATTERNS: [&str; 3] = ["diagonal", "grid", "corner"];

/// Roles that may read the protection registry.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage policy and cases.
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

    fn is_reader(&self) -> bool {
        self.has_role(&READER_ROLES)
    }

    pub fn is_manager(&self) -> bool {
        self.has_role(&MANAGER_ROLES)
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
// Errors
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn event_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SHARING_EVENT_NOT_FOUND",
        "The requested sharing event does not exist.",
    )
}

fn action_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "ENFORCEMENT_ACTION_NOT_FOUND",
        "The requested enforcement action does not exist.",
    )
}

fn invalid_event_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SHARING_EVENT_INVALID_TRANSITION",
        "The sharing event cannot move to that state from its current state.",
    )
}

fn invalid_action_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "ENFORCEMENT_ACTION_INVALID_TRANSITION",
        "The enforcement action cannot move to that state from its current state.",
    )
}

fn member_not_found() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SHARING_MEMBER_NOT_FOUND",
        "The linked account does not exist in this center.",
    )
}

fn protection_disabled() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "ACCOUNT_PROTECTION_DISABLED",
        "Account sharing protection is disabled for this center.",
    )
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

/// Policy update; omitted fields take the
/// defaults documented in the migration.
pub struct SettingsInput {
    pub enabled: Option<bool>,
    pub max_mobile_devices: Option<i32>,
    pub max_tablet_devices: Option<i32>,
    pub max_pc_devices: Option<i32>,
    pub max_concurrent_sessions: Option<i32>,
    pub anomaly_window_hours: Option<i32>,
    pub anomaly_threshold: Option<i32>,
    pub enforcement_mode: Option<String>,
    pub watermark_enabled: Option<bool>,
    pub watermark_show_name: Option<bool>,
    pub watermark_show_code: Option<bool>,
    pub watermark_opacity_percent: Option<i32>,
    pub watermark_pattern: Option<String>,
}

/// One anomaly case stated by staff.
pub struct EventInput {
    pub member_label: String,
    pub member_code: Option<String>,
    pub user_id: Option<String>,
    pub kind: String,
    pub severity: Option<String>,
    pub device_type: Option<String>,
    pub observed_count: Option<i32>,
    pub threshold_count: Option<i32>,
    pub note: Option<String>,
}

/// Signals for one deterministic evaluation.
pub struct EvaluateInput {
    pub member_label: String,
    pub member_code: Option<String>,
    pub user_id: Option<String>,
    pub active_sessions: i32,
    pub distinct_devices: i32,
    pub distinct_locations: i32,
    pub revoked_session_reuses: i32,
    pub record_event: Option<bool>,
}

/// Result of one evaluation; `event` is set
/// when an anomalous case was recorded.
pub struct Evaluation {
    pub risk_score: i32,
    pub severity: String,
    pub is_anomalous: bool,
    pub suggested_action: String,
    pub reasons: Vec<String>,
    pub event: Option<EventRow>,
}

/// One enforcement action stated by staff.
pub struct ActionInput {
    pub event_id: Option<String>,
    pub member_label: String,
    pub member_code: Option<String>,
    pub user_id: Option<String>,
    pub action: String,
    pub reason: Option<String>,
}

// ---------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------

fn clean_label(value: &str, message: &'static str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if cleaned.is_empty() || cleaned.chars().count() > 160 {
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

fn clean_uuid(value: Option<String>, message: &'static str) -> Result<Option<String>, ApiError> {
    match clean_optional(value, 64, message)? {
        None => Ok(None),
        Some(raw) => {
            if uuid::Uuid::parse_str(&raw).is_ok() {
                Ok(Some(raw))
            } else {
                Err(ApiError::validation(message))
            }
        }
    }
}

fn parse_id(value: &str) -> Result<String, ApiError> {
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation("The id must be a UUID."))
    }
}

async fn check_member(
    pool: &PgPool,
    caller: &Caller,
    user_id: Option<&str>,
) -> Result<(), ApiError> {
    if let Some(user_id) = user_id {
        if !repository::user_in_center(pool, &caller.center_id, user_id).await? {
            return Err(member_not_found());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Risk scoring (pure, deterministic)
// ---------------------------------------------------------------------

/// Scores stated signals against the policy.
/// Each session or device above its cap adds
/// points, extra locations and revoked-session
/// reuses add more; the score is capped at 100
/// and compared with the policy threshold
/// scaled to the same 0-100 range by the
/// caller. The same inputs always score alike.
pub fn risk_score(
    settings: &SettingsRow,
    active_sessions: i32,
    distinct_devices: i32,
    distinct_locations: i32,
    revoked_session_reuses: i32,
) -> (i32, Vec<String>) {
    let mut score = 0;
    let mut reasons = Vec::new();
    let device_cap =
        settings.max_mobile_devices + settings.max_tablet_devices + settings.max_pc_devices;
    if active_sessions > settings.max_concurrent_sessions {
        score += (active_sessions - settings.max_concurrent_sessions) * 15;
        reasons.push("concurrent_sessions".to_string());
    }
    if distinct_devices > device_cap {
        score += (distinct_devices - device_cap) * 15;
        reasons.push("many_devices".to_string());
    }
    if distinct_locations > 1 {
        score += (distinct_locations - 1) * 10;
        reasons.push("rapid_location_change".to_string());
    }
    if revoked_session_reuses > 0 {
        score += revoked_session_reuses * 20;
        reasons.push("repeated_revoked_session".to_string());
    }
    (score.clamp(0, 100), reasons)
}

pub fn severity_for_score(score: i32) -> &'static str {
    if score >= 60 {
        "high"
    } else if score >= 30 {
        "medium"
    } else {
        "low"
    }
}

/// Suggested next step for a score under the
/// policy mode; observe never suggests more
/// than monitoring, and nothing auto-locks.
pub fn suggested_action(mode: &str, score: i32, threshold: i32) -> &'static str {
    if score < threshold {
        "monitor"
    } else if mode == "restrict" && score >= 60 {
        "restrict_content"
    } else if mode == "observe" {
        "monitor"
    } else {
        "warn"
    }
}

/// Watermark lines for one member under the
/// policy; empty when the watermark is off or
/// shows neither name nor code.
pub fn watermark_lines(
    settings: &SettingsRow,
    member_label: &str,
    member_code: Option<&str>,
) -> Vec<String> {
    if !settings.watermark_enabled {
        return Vec::new();
    }
    let mut parts = Vec::new();
    if settings.watermark_show_name && !member_label.trim().is_empty() {
        parts.push(member_label.trim().to_string());
    }
    if settings.watermark_show_code {
        if let Some(code) = member_code {
            if !code.trim().is_empty() {
                parts.push(code.trim().to_string());
            }
        }
    }
    if parts.is_empty() {
        return Vec::new();
    }
    let line = parts.join(" · ");
    match settings.watermark_pattern.as_str() {
        "grid" => vec![line.clone(), line.clone(), line],
        "corner" => vec![line],
        _ => vec![line.clone(), line],
    }
}

// ---------------------------------------------------------------------
// Settings and watermark
// ---------------------------------------------------------------------

pub async fn get_settings(pool: &PgPool, caller: &Caller) -> Result<SettingsRow, ApiError> {
    require_reader(caller)?;
    repository::get_settings(pool, &caller.center_id).await
}

pub async fn update_settings(
    pool: &PgPool,
    caller: &Caller,
    input: SettingsInput,
) -> Result<SettingsRow, ApiError> {
    require_manager(caller)?;
    let fields = SettingsFields {
        enabled: input.enabled.unwrap_or(true),
        max_mobile_devices: clean_range(
            input.max_mobile_devices,
            1,
            1,
            5,
            "maxMobileDevices must be between 1 and 5.",
        )?,
        max_tablet_devices: clean_range(
            input.max_tablet_devices,
            1,
            1,
            5,
            "maxTabletDevices must be between 1 and 5.",
        )?,
        max_pc_devices: clean_range(
            input.max_pc_devices,
            1,
            1,
            5,
            "maxPcDevices must be between 1 and 5.",
        )?,
        max_concurrent_sessions: clean_range(
            input.max_concurrent_sessions,
            3,
            1,
            10,
            "maxConcurrentSessions must be between 1 and 10.",
        )?,
        anomaly_window_hours: clean_range(
            input.anomaly_window_hours,
            24,
            1,
            720,
            "anomalyWindowHours must be between 1 and 720.",
        )?,
        anomaly_threshold: clean_range(
            input.anomaly_threshold,
            5,
            2,
            100,
            "anomalyThreshold must be between 2 and 100.",
        )?,
        enforcement_mode: clean_choice(
            input.enforcement_mode,
            &ENFORCEMENT_MODES,
            "observe",
            "enforcementMode must be observe, warn or restrict.",
        )?,
        watermark_enabled: input.watermark_enabled.unwrap_or(true),
        watermark_show_name: input.watermark_show_name.unwrap_or(true),
        watermark_show_code: input.watermark_show_code.unwrap_or(true),
        watermark_opacity_percent: clean_range(
            input.watermark_opacity_percent,
            18,
            5,
            60,
            "watermarkOpacityPercent must be between 5 and 60.",
        )?,
        watermark_pattern: clean_choice(
            input.watermark_pattern,
            &WATERMARK_PATTERNS,
            "diagonal",
            "watermarkPattern must be diagonal, grid or corner.",
        )?,
    };
    let mut tx = pool.begin().await?;
    repository::upsert_settings_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "account_protection.settings_updated",
        "account_protection_settings",
        &caller.center_id,
        serde_json::json!({
            "enabled": fields.enabled,
            "maxConcurrentSessions": fields.max_concurrent_sessions,
            "anomalyThreshold": fields.anomaly_threshold,
            "enforcementMode": fields.enforcement_mode,
            "watermarkEnabled": fields.watermark_enabled,
        }),
    )
    .await?;
    tx.commit().await?;
    repository::get_settings(pool, &caller.center_id).await
}

/// Effective watermark for one member label.
pub struct Watermark {
    pub enabled: bool,
    pub opacity_percent: i32,
    pub pattern: String,
    pub lines: Vec<String>,
}

pub async fn get_watermark(
    pool: &PgPool,
    caller: &Caller,
    member_label: &str,
    member_code: Option<&str>,
) -> Result<Watermark, ApiError> {
    require_reader(caller)?;
    let label = clean_label(member_label, "memberLabel is required.")?;
    let settings = repository::get_settings(pool, &caller.center_id).await?;
    Ok(Watermark {
        enabled: settings.watermark_enabled && settings.enabled,
        opacity_percent: settings.watermark_opacity_percent,
        pattern: settings.watermark_pattern.clone(),
        lines: if settings.enabled {
            watermark_lines(&settings, &label, member_code)
        } else {
            Vec::new()
        },
    })
}

// ---------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------

pub async fn list_events(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<EventRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &EVENT_STATUSES,
            "status must be open, reviewing, confirmed or dismissed.",
        )?;
    }
    repository::list_events(pool, &caller.center_id, status, limit, offset).await
}

pub async fn get_event(
    pool: &PgPool,
    caller: &Caller,
    event_id: &str,
) -> Result<EventRow, ApiError> {
    require_reader(caller)?;
    let event_id = parse_id(event_id).map_err(|_| event_not_found())?;
    repository::get_event(pool, &caller.center_id, &event_id)
        .await?
        .ok_or_else(event_not_found)
}

pub async fn create_event(
    pool: &PgPool,
    caller: &Caller,
    input: EventInput,
) -> Result<EventRow, ApiError> {
    require_manager(caller)?;
    let fields = EventFields {
        member_label: clean_label(&input.member_label, "memberLabel must be 1-160 characters.")?,
        member_code: clean_optional(
            input.member_code,
            64,
            "memberCode must be at most 64 characters.",
        )?,
        user_id: clean_uuid(input.user_id, "userId must be a UUID.")?,
        kind: clean_required_choice(
            &input.kind,
            &EVENT_KINDS,
            "kind is not a known sharing anomaly kind.",
        )?,
        severity: clean_choice(
            input.severity,
            &SEVERITIES,
            "medium",
            "severity must be low, medium or high.",
        )?,
        device_type: match input.device_type {
            None => None,
            Some(raw) => Some(clean_required_choice(
                &raw,
                &DEVICE_TYPES,
                "deviceType must be mobile, tablet or pc.",
            )?),
        },
        observed_count: clean_range(
            input.observed_count,
            1,
            1,
            1000,
            "observedCount must be between 1 and 1000.",
        )?,
        threshold_count: clean_range(
            input.threshold_count,
            1,
            1,
            1000,
            "thresholdCount must be between 1 and 1000.",
        )?,
        risk_score: 0,
        note: clean_optional(input.note, 1000, "note must be at most 1000 characters.")?,
    };
    check_member(pool, caller, fields.user_id.as_deref()).await?;
    let mut tx = pool.begin().await?;
    let event_id =
        repository::insert_event_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "account_protection.event_recorded",
        "sharing_event",
        &event_id,
        serde_json::json!({
            "kind": fields.kind,
            "severity": fields.severity,
            "observedCount": fields.observed_count,
        }),
    )
    .await?;
    tx.commit().await?;
    get_event(pool, caller, &event_id).await
}

/// Moves one case along open -> reviewing ->
/// confirmed/dismissed; confirmed and dismissed
/// are final.
pub async fn set_event_status(
    pool: &PgPool,
    caller: &Caller,
    event_id: &str,
    target: &str,
) -> Result<EventRow, ApiError> {
    require_manager(caller)?;
    let event_id = parse_id(event_id).map_err(|_| event_not_found())?;
    let mut tx = pool.begin().await?;
    let current = repository::lock_event_tx(&mut tx, &caller.center_id, &event_id)
        .await?
        .ok_or_else(event_not_found)?;
    let allowed = matches!(
        (current.as_str(), target),
        ("open", "reviewing" | "confirmed" | "dismissed")
            | ("reviewing", "confirmed" | "dismissed")
    );
    if !allowed {
        return Err(invalid_event_transition());
    }
    repository::set_event_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &event_id,
        target,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "account_protection.event_status_changed",
        "sharing_event",
        &event_id,
        serde_json::json!({ "from": current, "to": target }),
    )
    .await?;
    tx.commit().await?;
    get_event(pool, caller, &event_id).await
}

// ---------------------------------------------------------------------
// Evaluation
// ---------------------------------------------------------------------

pub async fn evaluate(
    pool: &PgPool,
    caller: &Caller,
    input: EvaluateInput,
) -> Result<Evaluation, ApiError> {
    require_manager(caller)?;
    let member_label = clean_label(&input.member_label, "memberLabel must be 1-160 characters.")?;
    let member_code = clean_optional(
        input.member_code,
        64,
        "memberCode must be at most 64 characters.",
    )?;
    let user_id = clean_uuid(input.user_id, "userId must be a UUID.")?;
    for (value, message) in [
        (
            input.active_sessions,
            "activeSessions must be between 0 and 1000.",
        ),
        (
            input.distinct_devices,
            "distinctDevices must be between 0 and 1000.",
        ),
        (
            input.distinct_locations,
            "distinctLocations must be between 0 and 1000.",
        ),
        (
            input.revoked_session_reuses,
            "revokedSessionReuses must be between 0 and 1000.",
        ),
    ] {
        clean_range(Some(value), 0, 0, 1000, message)?;
    }
    check_member(pool, caller, user_id.as_deref()).await?;
    let settings = repository::get_settings(pool, &caller.center_id).await?;
    if !settings.enabled {
        return Err(protection_disabled());
    }
    let (score, reasons) = risk_score(
        &settings,
        input.active_sessions,
        input.distinct_devices,
        input.distinct_locations,
        input.revoked_session_reuses,
    );
    // The stored threshold is a signal count;
    // scale it to the 0-100 score range at five
    // points per signal, at least 10.
    let threshold = (settings.anomaly_threshold * 5).clamp(10, 100);
    let is_anomalous = score >= threshold;
    let severity = severity_for_score(score).to_string();
    let suggested = suggested_action(&settings.enforcement_mode, score, threshold).to_string();
    let mut event = None;
    if is_anomalous && input.record_event.unwrap_or(true) {
        let kind = reasons
            .first()
            .cloned()
            .unwrap_or_else(|| "manual_report".to_string());
        let fields = EventFields {
            member_label,
            member_code,
            user_id,
            kind,
            severity: severity.clone(),
            device_type: None,
            observed_count: input.active_sessions.max(input.distinct_devices).max(1),
            threshold_count: settings.max_concurrent_sessions,
            risk_score: score,
            note: None,
        };
        let mut tx = pool.begin().await?;
        let event_id =
            repository::insert_event_tx(&mut tx, &caller.center_id, &caller.user_id, &fields)
                .await?;
        repository::audit_tx(
            &mut tx,
            &caller.center_id,
            &caller.user_id,
            "account_protection.event_evaluated",
            "sharing_event",
            &event_id,
            serde_json::json!({
                "kind": fields.kind,
                "severity": fields.severity,
                "riskScore": score,
                "reasons": reasons,
            }),
        )
        .await?;
        tx.commit().await?;
        event = Some(get_event(pool, caller, &event_id).await?);
    }
    Ok(Evaluation {
        risk_score: score,
        severity,
        is_anomalous,
        suggested_action: suggested,
        reasons,
        event,
    })
}

// ---------------------------------------------------------------------
// Enforcement actions
// ---------------------------------------------------------------------

pub async fn list_actions(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ActionRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &ACTION_STATUSES,
            "status must be recorded, applied or cancelled.",
        )?;
    }
    repository::list_actions(pool, &caller.center_id, status, limit, offset).await
}

pub async fn create_action(
    pool: &PgPool,
    caller: &Caller,
    input: ActionInput,
) -> Result<ActionRow, ApiError> {
    require_manager(caller)?;
    let fields = ActionFields {
        event_id: clean_uuid(input.event_id, "eventId must be a UUID.")?,
        member_label: clean_label(&input.member_label, "memberLabel must be 1-160 characters.")?,
        member_code: clean_optional(
            input.member_code,
            64,
            "memberCode must be at most 64 characters.",
        )?,
        user_id: clean_uuid(input.user_id, "userId must be a UUID.")?,
        action: clean_required_choice(
            &input.action,
            &ACTION_KINDS,
            "action must be warn, restrict_content, revoke_sessions or monitor.",
        )?,
        reason: clean_optional(
            input.reason,
            1000,
            "reason must be at most 1000 characters.",
        )?,
    };
    check_member(pool, caller, fields.user_id.as_deref()).await?;
    if let Some(event_id) = &fields.event_id {
        if repository::get_event(pool, &caller.center_id, event_id)
            .await?
            .is_none()
        {
            return Err(event_not_found());
        }
    }
    let mut tx = pool.begin().await?;
    let action_id =
        repository::insert_action_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "account_protection.action_recorded",
        "enforcement_action",
        &action_id,
        serde_json::json!({ "action": fields.action }),
    )
    .await?;
    tx.commit().await?;
    repository::get_action(pool, &caller.center_id, &action_id)
        .await?
        .ok_or_else(action_not_found)
}

/// Moves one action recorded -> applied or
/// cancelled; both are final. Applying only
/// stamps the registry in this slice.
pub async fn set_action_status(
    pool: &PgPool,
    caller: &Caller,
    action_id: &str,
    target: &str,
) -> Result<ActionRow, ApiError> {
    require_manager(caller)?;
    let action_id = parse_id(action_id).map_err(|_| action_not_found())?;
    let mut tx = pool.begin().await?;
    let current = repository::lock_action_tx(&mut tx, &caller.center_id, &action_id)
        .await?
        .ok_or_else(action_not_found)?;
    if current != "recorded" {
        return Err(invalid_action_transition());
    }
    repository::set_action_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &action_id,
        target,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "account_protection.action_status_changed",
        "enforcement_action",
        &action_id,
        serde_json::json!({ "from": current, "to": target }),
    )
    .await?;
    tx.commit().await?;
    repository::get_action(pool, &caller.center_id, &action_id)
        .await?
        .ok_or_else(action_not_found)
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn risk_score_counts_only_excess_signals() {
        let settings = SettingsRow::default();
        // Within caps: 3 sessions, 3 devices, one
        // location, no reuse.
        let (score, reasons) = risk_score(&settings, 3, 3, 1, 0);
        assert_eq!(score, 0);
        assert_eq!(reasons, Vec::<String>::new());
        // 2 extra sessions (30), 2 extra devices
        // (30), 2 extra locations (20), 1 reuse
        // (20) caps at 100.
        let (score, reasons) = risk_score(&settings, 5, 5, 3, 1);
        assert_eq!(score, 100);
        assert_eq!(reasons.len(), 4);
        assert_eq!(reasons[0], "concurrent_sessions");
        // Deterministic.
        assert_eq!(risk_score(&settings, 5, 5, 3, 1).0, score);
    }

    #[test]
    fn severity_and_suggestion_follow_mode() {
        assert_eq!(severity_for_score(0), "low");
        assert_eq!(severity_for_score(30), "medium");
        assert_eq!(severity_for_score(60), "high");
        assert_eq!(suggested_action("observe", 90, 25), "monitor");
        assert_eq!(suggested_action("warn", 90, 25), "warn");
        assert_eq!(suggested_action("restrict", 90, 25), "restrict_content");
        assert_eq!(suggested_action("restrict", 40, 25), "warn");
        assert_eq!(suggested_action("restrict", 10, 25), "monitor");
    }

    #[test]
    fn watermark_lines_follow_policy() {
        let settings = SettingsRow::default();
        assert_eq!(
            watermark_lines(&settings, "Nguyen Van A", Some("HV001")),
            vec![
                "Nguyen Van A · HV001".to_string(),
                "Nguyen Van A · HV001".to_string()
            ]
        );
        let corner = SettingsRow {
            watermark_pattern: "corner".to_string(),
            watermark_show_name: false,
            ..SettingsRow::default()
        };
        assert_eq!(
            watermark_lines(&corner, "Nguyen Van A", Some("HV001")),
            vec!["HV001".to_string()]
        );
        let off = SettingsRow {
            watermark_enabled: false,
            ..SettingsRow::default()
        };
        assert_eq!(
            watermark_lines(&off, "A", Some("HV001")),
            Vec::<String>::new()
        );
    }

    #[test]
    fn validation_rejects_bad_choices_and_ranges() {
        assert!(clean_required_choice("nope", &EVENT_KINDS, "bad").is_err());
        assert!(clean_range(Some(0), 1, 1, 5, "bad").is_err());
        assert!(clean_label("   ", "bad").is_err());
        assert_eq!(
            clean_optional(Some("  ".to_string()), 64, "bad").unwrap(),
            None
        );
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
        teacher_id: String,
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
        let slug = format!("account-protection-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Account Protection Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [("manager", "ACADEMIC_MANAGER"), ("teacher", "TEACHER")] {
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
            teacher_id: user_ids[1].clone(),
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, role: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec![role.to_string()],
        }
    }

    fn settings_input(mode: &str) -> SettingsInput {
        SettingsInput {
            enabled: Some(true),
            max_mobile_devices: None,
            max_tablet_devices: None,
            max_pc_devices: None,
            max_concurrent_sessions: None,
            anomaly_window_hours: None,
            anomaly_threshold: None,
            enforcement_mode: Some(mode.to_string()),
            watermark_enabled: None,
            watermark_show_name: None,
            watermark_show_code: None,
            watermark_opacity_percent: None,
            watermark_pattern: None,
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn evaluate_records_case_and_action_lifecycle() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let teacher = caller(&fixture, &fixture.teacher_id, "TEACHER");

        // A teacher is outside the reader matrix.
        let denied = get_settings(&pool, &teacher)
            .await
            .expect_err("teacher cannot read policy");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let settings = get_settings(&pool, &manager).await.expect("defaults");
        assert!(!settings.is_configured);
        assert_eq!(settings.enforcement_mode, "observe");
        let settings = update_settings(&pool, &manager, settings_input("warn"))
            .await
            .expect("update settings");
        assert!(settings.is_configured);

        // Within caps: no case recorded.
        let calm = evaluate(
            &pool,
            &manager,
            EvaluateInput {
                member_label: "Student One".to_string(),
                member_code: Some("HV001".to_string()),
                user_id: None,
                active_sessions: 2,
                distinct_devices: 2,
                distinct_locations: 1,
                revoked_session_reuses: 0,
                record_event: None,
            },
        )
        .await
        .expect("calm evaluation");
        assert!(!calm.is_anomalous);
        assert!(calm.event.is_none());

        // Far over caps: a case is recorded.
        let hot = evaluate(
            &pool,
            &manager,
            EvaluateInput {
                member_label: "Student One".to_string(),
                member_code: Some("HV001".to_string()),
                user_id: None,
                active_sessions: 6,
                distinct_devices: 6,
                distinct_locations: 3,
                revoked_session_reuses: 1,
                record_event: None,
            },
        )
        .await
        .expect("hot evaluation");
        assert!(hot.is_anomalous);
        assert_eq!(hot.suggested_action, "warn");
        let event = hot.event.expect("recorded event");
        assert_eq!(event.status, "open");
        assert_eq!(event.risk_score, 100);

        let event = set_event_status(&pool, &manager, &event.id, "reviewing")
            .await
            .expect("review");
        let event = set_event_status(&pool, &manager, &event.id, "confirmed")
            .await
            .expect("confirm");
        let invalid = set_event_status(&pool, &manager, &event.id, "dismissed")
            .await
            .expect_err("confirmed is final");
        assert_eq!(invalid.code, "SHARING_EVENT_INVALID_TRANSITION");

        let action = create_action(
            &pool,
            &manager,
            ActionInput {
                event_id: Some(event.id.clone()),
                member_label: "Student One".to_string(),
                member_code: Some("HV001".to_string()),
                user_id: None,
                action: "warn".to_string(),
                reason: None,
            },
        )
        .await
        .expect("create action");
        let action = set_action_status(&pool, &manager, &action.id, "applied")
            .await
            .expect("apply action");
        assert_eq!(action.status, "applied");
        assert!(action.applied_at.is_some());

        let summary = summary(&pool, &manager).await.expect("summary");
        assert_eq!(summary.events_total, 1);
        assert_eq!(summary.events_confirmed, 1);
        assert_eq!(summary.actions_applied, 1);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn other_center_is_isolated_and_member_checked() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let other_manager = caller(&other, &other.manager_id, "ACADEMIC_MANAGER");

        let event = create_event(
            &pool,
            &manager,
            EventInput {
                member_label: "Student Two".to_string(),
                member_code: None,
                user_id: None,
                kind: "manual_report".to_string(),
                severity: Some("high".to_string()),
                device_type: Some("mobile".to_string()),
                observed_count: Some(4),
                threshold_count: Some(1),
                note: None,
            },
        )
        .await
        .expect("create event");

        let hidden = get_event(&pool, &other_manager, &event.id)
            .await
            .expect_err("other center cannot see the case");
        assert_eq!(hidden.code, "SHARING_EVENT_NOT_FOUND");

        // Linking an account of another center is
        // rejected.
        let foreign = create_event(
            &pool,
            &manager,
            EventInput {
                member_label: "Student Three".to_string(),
                member_code: None,
                user_id: Some(other.teacher_id.clone()),
                kind: "many_devices".to_string(),
                severity: None,
                device_type: None,
                observed_count: None,
                threshold_count: None,
                note: None,
            },
        )
        .await
        .expect_err("foreign account rejected");
        assert_eq!(foreign.code, "SHARING_MEMBER_NOT_FOUND");
    }
}
