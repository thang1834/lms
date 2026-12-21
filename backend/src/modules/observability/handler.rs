//! HTTP handlers for the observability
//! registry (feature 83): managers state metric
//! definitions and thresholds, record samples
//! and work the alert incidents breaching
//! samples raise; coordinators read. The
//! service layer owns validation, breach
//! evaluation and lifecycles; these handlers
//! authenticate, check the permission plus a
//! matrix role and center scope, and map DTOs.
//!
//! RBAC: `observability:read` for
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`; `observability:manage`
//! for `SUPER_ADMIN` and `ACADEMIC_MANAGER`.
//! This registry complements the process-level
//! `/metrics` endpoint, the `/health` probes
//! and the audit log; no external
//! observability service is called and no
//! alert is sent anywhere. Audit rows carry
//! kinds, statuses and counts only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::observability::repository::{IncidentRow, MetricRow, SampleRow, SummaryRow};
use crate::modules::observability::service::{self, Caller, MetricInput, SampleInput};

/// Roles that may read the registry; the
/// service narrows management writes to
/// `SUPER_ADMIN` and `ACADEMIC_MANAGER`.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One metric definition of the center.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ObservabilityMetric {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    /// `gauge`, `counter` or `histogram`.
    pub kind: String,
    pub unit: Option<String>,
    pub warn_threshold: Option<f64>,
    pub critical_threshold: Option<f64>,
    /// `above` breaches at or over the
    /// threshold, `below` at or under it.
    pub direction: String,
    pub enabled: bool,
    pub samples_total: i64,
    pub live_incidents: i64,
    pub latest_value: Option<f64>,
    pub latest_sample_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<MetricRow> for ObservabilityMetric {
    fn from(row: MetricRow) -> Self {
        Self {
            id: row.id,
            slug: row.slug,
            name: row.name,
            description: row.description,
            kind: row.kind,
            unit: row.unit,
            warn_threshold: row.warn_threshold,
            critical_threshold: row.critical_threshold,
            direction: row.direction,
            enabled: row.enabled,
            samples_total: row.samples_total,
            live_incidents: row.live_incidents,
            latest_value: row.latest_value,
            latest_sample_at: row.latest_sample_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one metric definition.
/// The critical threshold must sit further in
/// the breach direction than the warn
/// threshold; either may be omitted.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ObservabilityMetricRequest {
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

impl From<ObservabilityMetricRequest> for MetricInput {
    fn from(request: ObservabilityMetricRequest) -> Self {
        Self {
            slug: request.slug,
            name: request.name,
            description: request.description,
            kind: request.kind,
            unit: request.unit,
            warn_threshold: request.warn_threshold,
            critical_threshold: request.critical_threshold,
            direction: request.direction,
            enabled: request.enabled,
        }
    }
}

/// One recorded metric sample.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ObservabilitySample {
    pub id: String,
    pub metric_id: String,
    pub metric_slug: Option<String>,
    pub value: f64,
    /// `manual`, `health`, `metrics_endpoint`
    /// or `import`: where the value came from.
    pub source: String,
    pub recorded_at: String,
    pub recorded_by_name: Option<String>,
    pub created_at: String,
}

impl From<SampleRow> for ObservabilitySample {
    fn from(row: SampleRow) -> Self {
        Self {
            id: row.id,
            metric_id: row.metric_id,
            metric_slug: row.metric_slug,
            value: row.value,
            source: row.source,
            recorded_at: row.recorded_at,
            recorded_by_name: row.recorded_by_name,
            created_at: row.created_at,
        }
    }
}

/// Record one sample on a metric.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ObservabilitySampleRequest {
    pub value: f64,
    pub source: Option<String>,
}

/// One alert incident raised by breaching
/// samples of a metric.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ObservabilityIncident {
    pub id: String,
    pub metric_id: String,
    pub metric_slug: Option<String>,
    pub metric_name: Option<String>,
    /// `warning` or `critical`; only escalates
    /// while the incident is live.
    pub severity: String,
    /// `open`, `acknowledged` or `resolved`.
    pub status: String,
    pub breach_count: i32,
    pub first_value: f64,
    pub last_value: f64,
    pub opened_at: String,
    pub last_breached_at: String,
    pub acknowledged_at: Option<String>,
    pub acknowledged_by_name: Option<String>,
    pub resolved_at: Option<String>,
    pub resolved_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<IncidentRow> for ObservabilityIncident {
    fn from(row: IncidentRow) -> Self {
        Self {
            id: row.id,
            metric_id: row.metric_id,
            metric_slug: row.metric_slug,
            metric_name: row.metric_name,
            severity: row.severity,
            status: row.status,
            breach_count: row.breach_count,
            first_value: row.first_value,
            last_value: row.last_value,
            opened_at: row.opened_at,
            last_breached_at: row.last_breached_at,
            acknowledged_at: row.acknowledged_at,
            acknowledged_by_name: row.acknowledged_by_name,
            resolved_at: row.resolved_at,
            resolved_by_name: row.resolved_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Answer of recording one sample: the sample
/// plus the live incident it opened or folded
/// into when it breached a threshold.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordedObservabilitySample {
    pub sample: ObservabilitySample,
    pub incident: Option<ObservabilityIncident>,
    /// True when this sample opened the
    /// incident, false when it deduped into a
    /// live one or did not breach.
    pub incident_created: bool,
}

/// Registry counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ObservabilitySummary {
    pub metrics_total: i64,
    pub metrics_enabled: i64,
    pub metrics_disabled: i64,
    pub samples_total: i64,
    pub incidents_open: i64,
    pub incidents_acknowledged: i64,
    pub incidents_resolved: i64,
    pub incidents_critical_live: i64,
    pub latest_sample_at: Option<String>,
    pub latest_incident_at: Option<String>,
}

impl From<SummaryRow> for ObservabilitySummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            metrics_total: row.metrics_total,
            metrics_enabled: row.metrics_enabled,
            metrics_disabled: row.metrics_disabled,
            samples_total: row.samples_total,
            incidents_open: row.incidents_open,
            incidents_acknowledged: row.incidents_acknowledged,
            incidents_resolved: row.incidents_resolved,
            incidents_critical_live: row.incidents_critical_live,
            latest_sample_at: row.latest_sample_at,
            latest_incident_at: row.latest_incident_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct MetricListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub enabled: Option<bool>,
    pub kind: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct SampleListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct IncidentListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub severity: Option<String>,
}

// ---------------------------------------------------------------------
// Authorization
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

/// Permission plus matrix role plus center scope:
/// the permission alone (custom role) reaches
/// nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<Caller, ApiError> {
    let authorized: Authorized = rbac::require_permission(state, headers, permission).await?;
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
        .any(|role| READER_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        user_id: authorized.user_id().to_string(),
        center_id,
        roles,
    })
}

// ---------------------------------------------------------------------
// Metrics
// ---------------------------------------------------------------------

/// `GET /api/v1/observability/metrics`.
#[utoipa::path(
    get,
    path = "/api/v1/observability/metrics",
    tag = "observability",
    description = "List metric definitions, enabled first then by slug, optionally filtered by enabled flag and kind. Requires permission observability:read.",
    params(MetricListQuery),
    responses((status = 200, description = "Metric page", body = Envelope<Vec<ObservabilityMetric>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_metrics(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<MetricListQuery>,
) -> Result<Json<Envelope<Vec<ObservabilityMetric>>>, ApiError> {
    let caller = authorize(&state, &headers, "observability:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (metrics, total) = service::list_metrics(
        &state.pool,
        &caller,
        query.enabled,
        query.kind.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        metrics.into_iter().map(ObservabilityMetric::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/observability/metrics`.
