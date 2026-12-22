//! HTTP handlers for the franchise partner
//! and white-label registry (feature 79):
//! managers record franchise partners, their
//! planned white-label brand packages and the
//! operational readiness checklist. The
//! service layer owns validation and the
//! lifecycles; these handlers authenticate,
//! check the permission plus a matrix role
//! and center scope, and map DTOs.
//!
//! RBAC: `franchise:read` and
//! `franchise:manage` both for `SUPER_ADMIN`
//! and `ACADEMIC_MANAGER` only (partner
//! records are commercially sensitive;
//! `PLATFORM_ADMIN` receives neither until
//! the owner decides a platform view). No
//! fee or contract term is stored, no domain
//! is resolved and no tenant is created.
//! Audit rows carry statuses, kinds and
//! counts only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::franchise::repository::{ChecklistRow, PackageRow, PartnerRow, SummaryRow};
use crate::modules::franchise::service::{
    self, Caller, ChecklistInput, PackageInput, PartnerInput,
};

/// Roles that may read and manage the
/// registry; the service re-checks the same
/// matrix roles.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One franchise partner with package and
/// checklist rollups. No fee or contract term
/// is recorded.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FranchisePartner {
    pub id: String,
    pub code: String,
    pub organization_name: String,
    pub region_label: Option<String>,
    pub description: Option<String>,
    /// `prospect`, `negotiating`, `active`,
    /// `suspended` or `terminated`.
    pub status: String,
    pub status_changed_at: Option<String>,
    pub packages_total: i64,
    pub packages_active: i64,
    pub checklist_total: i64,
    pub checklist_required_total: i64,
    pub checklist_required_done: i64,
    pub checklist_blocked: i64,
    pub checklist_overdue_open: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<PartnerRow> for FranchisePartner {
    fn from(row: PartnerRow) -> Self {
        Self {
            id: row.id,
            code: row.code,
            organization_name: row.organization_name,
            region_label: row.region_label,
            description: row.description,
            status: row.status,
            status_changed_at: row.status_changed_at,
            packages_total: row.packages_total,
            packages_active: row.packages_active,
            checklist_total: row.checklist_total,
            checklist_required_total: row.checklist_required_total,
            checklist_required_done: row.checklist_required_done,
            checklist_blocked: row.checklist_blocked,
            checklist_overdue_open: row.checklist_overdue_open,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one franchise partner.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FranchisePartnerRequest {
    pub code: String,
    pub organization_name: String,
    pub region_label: Option<String>,
    pub description: Option<String>,
}

impl From<FranchisePartnerRequest> for PartnerInput {
    fn from(request: FranchisePartnerRequest) -> Self {
        Self {
            code: request.code,
            organization_name: request.organization_name,
            region_label: request.region_label,
            description: request.description,
        }
    }
}

/// One white-label brand package of a
/// partner. `domainReference` is an
/// unverified reference string: nothing
/// resolves it or proves ownership here.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FranchiseWhiteLabelPackage {
    pub id: String,
    pub partner_id: String,
    pub partner_code: Option<String>,
    pub partner_organization_name: Option<String>,
    pub partner_status: Option<String>,
    pub code: String,
    pub display_name: String,
    pub tagline: Option<String>,
    pub primary_color: String,
    pub accent_color: String,
    /// URL or text reference only; no file is
    /// uploaded or stored.
    pub logo_reference: Option<String>,
    pub domain_reference: Option<String>,
    /// `draft` or `active`.
    pub status: String,
    pub activated_at: Option<String>,
    pub checklist_total: i64,
    pub checklist_done: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<PackageRow> for FranchiseWhiteLabelPackage {
    fn from(row: PackageRow) -> Self {
        Self {
            id: row.id,
            partner_id: row.partner_id,
            partner_code: row.partner_code,
            partner_organization_name: row.partner_organization_name,
            partner_status: row.partner_status,
            code: row.code,
            display_name: row.display_name,
            tagline: row.tagline,
            primary_color: row.primary_color,
            accent_color: row.accent_color,
            logo_reference: row.logo_reference,
            domain_reference: row.domain_reference,
            status: row.status,
            activated_at: row.activated_at,
            checklist_total: row.checklist_total,
            checklist_done: row.checklist_done,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one white-label package.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FranchisePackageRequest {
    pub partner_id: String,
    pub code: String,
    pub display_name: String,
    pub tagline: Option<String>,
    pub primary_color: Option<String>,
    pub accent_color: Option<String>,
    pub logo_reference: Option<String>,
    pub domain_reference: Option<String>,
}

impl From<FranchisePackageRequest> for PackageInput {
    fn from(request: FranchisePackageRequest) -> Self {
        Self {
            partner_id: request.partner_id,
            code: request.code,
            display_name: request.display_name,
            tagline: request.tagline,
            primary_color: request.primary_color,
            accent_color: request.accent_color,
            logo_reference: request.logo_reference,
            domain_reference: request.domain_reference,
        }
    }
}

/// One operational readiness checklist item.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FranchiseChecklistItem {
    pub id: String,
    pub partner_id: String,
    pub partner_code: Option<String>,
    pub partner_organization_name: Option<String>,
    pub package_id: Option<String>,
    pub package_code: Option<String>,
    pub package_display_name: Option<String>,
    /// `facility`, `training`, `branding`,
    /// `technical`, `operations` or `other`.
    pub kind: String,
    pub title: String,
    pub description: Option<String>,
    pub is_required: bool,
    pub due_date: Option<String>,
    pub is_overdue: bool,
    pub sort_order: i32,
    /// `pending`, `in_progress`, `done`,
    /// `blocked` or `waived`.
    pub status: String,
    pub completed_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<ChecklistRow> for FranchiseChecklistItem {
    fn from(row: ChecklistRow) -> Self {
        Self {
            id: row.id,
            partner_id: row.partner_id,
            partner_code: row.partner_code,
            partner_organization_name: row.partner_organization_name,
            package_id: row.package_id,
            package_code: row.package_code,
            package_display_name: row.package_display_name,
            kind: row.kind,
            title: row.title,
            description: row.description,
            is_required: row.is_required,
            due_date: row.due_date,
            is_overdue: row.is_overdue,
            sort_order: row.sort_order,
            status: row.status,
            completed_at: row.completed_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one checklist item.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FranchiseChecklistRequest {
    pub partner_id: String,
    pub package_id: Option<String>,
    pub kind: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub is_required: Option<bool>,
    pub due_date: Option<String>,
    pub sort_order: Option<i32>,
}

impl From<FranchiseChecklistRequest> for ChecklistInput {
    fn from(request: FranchiseChecklistRequest) -> Self {
        Self {
            partner_id: request.partner_id,
            package_id: request.package_id,
            kind: request.kind,
            title: request.title,
            description: request.description,
            is_required: request.is_required,
            due_date: request.due_date,
            sort_order: request.sort_order,
        }
    }
}

/// Move one partner or checklist item to a
/// stated lifecycle state.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FranchiseTransitionRequest {
    pub to_status: String,
}

/// Registry counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FranchiseSummary {
    pub partners_total: i64,
    pub partners_prospect: i64,
    pub partners_negotiating: i64,
    pub partners_active: i64,
    pub partners_suspended: i64,
    pub partners_terminated: i64,
    pub packages_total: i64,
    pub packages_draft: i64,
    pub packages_active: i64,
    pub checklist_total: i64,
    pub checklist_pending: i64,
    pub checklist_in_progress: i64,
    pub checklist_done: i64,
    pub checklist_blocked: i64,
    pub checklist_waived: i64,
    pub checklist_required_open: i64,
    pub checklist_overdue_open: i64,
}

impl From<SummaryRow> for FranchiseSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            partners_total: row.partners_total,
            partners_prospect: row.partners_prospect,
            partners_negotiating: row.partners_negotiating,
            partners_active: row.partners_active,
            partners_suspended: row.partners_suspended,
            partners_terminated: row.partners_terminated,
            packages_total: row.packages_total,
            packages_draft: row.packages_draft,
            packages_active: row.packages_active,
            checklist_total: row.checklist_total,
            checklist_pending: row.checklist_pending,
            checklist_in_progress: row.checklist_in_progress,
            checklist_done: row.checklist_done,
            checklist_blocked: row.checklist_blocked,
            checklist_waived: row.checklist_waived,
            checklist_required_open: row.checklist_required_open,
            checklist_overdue_open: row.checklist_overdue_open,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct FranchisePartnerListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct FranchisePackageListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub partner_id: Option<String>,
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct FranchiseChecklistListQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub partner_id: Option<String>,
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
// Partners
// ---------------------------------------------------------------------

/// `GET /api/v1/franchise/partners`.
#[utoipa::path(
    get,
    path = "/api/v1/franchise/partners",
    tag = "franchise",
    description = "List franchise partners, active first, optionally filtered by lifecycle status. No fee or contract term is recorded. Requires permission franchise:read.",
    params(FranchisePartnerListQuery),
    responses((status = 200, description = "Partner page", body = Envelope<Vec<FranchisePartner>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_partners(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<FranchisePartnerListQuery>,
) -> Result<Json<Envelope<Vec<FranchisePartner>>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (partners, total) = service::list_partners(
        &state.pool,
        &caller,
        query.status.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        partners.into_iter().map(FranchisePartner::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/franchise/partners`.
#[utoipa::path(
    post,
    path = "/api/v1/franchise/partners",
    tag = "franchise",
    description = "Create one prospect franchise partner. A taken code answers 409 FRANCHISE_PARTNER_CODE_ALREADY_EXISTS. Requires permission franchise:manage.",
    request_body = FranchisePartnerRequest,
    responses((status = 201, description = "Created partner", body = Envelope<FranchisePartner>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_partner(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<FranchisePartnerRequest>,
) -> Result<(StatusCode, Json<Envelope<FranchisePartner>>), ApiError> {
    let caller = authorize(&state, &headers, "franchise:manage").await?;
    let partner =
        service::create_partner(&state.pool, &caller, PartnerInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(FranchisePartner::from(partner)),
    ))
}

/// `GET /api/v1/franchise/partners/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/franchise/partners/{id}",
    tag = "franchise",
    description = "Get one franchise partner; another center partner answers FRANCHISE_PARTNER_NOT_FOUND. Requires permission franchise:read.",
    params(("id" = String, Path, description = "Partner id")),
    responses((status = 200, description = "Partner", body = Envelope<FranchisePartner>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_partner(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(partner_id): Path<String>,
) -> Result<Json<Envelope<FranchisePartner>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:read").await?;
    let partner = service::get_partner(&state.pool, &caller, &partner_id).await?;
    Ok(Envelope::ok(FranchisePartner::from(partner)))
}

/// `PUT /api/v1/franchise/partners/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/franchise/partners/{id}",
    tag = "franchise",
    description = "Replace one franchise partner record. A terminated partner is frozen and answers 422 FRANCHISE_INVALID_TRANSITION. Requires permission franchise:manage.",
    params(("id" = String, Path, description = "Partner id")),
    request_body = FranchisePartnerRequest,
    responses((status = 200, description = "Updated partner", body = Envelope<FranchisePartner>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_partner(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(partner_id): Path<String>,
    Json(request): Json<FranchisePartnerRequest>,
) -> Result<Json<Envelope<FranchisePartner>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:manage").await?;
    let partner = service::update_partner(
        &state.pool,
        &caller,
        &partner_id,
        PartnerInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(FranchisePartner::from(partner)))
}

/// `POST /api/v1/franchise/partners/{id}/transition`.
#[utoipa::path(
    post,
    path = "/api/v1/franchise/partners/{id}/transition",
    tag = "franchise",
    description = "Move one partner along prospect/negotiating/active/suspended/terminated. Activation needs one active white-label package and every required checklist item done or waived (otherwise 422 FRANCHISE_PARTNER_NOT_READY); termination returns active packages to draft, suspension keeps the active package reserved. Nothing creates a tenant or asserts a contract. Requires permission franchise:manage.",
    params(("id" = String, Path, description = "Partner id")),
    request_body = FranchiseTransitionRequest,
    responses((status = 200, description = "Updated partner", body = Envelope<FranchisePartner>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn transition_partner(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(partner_id): Path<String>,
    Json(request): Json<FranchiseTransitionRequest>,
) -> Result<Json<Envelope<FranchisePartner>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:manage").await?;
    let partner =
        service::transition_partner(&state.pool, &caller, &partner_id, &request.to_status).await?;
    Ok(Envelope::ok(FranchisePartner::from(partner)))
}

/// `DELETE /api/v1/franchise/partners/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/franchise/partners/{id}",
    tag = "franchise",
    description = "Soft-delete one prospect or terminated partner together with its packages and checklist items. Requires permission franchise:manage.",
    params(("id" = String, Path, description = "Partner id")),
    responses((status = 200, description = "Deleted partner", body = Envelope<FranchisePartner>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_partner(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(partner_id): Path<String>,
) -> Result<Json<Envelope<FranchisePartner>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:manage").await?;
    let partner = service::delete_partner(&state.pool, &caller, &partner_id).await?;
    Ok(Envelope::ok(FranchisePartner::from(partner)))
}

/// `GET /api/v1/franchise/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/franchise/summary",
    tag = "franchise",
    description = "Registry counts for the summary cards. Requires permission franchise:read.",
    responses((status = 200, description = "Franchise summary", body = Envelope<FranchiseSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn franchise_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<FranchiseSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(FranchiseSummary::from(summary)))
}

// ---------------------------------------------------------------------
// White-label packages
// ---------------------------------------------------------------------

/// `GET /api/v1/franchise/white-label-packages`.
#[utoipa::path(
    get,
    path = "/api/v1/franchise/white-label-packages",
    tag = "franchise",
    description = "List white-label packages, active first, optionally filtered by partner and status. The domain reference is unverified and never resolved here. Requires permission franchise:read.",
    params(FranchisePackageListQuery),
    responses((status = 200, description = "Package page", body = Envelope<Vec<FranchiseWhiteLabelPackage>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_packages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<FranchisePackageListQuery>,
) -> Result<Json<Envelope<Vec<FranchiseWhiteLabelPackage>>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (packages, total) = service::list_packages(
        &state.pool,
        &caller,
        query.partner_id.as_deref(),
        query.status.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        packages
            .into_iter()
            .map(FranchiseWhiteLabelPackage::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/franchise/white-label-packages`.
#[utoipa::path(
    post,
    path = "/api/v1/franchise/white-label-packages",
    tag = "franchise",
    description = "Create one draft white-label package for a partner. A taken code answers 409 FRANCHISE_PACKAGE_CODE_ALREADY_EXISTS and a taken domain reference 409 FRANCHISE_PACKAGE_DOMAIN_ALREADY_EXISTS. Requires permission franchise:manage.",
    request_body = FranchisePackageRequest,
    responses((status = 201, description = "Created package", body = Envelope<FranchiseWhiteLabelPackage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<FranchisePackageRequest>,
) -> Result<(StatusCode, Json<Envelope<FranchiseWhiteLabelPackage>>), ApiError> {
    let caller = authorize(&state, &headers, "franchise:manage").await?;
    let package =
        service::create_package(&state.pool, &caller, PackageInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(FranchiseWhiteLabelPackage::from(package)),
    ))
}

/// `GET /api/v1/franchise/white-label-packages/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/franchise/white-label-packages/{id}",
    tag = "franchise",
    description = "Get one white-label package; another center package answers FRANCHISE_PACKAGE_NOT_FOUND. Requires permission franchise:read.",
    params(("id" = String, Path, description = "Package id")),
    responses((status = 200, description = "Package", body = Envelope<FranchiseWhiteLabelPackage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(package_id): Path<String>,
) -> Result<Json<Envelope<FranchiseWhiteLabelPackage>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:read").await?;
    let package = service::get_package(&state.pool, &caller, &package_id).await?;
    Ok(Envelope::ok(FranchiseWhiteLabelPackage::from(package)))
}

/// `PUT /api/v1/franchise/white-label-packages/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/franchise/white-label-packages/{id}",
    tag = "franchise",
    description = "Replace one white-label package. An active package must keep its domain reference and cannot move to another partner. Requires permission franchise:manage.",
    params(("id" = String, Path, description = "Package id")),
    request_body = FranchisePackageRequest,
    responses((status = 200, description = "Updated package", body = Envelope<FranchiseWhiteLabelPackage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(package_id): Path<String>,
    Json(request): Json<FranchisePackageRequest>,
) -> Result<Json<Envelope<FranchiseWhiteLabelPackage>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:manage").await?;
    let package = service::update_package(
        &state.pool,
        &caller,
        &package_id,
        PackageInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(FranchiseWhiteLabelPackage::from(package)))
}

/// `POST /api/v1/franchise/white-label-packages/{id}/activate`.
#[utoipa::path(
    post,
    path = "/api/v1/franchise/white-label-packages/{id}/activate",
    tag = "franchise",
    description = "Activate one draft package. It needs a stated domain reference and a partner in negotiating or active (otherwise 422 FRANCHISE_PACKAGE_NOT_READY), and the partner may hold only one active package (otherwise 409 FRANCHISE_PACKAGE_ACTIVE_ALREADY_EXISTS). Activation proves nothing about the domain. Requires permission franchise:manage.",
    params(("id" = String, Path, description = "Package id")),
    responses((status = 200, description = "Updated package", body = Envelope<FranchiseWhiteLabelPackage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn activate_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(package_id): Path<String>,
) -> Result<Json<Envelope<FranchiseWhiteLabelPackage>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:manage").await?;
    let package = service::activate_package(&state.pool, &caller, &package_id).await?;
    Ok(Envelope::ok(FranchiseWhiteLabelPackage::from(package)))
}

/// `POST /api/v1/franchise/white-label-packages/{id}/deactivate`.
#[utoipa::path(
    post,
    path = "/api/v1/franchise/white-label-packages/{id}/deactivate",
    tag = "franchise",
    description = "Return one active package to draft. Requires permission franchise:manage.",
    params(("id" = String, Path, description = "Package id")),
    responses((status = 200, description = "Updated package", body = Envelope<FranchiseWhiteLabelPackage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn deactivate_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(package_id): Path<String>,
) -> Result<Json<Envelope<FranchiseWhiteLabelPackage>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:manage").await?;
    let package = service::deactivate_package(&state.pool, &caller, &package_id).await?;
    Ok(Envelope::ok(FranchiseWhiteLabelPackage::from(package)))
}

/// `DELETE /api/v1/franchise/white-label-packages/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/franchise/white-label-packages/{id}",
    tag = "franchise",
    description = "Soft-delete one draft package; checklist items keep their partner and lose the package link. An active package must return to draft first. Requires permission franchise:manage.",
    params(("id" = String, Path, description = "Package id")),
    responses((status = 200, description = "Deleted package", body = Envelope<FranchiseWhiteLabelPackage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(package_id): Path<String>,
) -> Result<Json<Envelope<FranchiseWhiteLabelPackage>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:manage").await?;
    let package = service::delete_package(&state.pool, &caller, &package_id).await?;
    Ok(Envelope::ok(FranchiseWhiteLabelPackage::from(package)))
}

// ---------------------------------------------------------------------
// Checklist items
// ---------------------------------------------------------------------

/// `GET /api/v1/franchise/checklist-items`.
#[utoipa::path(
    get,
    path = "/api/v1/franchise/checklist-items",
    tag = "franchise",
    description = "List readiness checklist items, blocked first, optionally filtered by partner, status and kind. Requires permission franchise:read.",
    params(FranchiseChecklistListQuery),
    responses((status = 200, description = "Checklist page", body = Envelope<Vec<FranchiseChecklistItem>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_checklist_items(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<FranchiseChecklistListQuery>,
) -> Result<Json<Envelope<Vec<FranchiseChecklistItem>>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (items, total) = service::list_checklist_items(
        &state.pool,
        &caller,
        query.partner_id.as_deref(),
        query.status.as_deref(),
        query.kind.as_deref(),
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        items
            .into_iter()
            .map(FranchiseChecklistItem::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/franchise/checklist-items`.
#[utoipa::path(
    post,
    path = "/api/v1/franchise/checklist-items",
    tag = "franchise",
    description = "Create one pending readiness checklist item for a partner, optionally tied to one of its packages. Requires permission franchise:manage.",
    request_body = FranchiseChecklistRequest,
    responses((status = 201, description = "Created checklist item", body = Envelope<FranchiseChecklistItem>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_checklist_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<FranchiseChecklistRequest>,
) -> Result<(StatusCode, Json<Envelope<FranchiseChecklistItem>>), ApiError> {
    let caller = authorize(&state, &headers, "franchise:manage").await?;
    let item =
        service::create_checklist_item(&state.pool, &caller, ChecklistInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(FranchiseChecklistItem::from(item)),
    ))
}

/// `GET /api/v1/franchise/checklist-items/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/franchise/checklist-items/{id}",
    tag = "franchise",
    description = "Get one checklist item; another center item answers FRANCHISE_CHECKLIST_ITEM_NOT_FOUND. Requires permission franchise:read.",
    params(("id" = String, Path, description = "Checklist item id")),
    responses((status = 200, description = "Checklist item", body = Envelope<FranchiseChecklistItem>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_checklist_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item_id): Path<String>,
) -> Result<Json<Envelope<FranchiseChecklistItem>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:read").await?;
    let item = service::get_checklist_item(&state.pool, &caller, &item_id).await?;
    Ok(Envelope::ok(FranchiseChecklistItem::from(item)))
}

/// `PUT /api/v1/franchise/checklist-items/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/franchise/checklist-items/{id}",
    tag = "franchise",
    description = "Replace one checklist item. Requires permission franchise:manage.",
    params(("id" = String, Path, description = "Checklist item id")),
    request_body = FranchiseChecklistRequest,
    responses((status = 200, description = "Updated checklist item", body = Envelope<FranchiseChecklistItem>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_checklist_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item_id): Path<String>,
    Json(request): Json<FranchiseChecklistRequest>,
) -> Result<Json<Envelope<FranchiseChecklistItem>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:manage").await?;
    let item = service::update_checklist_item(
        &state.pool,
        &caller,
        &item_id,
        ChecklistInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(FranchiseChecklistItem::from(item)))
}

/// `POST /api/v1/franchise/checklist-items/{id}/transition`.
#[utoipa::path(
    post,
    path = "/api/v1/franchise/checklist-items/{id}/transition",
    tag = "franchise",
    description = "Move one checklist item along pending/in_progress/done/blocked/waived; done stamps the completion time and reopening clears it. Requires permission franchise:manage.",
    params(("id" = String, Path, description = "Checklist item id")),
    request_body = FranchiseTransitionRequest,
    responses((status = 200, description = "Updated checklist item", body = Envelope<FranchiseChecklistItem>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn transition_checklist_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item_id): Path<String>,
    Json(request): Json<FranchiseTransitionRequest>,
) -> Result<Json<Envelope<FranchiseChecklistItem>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:manage").await?;
    let item =
        service::transition_checklist_item(&state.pool, &caller, &item_id, &request.to_status)
            .await?;
    Ok(Envelope::ok(FranchiseChecklistItem::from(item)))
}

/// `DELETE /api/v1/franchise/checklist-items/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/franchise/checklist-items/{id}",
    tag = "franchise",
    description = "Soft-delete one checklist item. Requires permission franchise:manage.",
    params(("id" = String, Path, description = "Checklist item id")),
    responses((status = 200, description = "Deleted checklist item", body = Envelope<FranchiseChecklistItem>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_checklist_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item_id): Path<String>,
) -> Result<Json<Envelope<FranchiseChecklistItem>>, ApiError> {
    let caller = authorize(&state, &headers, "franchise:manage").await?;
    let item = service::delete_checklist_item(&state.pool, &caller, &item_id).await?;
    Ok(Envelope::ok(FranchiseChecklistItem::from(item)))
}
