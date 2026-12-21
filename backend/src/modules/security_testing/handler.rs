//! HTTP handlers for the security testing
//! and recovery-drill registry (feature 84):
//! managers state security test campaigns,
//! record findings with severity-based
//! remediation deadlines, move findings along
//! their remediation lifecycle and record
//! recovery-drill outcomes. The service layer
//! owns validation, lifecycles and SLA
//! derivation; these handlers authenticate,
//! check the permission plus a matrix role and
//! center scope, and map DTOs.
//!
//! RBAC: `security_testing:read` and
//! `security_testing:manage` for `SUPER_ADMIN`
//! and `ACADEMIC_MANAGER` only; finding detail
//! is sensitive, so coordinators do not read
//! this registry. The registry never runs a
//! penetration test, never scans anything and
//! never restores a backup. Audit rows carry
//! kinds, severities, statuses and counts
//! only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::security_testing::repository::{CampaignRow, DrillRow, FindingRow, SummaryRow};
use crate::modules::security_testing::service::{
    self, Caller, CampaignInput, DrillInput, DrillOutcomeInput, FindingInput,
};

/// Roles that may read or manage the registry.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One security test campaign with its finding
/// rollups.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecurityTestCampaign {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    /// `pentest`, `vulnerability_scan`,
    /// `asvs_review`, `rbac_idor`,
    /// `dependency_audit` or `code_review`.
    pub kind: String,
    /// `api`, `web`, `mobile`, `desktop` or
    /// `system`.
    pub target_kind: String,
    /// `local`, `ci` or `staging`; production
    /// testing is out of scope by design.
    pub environment: String,
    /// `planned`, `in_progress`, `completed`
    /// or `cancelled`.
    pub status: String,
    pub critical_sla_days: i32,
    pub high_sla_days: i32,
    pub medium_sla_days: i32,
    pub low_sla_days: i32,
    pub planned_at: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub findings_total: i64,
    pub findings_open: i64,
    pub findings_overdue: i64,
    pub findings_resolved: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<CampaignRow> for SecurityTestCampaign {
    fn from(row: CampaignRow) -> Self {
        Self {
            id: row.id,
            slug: row.slug,
            name: row.name,
            description: row.description,
            kind: row.kind,
            target_kind: row.target_kind,
            environment: row.environment,
            status: row.status,
            critical_sla_days: row.critical_sla_days,
            high_sla_days: row.high_sla_days,
            medium_sla_days: row.medium_sla_days,
            low_sla_days: row.low_sla_days,
            planned_at: row.planned_at,
            started_at: row.started_at,
            completed_at: row.completed_at,
            findings_total: row.findings_total,
            findings_open: row.findings_open,
            findings_overdue: row.findings_overdue,
            findings_resolved: row.findings_resolved,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one security test
/// campaign. Omitted SLA fields take the
/// defaults (critical 7, high 30, medium 90,
/// low 180 days).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecurityTestCampaignRequest {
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
    /// RFC 3339 timestamp with a timezone
    /// offset.
    pub planned_at: Option<String>,
}

impl From<SecurityTestCampaignRequest> for CampaignInput {
    fn from(request: SecurityTestCampaignRequest) -> Self {
        Self {
            slug: request.slug,
            name: request.name,
            description: request.description,
            kind: request.kind,
            target_kind: request.target_kind,
            environment: request.environment,
            critical_sla_days: request.critical_sla_days,
            high_sla_days: request.high_sla_days,
            medium_sla_days: request.medium_sla_days,
            low_sla_days: request.low_sla_days,
            planned_at: request.planned_at,
        }
    }
}

/// One security finding with its remediation
/// deadline and overdue flag.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecurityFinding {
    pub id: String,
    pub campaign_id: String,
    pub campaign_slug: Option<String>,
    pub campaign_name: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub category: String,
    /// `critical`, `high`, `medium`, `low` or
    /// `info`.
    pub severity: String,
    /// `open`, `in_remediation`, `resolved`,
    /// `accepted_risk` or `false_positive`.
    pub status: String,
    pub sla_days: i32,
    pub discovered_at: String,
    pub due_at: String,
    pub resolved_at: Option<String>,
    pub overdue: bool,
    pub days_overdue: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<FindingRow> for SecurityFinding {
    fn from(row: FindingRow) -> Self {
        Self {
            id: row.id,
            campaign_id: row.campaign_id,
            campaign_slug: row.campaign_slug,
            campaign_name: row.campaign_name,
            title: row.title,
            description: row.description,
            category: row.category,
            severity: row.severity,
            status: row.status,
            sla_days: row.sla_days,
            discovered_at: row.discovered_at,
            due_at: row.due_at,
            resolved_at: row.resolved_at,
            overdue: row.overdue,
            days_overdue: row.days_overdue,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Record one finding on an in-progress
/// campaign. The SLA and due time are derived
/// by the server from the campaign settings.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecurityFindingRequest {
    pub title: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub severity: Option<String>,
}

impl From<SecurityFindingRequest> for FindingInput {
    fn from(request: SecurityFindingRequest) -> Self {
        Self {
            title: request.title,
            description: request.description,
            category: request.category,
            severity: request.severity,
        }
    }
}

/// Move one finding along its remediation
/// lifecycle.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecurityFindingStatusRequest {
    /// `open`, `in_remediation`, `resolved`,
    /// `accepted_risk` or `false_positive`.
    pub status: String,
}

/// One center-level recovery exercise.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryDrill {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    /// `restore`, `tabletop`, `failover` or
    /// `backup_verify`.
    pub kind: String,
    /// `local`, `ci` or `staging`.
    pub environment: String,
    /// `planned`, `completed`, `failed` or
    /// `cancelled`.
    pub status: String,
    pub rto_target_minutes: i32,
    pub cadence_days: i32,
    pub planned_at: Option<String>,
    pub completed_at: Option<String>,
    pub actual_minutes: Option<i32>,
    /// `passed` or `failed` once recorded.
    pub outcome: Option<String>,
    pub within_rto: Option<bool>,
    pub next_due_at: Option<String>,
    pub overdue: bool,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<DrillRow> for RecoveryDrill {
    fn from(row: DrillRow) -> Self {
        Self {
            id: row.id,
            slug: row.slug,
            name: row.name,
            description: row.description,
            kind: row.kind,
            environment: row.environment,
            status: row.status,
            rto_target_minutes: row.rto_target_minutes,
            cadence_days: row.cadence_days,
            planned_at: row.planned_at,
            completed_at: row.completed_at,
            actual_minutes: row.actual_minutes,
            outcome: row.outcome,
            within_rto: row.within_rto,
            next_due_at: row.next_due_at,
            overdue: row.overdue,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one planned recovery
/// drill. Omitted fields take the defaults
/// (RTO target 120 minutes, cadence 92 days).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryDrillRequest {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: Option<String>,
    pub environment: Option<String>,
    pub rto_target_minutes: Option<i32>,
    pub cadence_days: Option<i32>,
    /// RFC 3339 timestamp with a timezone
    /// offset.
    pub planned_at: Option<String>,
}

impl From<RecoveryDrillRequest> for DrillInput {
    fn from(request: RecoveryDrillRequest) -> Self {
        Self {
            slug: request.slug,
            name: request.name,
            description: request.description,
            kind: request.kind,
            environment: request.environment,
            rto_target_minutes: request.rto_target_minutes,
            cadence_days: request.cadence_days,
            planned_at: request.planned_at,
        }
    }
}

/// Record the outcome of one planned drill.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryDrillOutcomeRequest {
    /// `passed` or `failed`.
    pub outcome: String,
    pub actual_minutes: Option<i32>,
}

impl From<RecoveryDrillOutcomeRequest> for DrillOutcomeInput {
    fn from(request: RecoveryDrillOutcomeRequest) -> Self {
        Self {
            outcome: request.outcome,
            actual_minutes: request.actual_minutes,
        }
    }
}

/// Registry counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecurityTestingSummary {
    pub campaigns_total: i64,
    pub campaigns_planned: i64,
    pub campaigns_in_progress: i64,
    pub campaigns_completed: i64,
    pub findings_total: i64,
    pub findings_open: i64,
    pub findings_in_remediation: i64,
    pub findings_overdue: i64,
    pub findings_overdue_critical_high: i64,
    pub findings_resolved: i64,
    pub drills_total: i64,
    pub drills_planned: i64,
    pub drills_overdue: i64,
    pub drills_passed: i64,
    pub drills_failed: i64,
    pub latest_drill_at: Option<String>,
    pub next_drill_due_at: Option<String>,
}

impl From<SummaryRow> for SecurityTestingSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            campaigns_total: row.campaigns_total,
            campaigns_planned: row.campaigns_planned,
            campaigns_in_progress: row.campaigns_in_progress,
            campaigns_completed: row.campaigns_completed,
            findings_total: row.findings_total,
            findings_open: row.findings_open,
            findings_in_remediation: row.findings_in_remediation,
            findings_overdue: row.findings_overdue,
            findings_overdue_critical_high: row.findings_overdue_critical_high,
            findings_resolved: row.findings_resolved,
            drills_total: row.drills_total,
            drills_planned: row.drills_planned,
            drills_overdue: row.drills_overdue,
            drills_passed: row.drills_passed,
            drills_failed: row.drills_failed,
            latest_drill_at: row.latest_drill_at,
            next_drill_due_at: row.next_drill_due_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct CampaignListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub kind: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct FindingListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct AllFindingListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub severity: Option<String>,
    pub status: Option<String>,
    pub overdue: Option<bool>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct DrillListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub kind: Option<String>,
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
        .any(|role| MANAGER_ROLES.contains(&role.as_str()))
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
// Campaigns
// ---------------------------------------------------------------------

/// `GET /api/v1/security-testing/campaigns`.
#[utoipa::path(
    get,
    path = "/api/v1/security-testing/campaigns",
    tag = "security-testing",
    description = "List security test campaigns with finding rollups, in-progress first, optionally filtered by status and kind. Requires permission security_testing:read.",
    params(CampaignListQuery),
    responses((status = 200, description = "Campaign page", body = Envelope<Vec<SecurityTestCampaign>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_campaigns(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CampaignListQuery>,
) -> Result<Json<Envelope<Vec<SecurityTestCampaign>>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (campaigns, total) = service::list_campaigns(
        &state.pool,
        &caller,
        query.status.as_deref(),
        query.kind.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        campaigns
            .into_iter()
            .map(SecurityTestCampaign::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/security-testing/campaigns`.
#[utoipa::path(
    post,
    path = "/api/v1/security-testing/campaigns",
    tag = "security-testing",
    description = "Create one planned security test campaign with severity SLA settings. A taken slug answers 409 SECURITY_SLUG_ALREADY_EXISTS. Requires permission security_testing:manage.",
    request_body = SecurityTestCampaignRequest,
    responses((status = 201, description = "Created campaign", body = Envelope<SecurityTestCampaign>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_campaign(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SecurityTestCampaignRequest>,
) -> Result<(StatusCode, Json<Envelope<SecurityTestCampaign>>), ApiError> {
    let caller = authorize(&state, &headers, "security_testing:manage").await?;
    let campaign =
        service::create_campaign(&state.pool, &caller, CampaignInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(SecurityTestCampaign::from(campaign)),
    ))
}

/// `GET /api/v1/security-testing/campaigns/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/security-testing/campaigns/{id}",
    tag = "security-testing",
    description = "Get one security test campaign; another center campaign answers SECURITY_CAMPAIGN_NOT_FOUND. Requires permission security_testing:read.",
    params(("id" = String, Path, description = "Campaign id")),
    responses((status = 200, description = "Campaign", body = Envelope<SecurityTestCampaign>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_campaign(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(campaign_id): Path<String>,
) -> Result<Json<Envelope<SecurityTestCampaign>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:read").await?;
    let campaign = service::get_campaign(&state.pool, &caller, &campaign_id).await?;
    Ok(Envelope::ok(SecurityTestCampaign::from(campaign)))
}

/// `PUT /api/v1/security-testing/campaigns/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/security-testing/campaigns/{id}",
    tag = "security-testing",
    description = "Replace one planned or in-progress campaign and its SLA settings. Completed or cancelled campaigns answer 422 SECURITY_INVALID_TRANSITION. Requires permission security_testing:manage.",
    params(("id" = String, Path, description = "Campaign id")),
    request_body = SecurityTestCampaignRequest,
    responses((status = 200, description = "Updated campaign", body = Envelope<SecurityTestCampaign>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_campaign(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(campaign_id): Path<String>,
    Json(request): Json<SecurityTestCampaignRequest>,
) -> Result<Json<Envelope<SecurityTestCampaign>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:manage").await?;
    let campaign = service::update_campaign(
        &state.pool,
        &caller,
        &campaign_id,
        CampaignInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(SecurityTestCampaign::from(campaign)))
}

/// `POST /api/v1/security-testing/campaigns/{id}/start`.
#[utoipa::path(
    post,
    path = "/api/v1/security-testing/campaigns/{id}/start",
    tag = "security-testing",
    description = "Start one planned campaign so findings can be recorded. Other states answer 422 SECURITY_INVALID_TRANSITION. Requires permission security_testing:manage.",
    params(("id" = String, Path, description = "Campaign id")),
    responses((status = 200, description = "Updated campaign", body = Envelope<SecurityTestCampaign>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn start_campaign(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(campaign_id): Path<String>,
) -> Result<Json<Envelope<SecurityTestCampaign>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:manage").await?;
    let campaign =
        service::set_campaign_status(&state.pool, &caller, &campaign_id, "in_progress").await?;
    Ok(Envelope::ok(SecurityTestCampaign::from(campaign)))
}

/// `POST /api/v1/security-testing/campaigns/{id}/complete`.
#[utoipa::path(
    post,
    path = "/api/v1/security-testing/campaigns/{id}/complete",
    tag = "security-testing",
    description = "Complete one in-progress campaign; open findings keep their deadlines and stay tracked. Other states answer 422 SECURITY_INVALID_TRANSITION. Requires permission security_testing:manage.",
    params(("id" = String, Path, description = "Campaign id")),
    responses((status = 200, description = "Updated campaign", body = Envelope<SecurityTestCampaign>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn complete_campaign(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(campaign_id): Path<String>,
) -> Result<Json<Envelope<SecurityTestCampaign>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:manage").await?;
    let campaign =
        service::set_campaign_status(&state.pool, &caller, &campaign_id, "completed").await?;
    Ok(Envelope::ok(SecurityTestCampaign::from(campaign)))
}

/// `POST /api/v1/security-testing/campaigns/{id}/cancel`.
#[utoipa::path(
    post,
    path = "/api/v1/security-testing/campaigns/{id}/cancel",
    tag = "security-testing",
    description = "Cancel one planned or in-progress campaign. Other states answer 422 SECURITY_INVALID_TRANSITION. Requires permission security_testing:manage.",
    params(("id" = String, Path, description = "Campaign id")),
    responses((status = 200, description = "Updated campaign", body = Envelope<SecurityTestCampaign>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_campaign(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(campaign_id): Path<String>,
) -> Result<Json<Envelope<SecurityTestCampaign>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:manage").await?;
    let campaign =
        service::set_campaign_status(&state.pool, &caller, &campaign_id, "cancelled").await?;
    Ok(Envelope::ok(SecurityTestCampaign::from(campaign)))
}

/// `DELETE /api/v1/security-testing/campaigns/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/security-testing/campaigns/{id}",
    tag = "security-testing",
    description = "Soft-delete one planned or cancelled campaign; findings stay as history. Requires permission security_testing:manage.",
    params(("id" = String, Path, description = "Campaign id")),
    responses((status = 200, description = "Deleted campaign", body = Envelope<SecurityTestCampaign>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_campaign(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(campaign_id): Path<String>,
) -> Result<Json<Envelope<SecurityTestCampaign>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:manage").await?;
    let campaign = service::delete_campaign(&state.pool, &caller, &campaign_id).await?;
    Ok(Envelope::ok(SecurityTestCampaign::from(campaign)))
}

// ---------------------------------------------------------------------
// Findings
// ---------------------------------------------------------------------

/// `GET /api/v1/security-testing/campaigns/{id}/findings`.
#[utoipa::path(
    get,
    path = "/api/v1/security-testing/campaigns/{id}/findings",
    tag = "security-testing",
    description = "List findings of one campaign, overdue first then by severity and due time. Requires permission security_testing:read.",
    params(("id" = String, Path, description = "Campaign id"), FindingListQuery),
    responses((status = 200, description = "Finding page", body = Envelope<Vec<SecurityFinding>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_campaign_findings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(campaign_id): Path<String>,
    Query(query): Query<FindingListQuery>,
) -> Result<Json<Envelope<Vec<SecurityFinding>>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (findings, total) = service::list_campaign_findings(
        &state.pool,
        &caller,
        &campaign_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        findings.into_iter().map(SecurityFinding::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/security-testing/campaigns/{id}/findings`.
#[utoipa::path(
    post,
    path = "/api/v1/security-testing/campaigns/{id}/findings",
    tag = "security-testing",
    description = "Record one finding on an in-progress campaign; the server derives the SLA and due time from the campaign settings and severity. Other campaign states answer 422 SECURITY_CAMPAIGN_NOT_IN_PROGRESS. No testing is run. Requires permission security_testing:manage.",
    params(("id" = String, Path, description = "Campaign id")),
    request_body = SecurityFindingRequest,
    responses((status = 201, description = "Recorded finding with its deadline", body = Envelope<SecurityFinding>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_finding(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(campaign_id): Path<String>,
    Json(request): Json<SecurityFindingRequest>,
) -> Result<(StatusCode, Json<Envelope<SecurityFinding>>), ApiError> {
    let caller = authorize(&state, &headers, "security_testing:manage").await?;
    let finding = service::create_finding(
        &state.pool,
        &caller,
        &campaign_id,
        FindingInput::from(request),
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(SecurityFinding::from(finding)),
    ))
}

/// `GET /api/v1/security-testing/findings`.
#[utoipa::path(
    get,
    path = "/api/v1/security-testing/findings",
    tag = "security-testing",
    description = "List findings across campaigns, overdue first, optionally filtered by severity, status and overdue flag. Requires permission security_testing:read.",
    params(AllFindingListQuery),
    responses((status = 200, description = "Finding page", body = Envelope<Vec<SecurityFinding>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_findings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AllFindingListQuery>,
) -> Result<Json<Envelope<Vec<SecurityFinding>>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (findings, total) = service::list_findings(
        &state.pool,
        &caller,
        query.severity.as_deref(),
        query.status.as_deref(),
        query.overdue,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        findings.into_iter().map(SecurityFinding::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/security-testing/findings/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/security-testing/findings/{id}",
    tag = "security-testing",
    description = "Get one finding; another center finding answers SECURITY_FINDING_NOT_FOUND. Requires permission security_testing:read.",
    params(("id" = String, Path, description = "Finding id")),
    responses((status = 200, description = "Finding", body = Envelope<SecurityFinding>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_finding(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(finding_id): Path<String>,
) -> Result<Json<Envelope<SecurityFinding>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:read").await?;
    let finding = service::get_finding(&state.pool, &caller, &finding_id).await?;
    Ok(Envelope::ok(SecurityFinding::from(finding)))
}

/// `POST /api/v1/security-testing/findings/{id}/status`.
#[utoipa::path(
    post,
    path = "/api/v1/security-testing/findings/{id}/status",
    tag = "security-testing",
    description = "Move one finding along its remediation lifecycle (open, in_remediation, resolved, accepted_risk, false_positive; closed findings may reopen). Other moves answer 422 SECURITY_INVALID_TRANSITION. Requires permission security_testing:manage.",
    params(("id" = String, Path, description = "Finding id")),
    request_body = SecurityFindingStatusRequest,
    responses((status = 200, description = "Updated finding", body = Envelope<SecurityFinding>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn set_finding_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(finding_id): Path<String>,
    Json(request): Json<SecurityFindingStatusRequest>,
) -> Result<Json<Envelope<SecurityFinding>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:manage").await?;
    let finding =
        service::set_finding_status(&state.pool, &caller, &finding_id, &request.status).await?;
    Ok(Envelope::ok(SecurityFinding::from(finding)))
}

// ---------------------------------------------------------------------
// Recovery drills
// ---------------------------------------------------------------------

/// `GET /api/v1/security-testing/drills`.
#[utoipa::path(
    get,
    path = "/api/v1/security-testing/drills",
    tag = "security-testing",
    description = "List recovery drills, overdue planned first, optionally filtered by status and kind. Requires permission security_testing:read.",
    params(DrillListQuery),
    responses((status = 200, description = "Drill page", body = Envelope<Vec<RecoveryDrill>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_drills(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<DrillListQuery>,
) -> Result<Json<Envelope<Vec<RecoveryDrill>>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (drills, total) = service::list_drills(
        &state.pool,
        &caller,
        query.status.as_deref(),
        query.kind.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        drills.into_iter().map(RecoveryDrill::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/security-testing/drills`.
#[utoipa::path(
    post,
    path = "/api/v1/security-testing/drills",
    tag = "security-testing",
    description = "Create one planned recovery drill with its RTO target and cadence. A taken slug answers 409 SECURITY_SLUG_ALREADY_EXISTS. Requires permission security_testing:manage.",
    request_body = RecoveryDrillRequest,
    responses((status = 201, description = "Created drill", body = Envelope<RecoveryDrill>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_drill(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RecoveryDrillRequest>,
) -> Result<(StatusCode, Json<Envelope<RecoveryDrill>>), ApiError> {
    let caller = authorize(&state, &headers, "security_testing:manage").await?;
    let drill = service::create_drill(&state.pool, &caller, DrillInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(RecoveryDrill::from(drill)),
    ))
}

/// `GET /api/v1/security-testing/drills/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/security-testing/drills/{id}",
    tag = "security-testing",
    description = "Get one recovery drill; another center drill answers SECURITY_DRILL_NOT_FOUND. Requires permission security_testing:read.",
    params(("id" = String, Path, description = "Drill id")),
    responses((status = 200, description = "Drill", body = Envelope<RecoveryDrill>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_drill(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(drill_id): Path<String>,
) -> Result<Json<Envelope<RecoveryDrill>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:read").await?;
    let drill = service::get_drill(&state.pool, &caller, &drill_id).await?;
    Ok(Envelope::ok(RecoveryDrill::from(drill)))
}

/// `PUT /api/v1/security-testing/drills/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/security-testing/drills/{id}",
    tag = "security-testing",
    description = "Replace one planned recovery drill. Other states answer 422 SECURITY_INVALID_TRANSITION. Requires permission security_testing:manage.",
    params(("id" = String, Path, description = "Drill id")),
    request_body = RecoveryDrillRequest,
    responses((status = 200, description = "Updated drill", body = Envelope<RecoveryDrill>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_drill(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(drill_id): Path<String>,
    Json(request): Json<RecoveryDrillRequest>,
) -> Result<Json<Envelope<RecoveryDrill>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:manage").await?;
    let drill =
        service::update_drill(&state.pool, &caller, &drill_id, DrillInput::from(request)).await?;
    Ok(Envelope::ok(RecoveryDrill::from(drill)))
}

/// `POST /api/v1/security-testing/drills/{id}/complete`.
#[utoipa::path(
    post,
    path = "/api/v1/security-testing/drills/{id}/complete",
    tag = "security-testing",
    description = "Record the outcome of one planned drill (passed completes it, failed marks it failed) with the actual minutes; the next cadence due time is stamped. No restore is run. Other states answer 422 SECURITY_INVALID_TRANSITION. Requires permission security_testing:manage.",
    params(("id" = String, Path, description = "Drill id")),
    request_body = RecoveryDrillOutcomeRequest,
    responses((status = 200, description = "Updated drill", body = Envelope<RecoveryDrill>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn complete_drill(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(drill_id): Path<String>,
    Json(request): Json<RecoveryDrillOutcomeRequest>,
) -> Result<Json<Envelope<RecoveryDrill>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:manage").await?;
    let drill = service::complete_drill(
        &state.pool,
        &caller,
        &drill_id,
        DrillOutcomeInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(RecoveryDrill::from(drill)))
}

/// `POST /api/v1/security-testing/drills/{id}/cancel`.
#[utoipa::path(
    post,
    path = "/api/v1/security-testing/drills/{id}/cancel",
    tag = "security-testing",
    description = "Cancel one planned recovery drill. Other states answer 422 SECURITY_INVALID_TRANSITION. Requires permission security_testing:manage.",
    params(("id" = String, Path, description = "Drill id")),
    responses((status = 200, description = "Updated drill", body = Envelope<RecoveryDrill>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_drill(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(drill_id): Path<String>,
) -> Result<Json<Envelope<RecoveryDrill>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:manage").await?;
    let drill = service::cancel_drill(&state.pool, &caller, &drill_id).await?;
    Ok(Envelope::ok(RecoveryDrill::from(drill)))
}

/// `DELETE /api/v1/security-testing/drills/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/security-testing/drills/{id}",
    tag = "security-testing",
    description = "Soft-delete one planned or cancelled recovery drill. Requires permission security_testing:manage.",
    params(("id" = String, Path, description = "Drill id")),
    responses((status = 200, description = "Deleted drill", body = Envelope<RecoveryDrill>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_drill(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(drill_id): Path<String>,
) -> Result<Json<Envelope<RecoveryDrill>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:manage").await?;
    let drill = service::delete_drill(&state.pool, &caller, &drill_id).await?;
    Ok(Envelope::ok(RecoveryDrill::from(drill)))
}

/// `GET /api/v1/security-testing/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/security-testing/summary",
    tag = "security-testing",
    description = "Registry counts for the summary cards, including overdue findings and drills. Requires permission security_testing:read.",
    responses((status = 200, description = "Security testing summary", body = Envelope<SecurityTestingSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn security_testing_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<SecurityTestingSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "security_testing:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(SecurityTestingSummary::from(summary)))
}