#[utoipa::path(
    post,
    path = "/api/v1/observability/metrics",
    tag = "observability",
    description = "Create one metric definition with optional warn/critical thresholds. A taken slug answers 409 OBSERVABILITY_SLUG_ALREADY_EXISTS. Requires permission observability:manage.",
    request_body = ObservabilityMetricRequest,
    responses((status = 201, description = "Created metric", body = Envelope<ObservabilityMetric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_metric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ObservabilityMetricRequest>,
) -> Result<(StatusCode, Json<Envelope<ObservabilityMetric>>), ApiError> {
    let caller = authorize(&state, &headers, "observability:manage").await?;
    let metric = service::create_metric(&state.pool, &caller, MetricInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(ObservabilityMetric::from(metric)),
    ))
}

/// `GET /api/v1/observability/metrics/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/observability/metrics/{id}",
    tag = "observability",
    description = "Get one metric definition; another center metric answers OBSERVABILITY_METRIC_NOT_FOUND. Requires permission observability:read.",
    params(("id" = String, Path, description = "Metric id")),
    responses((status = 200, description = "Metric", body = Envelope<ObservabilityMetric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_metric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(metric_id): Path<String>,
) -> Result<Json<Envelope<ObservabilityMetric>>, ApiError> {
    let caller = authorize(&state, &headers, "observability:read").await?;
    let metric = service::get_metric(&state.pool, &caller, &metric_id).await?;
    Ok(Envelope::ok(ObservabilityMetric::from(metric)))
}

/// `PUT /api/v1/observability/metrics/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/observability/metrics/{id}",
    tag = "observability",
    description = "Replace one metric definition. Requires permission observability:manage.",
    params(("id" = String, Path, description = "Metric id")),
    request_body = ObservabilityMetricRequest,
    responses((status = 200, description = "Updated metric", body = Envelope<ObservabilityMetric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_metric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(metric_id): Path<String>,
    Json(request): Json<ObservabilityMetricRequest>,
) -> Result<Json<Envelope<ObservabilityMetric>>, ApiError> {
    let caller = authorize(&state, &headers, "observability:manage").await?;
    let metric =
        service::update_metric(&state.pool, &caller, &metric_id, MetricInput::from(request))
            .await?;
    Ok(Envelope::ok(ObservabilityMetric::from(metric)))
}

/// `POST /api/v1/observability/metrics/{id}/enable`.
#[utoipa::path(
    post,
    path = "/api/v1/observability/metrics/{id}/enable",
    tag = "observability",
    description = "Enable one disabled metric so samples can be recorded again. Other states answer 422 OBSERVABILITY_INVALID_TRANSITION. Requires permission observability:manage.",
    params(("id" = String, Path, description = "Metric id")),
    responses((status = 200, description = "Updated metric", body = Envelope<ObservabilityMetric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn enable_metric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(metric_id): Path<String>,
) -> Result<Json<Envelope<ObservabilityMetric>>, ApiError> {
    let caller = authorize(&state, &headers, "observability:manage").await?;
    let metric = service::set_metric_enabled(&state.pool, &caller, &metric_id, "enabled").await?;
    Ok(Envelope::ok(ObservabilityMetric::from(metric)))
}

/// `POST /api/v1/observability/metrics/{id}/disable`.
#[utoipa::path(
    post,
    path = "/api/v1/observability/metrics/{id}/disable",
    tag = "observability",
    description = "Disable one enabled metric; recording samples then answers 422 OBSERVABILITY_METRIC_DISABLED while live incidents stay workable. Other states answer 422 OBSERVABILITY_INVALID_TRANSITION. Requires permission observability:manage.",
    params(("id" = String, Path, description = "Metric id")),
    responses((status = 200, description = "Updated metric", body = Envelope<ObservabilityMetric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn disable_metric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(metric_id): Path<String>,
) -> Result<Json<Envelope<ObservabilityMetric>>, ApiError> {
    let caller = authorize(&state, &headers, "observability:manage").await?;
    let metric = service::set_metric_enabled(&state.pool, &caller, &metric_id, "disabled").await?;
    Ok(Envelope::ok(ObservabilityMetric::from(metric)))
}

/// `DELETE /api/v1/observability/metrics/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/observability/metrics/{id}",
    tag = "observability",
    description = "Soft-delete one disabled metric with no live incident; samples and resolved incidents stay as history. Requires permission observability:manage.",
    params(("id" = String, Path, description = "Metric id")),
    responses((status = 200, description = "Deleted metric", body = Envelope<ObservabilityMetric>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_metric(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(metric_id): Path<String>,
) -> Result<Json<Envelope<ObservabilityMetric>>, ApiError> {
    let caller = authorize(&state, &headers, "observability:manage").await?;
    let metric = service::delete_metric(&state.pool, &caller, &metric_id).await?;
    Ok(Envelope::ok(ObservabilityMetric::from(metric)))
}

// ---------------------------------------------------------------------
// Samples
// ---------------------------------------------------------------------

/// `GET /api/v1/observability/metrics/{id}/samples`.
#[utoipa::path(
    get,
    path = "/api/v1/observability/metrics/{id}/samples",
    tag = "observability",
    description = "List recorded samples of one metric, newest first. Requires permission observability:read.",
    params(("id" = String, Path, description = "Metric id"), SampleListQuery),
    responses((status = 200, description = "Sample page", body = Envelope<Vec<ObservabilitySample>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_samples(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(metric_id): Path<String>,
    Query(query): Query<SampleListQuery>,
) -> Result<Json<Envelope<Vec<ObservabilitySample>>>, ApiError> {
    let caller = authorize(&state, &headers, "observability:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (samples, total) = service::list_samples(
        &state.pool,
        &caller,
        &metric_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        samples.into_iter().map(ObservabilitySample::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/observability/metrics/{id}/samples`.
#[utoipa::path(
    post,
    path = "/api/v1/observability/metrics/{id}/samples",
    tag = "observability",
    description = "Record one sample on an enabled metric. A value at or beyond a threshold opens an alert incident, or folds into the metric live incident (breach count grows, severity only escalates). A disabled metric answers 422 OBSERVABILITY_METRIC_DISABLED. No alert is sent anywhere. Requires permission observability:manage.",
    params(("id" = String, Path, description = "Metric id")),
    request_body = ObservabilitySampleRequest,
    responses((status = 201, description = "Recorded sample with its incident when it breached", body = Envelope<RecordedObservabilitySample>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn record_sample(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(metric_id): Path<String>,
    Json(request): Json<ObservabilitySampleRequest>,
) -> Result<(StatusCode, Json<Envelope<RecordedObservabilitySample>>), ApiError> {
    let caller = authorize(&state, &headers, "observability:manage").await?;
    let recorded = service::record_sample(
        &state.pool,
        &caller,
        &metric_id,
        SampleInput {
            value: request.value,
            source: request.source,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(RecordedObservabilitySample {
            sample: ObservabilitySample::from(recorded.sample),
            incident: recorded.incident.map(ObservabilityIncident::from),
            incident_created: recorded.incident_created,
        }),
    ))
}

// ---------------------------------------------------------------------
// Incidents and summary
// ---------------------------------------------------------------------

/// `GET /api/v1/observability/incidents`.
#[utoipa::path(
    get,
    path = "/api/v1/observability/incidents",
    tag = "observability",
    description = "List alert incidents, live ones first, optionally filtered by status and severity. Requires permission observability:read.",
    params(IncidentListQuery),
    responses((status = 200, description = "Incident page", body = Envelope<Vec<ObservabilityIncident>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_incidents(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<IncidentListQuery>,
) -> Result<Json<Envelope<Vec<ObservabilityIncident>>>, ApiError> {
    let caller = authorize(&state, &headers, "observability:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (incidents, total) = service::list_incidents(
        &state.pool,
        &caller,
        query.status.as_deref(),
        query.severity.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        incidents
            .into_iter()
            .map(ObservabilityIncident::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/observability/incidents/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/observability/incidents/{id}",
    tag = "observability",
    description = "Get one alert incident; another center incident answers OBSERVABILITY_INCIDENT_NOT_FOUND. Requires permission observability:read.",
    params(("id" = String, Path, description = "Incident id")),
    responses((status = 200, description = "Incident", body = Envelope<ObservabilityIncident>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_incident(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(incident_id): Path<String>,
) -> Result<Json<Envelope<ObservabilityIncident>>, ApiError> {
    let caller = authorize(&state, &headers, "observability:read").await?;
    let incident = service::get_incident(&state.pool, &caller, &incident_id).await?;
    Ok(Envelope::ok(ObservabilityIncident::from(incident)))
}

/// `POST /api/v1/observability/incidents/{id}/acknowledge`.
#[utoipa::path(
    post,
    path = "/api/v1/observability/incidents/{id}/acknowledge",
    tag = "observability",
    description = "Acknowledge one open incident. Other states answer 422 OBSERVABILITY_INVALID_TRANSITION. Requires permission observability:manage.",
    params(("id" = String, Path, description = "Incident id")),
    responses((status = 200, description = "Updated incident", body = Envelope<ObservabilityIncident>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn acknowledge_incident(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(incident_id): Path<String>,
) -> Result<Json<Envelope<ObservabilityIncident>>, ApiError> {
    let caller = authorize(&state, &headers, "observability:manage").await?;
    let incident =
        service::set_incident_status(&state.pool, &caller, &incident_id, "acknowledged").await?;
    Ok(Envelope::ok(ObservabilityIncident::from(incident)))
}

/// `POST /api/v1/observability/incidents/{id}/resolve`.
#[utoipa::path(
    post,
    path = "/api/v1/observability/incidents/{id}/resolve",
    tag = "observability",
    description = "Resolve one open or acknowledged incident; resolved is final and a later breach opens a fresh incident. Other states answer 422 OBSERVABILITY_INVALID_TRANSITION. Requires permission observability:manage.",
    params(("id" = String, Path, description = "Incident id")),
    responses((status = 200, description = "Updated incident", body = Envelope<ObservabilityIncident>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn resolve_incident(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(incident_id): Path<String>,
) -> Result<Json<Envelope<ObservabilityIncident>>, ApiError> {
    let caller = authorize(&state, &headers, "observability:manage").await?;
    let incident =
        service::set_incident_status(&state.pool, &caller, &incident_id, "resolved").await?;
    Ok(Envelope::ok(ObservabilityIncident::from(incident)))
}

/// `GET /api/v1/observability/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/observability/summary",
    tag = "observability",
    description = "Registry counts for the summary cards. Requires permission observability:read.",
    responses((status = 200, description = "Observability summary", body = Envelope<ObservabilitySummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn observability_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<ObservabilitySummary>>, ApiError> {
    let caller = authorize(&state, &headers, "observability:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(ObservabilitySummary::from(summary)))
}
