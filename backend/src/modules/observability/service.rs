//! Service layer for the observability
//! registry (feature 83): metric definitions
//! with warn/critical thresholds, samples
//! recorded through the API and alert incidents
//! that breaching samples open or dedupe into.
//! Handlers authenticate and check the
//! permission; this layer re-checks the matrix
//! role from the caller's roles, so a custom
//! role holding a permission alone reaches
//! nothing.
//!
//! Boundary: this is the in-center registry.
//! The process-level Prometheus text endpoint
//! (`GET /metrics`), the `/health` probes and
//! the audit log stay the platform signals;
//! nothing here scrapes them, calls an external
//! observability service or sends an alert
//! anywhere. A sample source only states where
//! the recorded value came from.
//!
//! Assumptions pending the owner's word: the
//! metric kinds, sample sources, threshold
//! direction semantics (breach at or beyond
//! the threshold), severity only escalating
//! while an incident is live, the incident
//! lifecycle and the roles.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::observability::repository::{
    self, IncidentRow, MetricFields, MetricRow, SampleRow, SummaryRow,
};

pub const METRIC_KINDS: [&str; 3] = ["gauge", "counter", "histogram"];
pub const DIRECTIONS: [&str; 2] = ["above", "below"];
pub const SAMPLE_SOURCES: [&str; 4] = ["manual", "health", "metrics_endpoint", "import"];
pub const INCIDENT_STATUSES: [&str; 3] = ["open", "acknowledged", "resolved"];
pub const SEVERITIES: [&str; 2] = ["warning", "critical"];

/// Roles that may read the registry.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage definitions, record
/// samples and work incidents.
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

fn metric_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "OBSERVABILITY_METRIC_NOT_FOUND",
        "The requested observability metric does not exist.",
    )
}

fn incident_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "OBSERVABILITY_INCIDENT_NOT_FOUND",
        "The requested alert incident does not exist.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "OBSERVABILITY_INVALID_TRANSITION",
        "The metric or incident cannot move to that state from its current state.",
    )
}

fn slug_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "OBSERVABILITY_SLUG_ALREADY_EXISTS",
        "Another metric of this center already uses that slug.",
    )
}

fn metric_disabled() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "OBSERVABILITY_METRIC_DISABLED",
        "The metric is disabled; enable it before recording samples.",
    )
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

/// One metric definition stated by staff.
pub struct MetricInput {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: Option<String>,
    pub unit: Option<String>,
    pub warn_threshold: Option<f64>,
    pub critical_threshold: Option<f64>,
    pub direction: Option<String>,
    pub enabled: Option<bool>,
}

/// One sample recorded through the API.
pub struct SampleInput {
    pub value: f64,
    pub source: Option<String>,
}

/// Result of recording one sample: the sample,
/// the live incident it opened or folded into
/// (when it breached) and whether that incident
/// is new.
#[derive(Debug)]
pub struct RecordedSample {
    pub sample: SampleRow,
    pub incident: Option<IncidentRow>,
    pub incident_created: bool,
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

fn parse_id(value: &str) -> Result<String, ApiError> {
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation("The id must be a UUID."))
    }
}

/// Metric slugs are stable machine names:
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

/// Thresholds are finite when stated, and the
/// critical threshold must sit further in the
/// breach direction than the warn threshold.
pub fn clean_thresholds(
    direction: &str,
    warn: Option<f64>,
    critical: Option<f64>,
) -> Result<(Option<f64>, Option<f64>), ApiError> {
    for threshold in [warn, critical].into_iter().flatten() {
        if !threshold.is_finite() {
            return Err(ApiError::validation("thresholds must be finite numbers."));
        }
    }
    if let (Some(warn), Some(critical)) = (warn, critical) {
        let ordered = if direction == "below" {
            warn > critical
        } else {
            warn < critical
        };
        if !ordered {
            return Err(ApiError::validation(
                "criticalThreshold must sit further in the breach direction than warnThreshold.",
            ));
        }
    }
    Ok((warn, critical))
}

/// The severity one value breaches at, if any:
/// at or beyond the critical threshold is
/// critical, else at or beyond the warn
/// threshold is warning. A metric without
/// thresholds never breaches.
pub fn breach_severity(
    direction: &str,
    warn: Option<f64>,
    critical: Option<f64>,
    value: f64,
) -> Option<&'static str> {
    let beyond = |threshold: f64| {
        if direction == "below" {
            value <= threshold
        } else {
            value >= threshold
        }
    };
    if critical.is_some_and(beyond) {
        Some("critical")
    } else if warn.is_some_and(beyond) {
        Some("warning")
    } else {
        None
    }
}

async fn validate_metric_fields(
    pool: &PgPool,
    caller: &Caller,
    input: MetricInput,
    except_id: Option<&str>,
) -> Result<MetricFields, ApiError> {
    let slug = clean_slug(&input.slug)?;
    if repository::slug_taken(pool, &caller.center_id, &slug, except_id).await? {
        return Err(slug_already_exists());
    }
    let direction = clean_choice(
        input.direction,
        &DIRECTIONS,
        "above",
        "direction must be above or below.",
    )?;
    let (warn_threshold, critical_threshold) =
        clean_thresholds(&direction, input.warn_threshold, input.critical_threshold)?;
    Ok(MetricFields {
        slug,
        name: clean_label(&input.name, 160, "name must be 1-160 characters.")?,
        description: clean_optional(
            input.description,
            500,
            "description must be at most 500 characters.",
        )?,
        kind: clean_choice(
            input.kind,
            &METRIC_KINDS,
            "gauge",
            "kind must be gauge, counter or histogram.",
        )?,
        unit: clean_optional(input.unit, 32, "unit must be at most 32 characters.")?,
        warn_threshold,
        critical_threshold,
        direction,
        enabled: input.enabled.unwrap_or(true),
    })
}

// ---------------------------------------------------------------------
// Metrics
// ---------------------------------------------------------------------

pub async fn list_metrics(
    pool: &PgPool,
    caller: &Caller,
    enabled: Option<bool>,
    kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MetricRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(kind) = kind {
        clean_required_choice(
            kind,
            &METRIC_KINDS,
            "kind must be gauge, counter or histogram.",
        )?;
    }
    repository::list_metrics(pool, &caller.center_id, enabled, kind, limit, offset).await
}

pub async fn get_metric(
    pool: &PgPool,
    caller: &Caller,
    metric_id: &str,
) -> Result<MetricRow, ApiError> {
    require_reader(caller)?;
    let metric_id = parse_id(metric_id).map_err(|_| metric_not_found())?;
    repository::get_metric(pool, &caller.center_id, &metric_id)
        .await?
        .ok_or_else(metric_not_found)
}

pub async fn create_metric(
    pool: &PgPool,
    caller: &Caller,
    input: MetricInput,
) -> Result<MetricRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_metric_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let metric_id =
        repository::insert_metric_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "observability.metric_created",
        "observability_metric",
        &metric_id,
        serde_json::json!({
            "kind": fields.kind,
            "direction": fields.direction,
            "enabled": fields.enabled,
            "hasWarnThreshold": fields.warn_threshold.is_some(),
            "hasCriticalThreshold": fields.critical_threshold.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_metric(pool, caller, &metric_id).await
}

pub async fn update_metric(
    pool: &PgPool,
    caller: &Caller,
    metric_id: &str,
    input: MetricInput,
) -> Result<MetricRow, ApiError> {
    require_manager(caller)?;
    let metric_id = parse_id(metric_id).map_err(|_| metric_not_found())?;
    if repository::get_metric(pool, &caller.center_id, &metric_id)
        .await?
        .is_none()
    {
        return Err(metric_not_found());
    }
    let fields = validate_metric_fields(pool, caller, input, Some(&metric_id)).await?;
    let mut tx = pool.begin().await?;
    repository::update_metric_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &metric_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "observability.metric_updated",
        "observability_metric",
        &metric_id,
        serde_json::json!({
            "kind": fields.kind,
            "direction": fields.direction,
            "enabled": fields.enabled,
            "hasWarnThreshold": fields.warn_threshold.is_some(),
            "hasCriticalThreshold": fields.critical_threshold.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_metric(pool, caller, &metric_id).await
}

/// Enables or disables one metric; recording
/// samples requires an enabled metric, while
/// live incidents stay workable either way.
pub async fn set_metric_enabled(
    pool: &PgPool,
    caller: &Caller,
    metric_id: &str,
    enabled: bool,
) -> Result<MetricRow, ApiError> {
    require_manager(caller)?;
    let metric_id = parse_id(metric_id).map_err(|_| metric_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_metric_tx(&mut tx, &caller.center_id, &metric_id)
        .await?
        .ok_or_else(metric_not_found)?;
    if locked.enabled == enabled {
        return Err(invalid_transition());
    }
    repository::set_metric_enabled_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &metric_id,
        enabled,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        if enabled {
            "observability.metric_enabled"
        } else {
            "observability.metric_disabled"
        },
        "observability_metric",
        &metric_id,
        serde_json::json!({ "kind": locked.kind, "enabled": enabled }),
    )
    .await?;
    tx.commit().await?;
    get_metric(pool, caller, &metric_id).await
}

/// Soft-deletes one disabled metric with no
/// live incident; samples and resolved
/// incidents stay as history.
pub async fn delete_metric(
    pool: &PgPool,
    caller: &Caller,
    metric_id: &str,
) -> Result<MetricRow, ApiError> {
    require_manager(caller)?;
    let metric_id = parse_id(metric_id).map_err(|_| metric_not_found())?;
    let metric = get_metric(pool, caller, &metric_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_metric_tx(&mut tx, &caller.center_id, &metric_id)
        .await?
        .ok_or_else(metric_not_found)?;
    if locked.enabled
        || repository::live_incidents_tx(&mut tx, &caller.center_id, &metric_id).await? > 0
    {
        return Err(invalid_transition());
    }
    repository::delete_metric_tx(&mut tx, &caller.center_id, &caller.user_id, &metric_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "observability.metric_deleted",
        "observability_metric",
        &metric_id,
        serde_json::json!({ "kind": locked.kind, "enabled": locked.enabled }),
    )
    .await?;
    tx.commit().await?;
    Ok(metric)
}

// ---------------------------------------------------------------------
// Samples
// ---------------------------------------------------------------------

pub async fn list_samples(
    pool: &PgPool,
    caller: &Caller,
    metric_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SampleRow>, i64), ApiError> {
    require_reader(caller)?;
    let metric = get_metric(pool, caller, metric_id).await?;
    repository::list_samples(pool, &caller.center_id, &metric.id, limit, offset).await
}

/// Records one sample on an enabled metric. A
/// breaching value opens an incident, or folds
/// into the metric's live incident (breach
/// count grows, severity only escalates), all
/// in the same transaction as the audit rows.
pub async fn record_sample(
    pool: &PgPool,
    caller: &Caller,
    metric_id: &str,
    input: SampleInput,
) -> Result<RecordedSample, ApiError> {
    require_manager(caller)?;
    if !input.value.is_finite() {
        return Err(ApiError::validation("value must be a finite number."));
    }
    let source = clean_choice(
        input.source,
        &SAMPLE_SOURCES,
        "manual",
        "source must be manual, health, metrics_endpoint or import.",
    )?;
    let metric_id = parse_id(metric_id).map_err(|_| metric_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_metric_tx(&mut tx, &caller.center_id, &metric_id)
        .await?
        .ok_or_else(metric_not_found)?;
    if !locked.enabled {
        return Err(metric_disabled());
    }
    let sample_id = repository::insert_sample_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &metric_id,
        input.value,
        &source,
    )
    .await?;
    let severity = breach_severity(
        &locked.direction,
        locked.warn_threshold,
        locked.critical_threshold,
        input.value,
    );
    let mut incident_id: Option<String> = None;
    let mut incident_created = false;
    if let Some(severity) = severity {
        let live =
            repository::lock_live_incident_tx(&mut tx, &caller.center_id, &metric_id).await?;
        match live {
            Some(live) => {
                repository::touch_incident_tx(
                    &mut tx,
                    &caller.center_id,
                    &caller.user_id,
                    &live.id,
                    &sample_id,
                    severity,
                    input.value,
                )
                .await?;
                repository::audit_tx(
                    &mut tx,
                    &caller.center_id,
                    &caller.user_id,
                    "observability.incident_breached",
                    "observability_incident",
                    &live.id,
                    serde_json::json!({
                        "severity": severity,
                        "status": live.status,
                        "source": source,
                        "breachCount": live.breach_count + 1,
                    }),
                )
                .await?;
                incident_id = Some(live.id);
            }
            None => {
                let new_id = repository::insert_incident_tx(
                    &mut tx,
                    &caller.center_id,
                    &caller.user_id,
                    &metric_id,
                    &sample_id,
                    severity,
                    input.value,
                )
                .await?;
                repository::audit_tx(
                    &mut tx,
                    &caller.center_id,
                    &caller.user_id,
                    "observability.incident_opened",
                    "observability_incident",
                    &new_id,
                    serde_json::json!({
                        "severity": severity,
                        "status": "open",
                        "source": source,
                        "breachCount": 1,
                    }),
                )
                .await?;
                incident_id = Some(new_id);
                incident_created = true;
            }
        }
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "observability.sample_recorded",
        "observability_sample",
        &sample_id,
        serde_json::json!({
            "kind": locked.kind,
            "source": source,
            "breached": severity.is_some(),
            "severity": severity,
        }),
    )
    .await?;
    tx.commit().await?;
    let sample = repository::get_sample(pool, &caller.center_id, &sample_id)
        .await?
        .ok_or_else(metric_not_found)?;
    let incident = match incident_id {
        Some(id) => repository::get_incident(pool, &caller.center_id, &id).await?,
        None => None,
    };
    Ok(RecordedSample {
        sample,
        incident,
        incident_created,
    })
}

// ---------------------------------------------------------------------
// Incidents
// ---------------------------------------------------------------------

pub async fn list_incidents(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    severity: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<IncidentRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &INCIDENT_STATUSES,
            "status must be open, acknowledged or resolved.",
        )?;
    }
    if let Some(severity) = severity {
        clean_required_choice(
            severity,
            &SEVERITIES,
            "severity must be warning or critical.",
        )?;
    }
    repository::list_incidents(pool, &caller.center_id, status, severity, limit, offset).await
}

pub async fn get_incident(
    pool: &PgPool,
    caller: &Caller,
    incident_id: &str,
) -> Result<IncidentRow, ApiError> {
    require_reader(caller)?;
    let incident_id = parse_id(incident_id).map_err(|_| incident_not_found())?;
    repository::get_incident(pool, &caller.center_id, &incident_id)
        .await?
        .ok_or_else(incident_not_found)
}

/// Moves one incident open -> acknowledged ->
/// resolved; resolving straight from open is
/// allowed, resolved is final.
pub async fn set_incident_status(
    pool: &PgPool,
    caller: &Caller,
    incident_id: &str,
    target: &str,
) -> Result<IncidentRow, ApiError> {
    require_manager(caller)?;
    let incident_id = parse_id(incident_id).map_err(|_| incident_not_found())?;
    let mut tx = pool.begin().await?;
    let (current, severity) =
        repository::lock_incident_tx(&mut tx, &caller.center_id, &incident_id)
            .await?
            .ok_or_else(incident_not_found)?;
    let allowed = matches!(
        (current.as_str(), target),
        ("open", "acknowledged") | ("open", "resolved") | ("acknowledged", "resolved")
    );
    if !allowed {
        return Err(invalid_transition());
    }
    repository::set_incident_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &incident_id,
        target,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        if target == "acknowledged" {
            "observability.incident_acknowledged"
        } else {
            "observability.incident_resolved"
        },
        "observability_incident",
        &incident_id,
        serde_json::json!({
            "severity": severity,
            "from": current,
            "to": target,
        }),
    )
    .await?;
    tx.commit().await?;
    get_incident(pool, caller, &incident_id).await
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_validation() {
        assert_eq!(
            clean_slug(" Http_Requests_Total ").unwrap(),
            "http_requests_total"
        );
        assert_eq!(clean_slug("db-pool-idle").unwrap(), "db-pool-idle");
        assert!(clean_slug("_private").is_err());
        assert!(clean_slug("trailing_").is_err());
        assert!(clean_slug("có dấu").is_err());
        assert!(clean_slug("x").is_err());
    }

    #[test]
    fn threshold_ordering_follows_direction() {
        assert_eq!(
            clean_thresholds("above", Some(80.0), Some(95.0)).unwrap(),
            (Some(80.0), Some(95.0))
        );
        assert!(clean_thresholds("above", Some(95.0), Some(80.0)).is_err());
        assert!(clean_thresholds("above", Some(80.0), Some(80.0)).is_err());
        assert_eq!(
            clean_thresholds("below", Some(20.0), Some(5.0)).unwrap(),
            (Some(20.0), Some(5.0))
        );
        assert!(clean_thresholds("below", Some(5.0), Some(20.0)).is_err());
        assert!(clean_thresholds("above", Some(f64::NAN), None).is_err());
        assert_eq!(
            clean_thresholds("above", None, Some(95.0)).unwrap(),
            (None, Some(95.0))
        );
    }

    #[test]
    fn breach_severity_at_or_beyond_threshold() {
        // Above: warn at 80, critical at 95.
        assert_eq!(breach_severity("above", Some(80.0), Some(95.0), 79.9), None);
        assert_eq!(
            breach_severity("above", Some(80.0), Some(95.0), 80.0),
            Some("warning")
        );
        assert_eq!(
            breach_severity("above", Some(80.0), Some(95.0), 94.9),
            Some("warning")
        );
        assert_eq!(
            breach_severity("above", Some(80.0), Some(95.0), 95.0),
            Some("critical")
        );
        // Below: warn at 20, critical at 5.
        assert_eq!(breach_severity("below", Some(20.0), Some(5.0), 20.1), None);
        assert_eq!(
            breach_severity("below", Some(20.0), Some(5.0), 20.0),
            Some("warning")
        );
        assert_eq!(
            breach_severity("below", Some(20.0), Some(5.0), 5.0),
            Some("critical")
        );
        // No thresholds never breaches; one
        // threshold breaches at its own severity.
        assert_eq!(breach_severity("above", None, None, 1e9), None);
        assert_eq!(
            breach_severity("above", None, Some(10.0), 10.0),
            Some("critical")
        );
        assert_eq!(
            breach_severity("below", Some(10.0), None, 0.0),
            Some("warning")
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
        let slug = format!("observability-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Observability Test', $1) RETURNING id::text",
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

    fn metric_input(slug: &str) -> MetricInput {
        MetricInput {
            slug: slug.to_string(),
            name: "HTTP error rate".to_string(),
            description: None,
            kind: Some("gauge".to_string()),
            unit: Some("percent".to_string()),
            warn_threshold: Some(5.0),
            critical_threshold: Some(10.0),
            direction: Some("above".to_string()),
            enabled: None,
        }
    }

    fn sample(value: f64) -> SampleInput {
        SampleInput {
            value,
            source: Some("manual".to_string()),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn breach_opens_dedupes_escalates_and_resolves() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // Coordinators read but never manage.
        let denied = create_metric(&pool, &coordinator, metric_input("http_error_rate"))
            .await
            .expect_err("coordinator cannot manage metrics");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let metric = create_metric(&pool, &manager, metric_input("http_error_rate"))
            .await
            .expect("create metric");
        assert!(metric.enabled);
        let duplicate = create_metric(&pool, &manager, metric_input("http_error_rate"))
            .await
            .expect_err("duplicate slug rejected");
        assert_eq!(duplicate.code, "OBSERVABILITY_SLUG_ALREADY_EXISTS");

        // A calm sample records without incident.
        let calm = record_sample(&pool, &manager, &metric.id, sample(2.0))
            .await
            .expect("record calm sample");
        assert!(calm.incident.is_none());
        assert!(!calm.incident_created);

        // A warning breach opens an incident.
        let warning = record_sample(&pool, &manager, &metric.id, sample(6.0))
            .await
            .expect("record warning sample");
        assert!(warning.incident_created);
        let incident = warning.incident.expect("incident opened");
        assert_eq!(incident.severity, "warning");
        assert_eq!(incident.status, "open");
        assert_eq!(incident.breach_count, 1);

        // A critical breach dedupes into the same
        // incident and escalates its severity.
        let critical = record_sample(&pool, &manager, &metric.id, sample(12.0))
            .await
            .expect("record critical sample");
        assert!(!critical.incident_created);
        let incident = critical.incident.expect("incident deduped");
        assert_eq!(incident.severity, "critical");
        assert_eq!(incident.breach_count, 2);
        assert_eq!(incident.first_value, 6.0);
        assert_eq!(incident.last_value, 12.0);

        // Lifecycle: open -> acknowledged ->
        // resolved; resolved is final.
        let incident = set_incident_status(&pool, &manager, &incident.id, "acknowledged")
            .await
            .expect("acknowledge incident");
        assert!(incident.acknowledged_at.is_some());
        let incident = set_incident_status(&pool, &manager, &incident.id, "resolved")
            .await
            .expect("resolve incident");
        assert!(incident.resolved_at.is_some());
        let invalid = set_incident_status(&pool, &manager, &incident.id, "acknowledged")
            .await
            .expect_err("resolved is final");
        assert_eq!(invalid.code, "OBSERVABILITY_INVALID_TRANSITION");

        // After resolution a new breach opens a
        // fresh incident.
        let again = record_sample(&pool, &manager, &metric.id, sample(7.0))
            .await
            .expect("record new breach");
        assert!(again.incident_created);
        let fresh = again.incident.expect("fresh incident");
        assert_ne!(fresh.id, incident.id);
        assert_eq!(fresh.severity, "warning");

        // Disabling stops recording but the live
        // incident stays workable; deletion needs
        // disabled plus no live incident.
        let metric = set_metric_enabled(&pool, &manager, &metric.id, false)
            .await
            .expect("disable metric");
        assert!(!metric.enabled);
        let blocked = record_sample(&pool, &manager, &metric.id, sample(1.0))
            .await
            .expect_err("disabled metric rejects samples");
        assert_eq!(blocked.code, "OBSERVABILITY_METRIC_DISABLED");
        let blocked = delete_metric(&pool, &manager, &metric.id)
            .await
            .expect_err("live incident blocks deletion");
        assert_eq!(blocked.code, "OBSERVABILITY_INVALID_TRANSITION");
        set_incident_status(&pool, &manager, &fresh.id, "resolved")
            .await
            .expect("resolve fresh incident");
        delete_metric(&pool, &manager, &metric.id)
            .await
            .expect("delete disabled metric");
        let gone = get_metric(&pool, &manager, &metric.id)
            .await
            .expect_err("deleted metric hidden");
        assert_eq!(gone.code, "OBSERVABILITY_METRIC_NOT_FOUND");

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.metrics_total, 0);
        assert_eq!(summary.samples_total, 4);
        assert_eq!(summary.incidents_resolved, 2);
        assert_eq!(summary.incidents_open, 0);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn other_center_is_isolated() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let other_manager = caller(&other, &other.manager_id, "ACADEMIC_MANAGER");

        let metric = create_metric(&pool, &manager, metric_input("http_error_rate"))
            .await
            .expect("create metric");
        let recorded = record_sample(&pool, &manager, &metric.id, sample(20.0))
            .await
            .expect("record breach");
        let incident = recorded.incident.expect("incident opened");

        let hidden = get_metric(&pool, &other_manager, &metric.id)
            .await
            .expect_err("other center cannot see the metric");
        assert_eq!(hidden.code, "OBSERVABILITY_METRIC_NOT_FOUND");
        let hidden = get_incident(&pool, &other_manager, &incident.id)
            .await
            .expect_err("other center cannot see the incident");
        assert_eq!(hidden.code, "OBSERVABILITY_INCIDENT_NOT_FOUND");

        // The same slug is free in the other
        // center.
        create_metric(&pool, &other_manager, metric_input("http_error_rate"))
            .await
            .expect("same slug in other center");
    }
}
