//! HTTP handlers for the multi-center /
//! multi-brand registry (feature 50): managers
//! create and move brand profiles, register and
//! activate hostnames, and write message
//! templates; coordinators read the registry.
//! One public endpoint resolves an active
//! hostname to the active brand display fields.
//! The service layer owns validation, lifecycles
//! and placeholder rules; these handlers
//! authenticate, check the permission plus a
//! matrix role and center scope, and map DTOs.
//!
//! RBAC: `branding:read` for `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER` and `CLASS_COORDINATOR`;
//! `branding:manage` for `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER`. No domain is bought, no
//! DNS record is checked and no template is
//! rendered or sent by this slice; audit rows
//! carry slugs, kinds, statuses and counts only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::branding::repository::{
    BrandRow, DomainRow, ResolvedBrandRow, SummaryRow, TemplateRow,
};
use crate::modules::branding::service::{
    self, BrandInput, BrandListQuery, Caller, DomainInput, DomainListQuery, TemplateInput,
    TemplateListQuery,
};

/// Roles that may read the brand registry; the
/// service narrows management writes to
/// `SUPER_ADMIN` and `ACADEMIC_MANAGER`.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One brand profile of the center.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BrandProfile {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub display_name: String,
    pub tagline: Option<String>,
    /// `#rrggbb` hex color.
    pub primary_color: String,
    /// `#rrggbb` hex color.
    pub accent_color: String,
    /// https URL or root-relative path; no file
    /// is stored by this slice.
    pub logo_url: Option<String>,
    pub logo_text: Option<String>,
    pub favicon_url: Option<String>,
    pub contact_email: Option<String>,
    pub contact_phone: Option<String>,
    /// `draft`, `active` or `archived`.
    pub status: String,
    pub is_default: bool,
    pub domains_total: i64,
    pub domains_active: i64,
    pub templates_total: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<BrandRow> for BrandProfile {
    fn from(row: BrandRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            slug: row.slug,
            display_name: row.display_name,
            tagline: row.tagline,
            primary_color: row.primary_color,
            accent_color: row.accent_color,
            logo_url: row.logo_url,
            logo_text: row.logo_text,
            favicon_url: row.favicon_url,
            contact_email: row.contact_email,
            contact_phone: row.contact_phone,
            status: row.status,
            is_default: row.is_default,
            domains_total: row.domains_total,
            domains_active: row.domains_active,
            templates_total: row.templates_total,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one brand profile. Omit
/// `slug` to derive it from the name and
/// `displayName` to reuse the name.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BrandProfileRequest {
    pub name: String,
    /// 3-64 lowercase letters, digits or inner
    /// hyphens; derived from the name when
    /// omitted.
    pub slug: Option<String>,
    pub display_name: Option<String>,
    pub tagline: Option<String>,
    /// `#rrggbb` hex color.
    pub primary_color: Option<String>,
    /// `#rrggbb` hex color.
    pub accent_color: Option<String>,
    pub logo_url: Option<String>,
    pub logo_text: Option<String>,
    pub favicon_url: Option<String>,
    pub contact_email: Option<String>,
    pub contact_phone: Option<String>,
}

impl From<BrandProfileRequest> for BrandInput {
    fn from(request: BrandProfileRequest) -> Self {
        Self {
            name: request.name,
            slug: request.slug,
            display_name: request.display_name,
            tagline: request.tagline,
            primary_color: request.primary_color,
            accent_color: request.accent_color,
            logo_url: request.logo_url,
            logo_text: request.logo_text,
            favicon_url: request.favicon_url,
            contact_email: request.contact_email,
            contact_phone: request.contact_phone,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListBrandsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `draft`, `active` or `archived`.
    pub status: Option<String>,
}

/// One registered hostname of a brand.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BrandDomain {
    pub id: String,
    pub brand_id: String,
    pub brand_slug: Option<String>,
    pub hostname: String,
    /// `subdomain` or `custom_domain`.
    pub kind: String,
    /// `pending_verification`, `verified`,
    /// `active` or `disabled`.
    pub status: String,
    /// DNS TXT value to publish for ownership
    /// proof; no DNS check runs in this slice.
    pub verification_code: String,
    pub is_primary: bool,
    pub verified_at: Option<String>,
    pub activated_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<DomainRow> for BrandDomain {
    fn from(row: DomainRow) -> Self {
        Self {
            id: row.id,
            brand_id: row.brand_id,
            brand_slug: row.brand_slug,
            hostname: row.hostname,
            kind: row.kind,
            status: row.status,
            verification_code: row.verification_code,
            is_primary: row.is_primary,
            verified_at: row.verified_at,
            activated_at: row.activated_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Register one hostname for a brand. The
/// hostname is a bare DNS name and is unique
/// across the whole platform.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateBrandDomainRequest {
    pub brand_id: String,
    pub hostname: String,
    /// `subdomain` or `custom_domain`; defaults
    /// to `custom_domain`.
    pub kind: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListBrandDomainsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `pending_verification`, `verified`,
    /// `active` or `disabled`.
    pub status: Option<String>,
    pub brand_id: Option<String>,
}

/// One message template of a brand.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BrandTemplate {
    pub id: String,
    pub brand_id: String,
    pub brand_slug: Option<String>,
    /// `email`, `certificate`, `invoice` or
    /// `receipt`.
    pub kind: String,
    pub name: String,
    pub subject: Option<String>,
    /// Template body with `{{placeholder}}`
    /// markers from the documented allowlist.
    pub body: String,
    /// `draft`, `active` or `archived`.
    pub status: String,
    pub is_default: bool,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<TemplateRow> for BrandTemplate {
    fn from(row: TemplateRow) -> Self {
        Self {
            id: row.id,
            brand_id: row.brand_id,
            brand_slug: row.brand_slug,
            kind: row.kind,
            name: row.name,
            subject: row.subject,
            body: row.body,
            status: row.status,
            is_default: row.is_default,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Create or replace one message template.
/// Email templates require a subject; subject
/// and body placeholders must be on the
/// allowlist.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BrandTemplateRequest {
    pub brand_id: String,
    /// `email`, `certificate`, `invoice` or
    /// `receipt`.
    pub kind: String,
    pub name: String,
    pub subject: Option<String>,
    pub body: String,
}

impl From<BrandTemplateRequest> for TemplateInput {
    fn from(request: BrandTemplateRequest) -> Self {
        Self {
            brand_id: request.brand_id,
            kind: request.kind,
            name: request.name,
            subject: request.subject,
            body: request.body,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListBrandTemplatesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `draft`, `active` or `archived`.
    pub status: Option<String>,
    /// `email`, `certificate`, `invoice` or
    /// `receipt`.
    pub kind: Option<String>,
    pub brand_id: Option<String>,
}

/// Registry counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BrandingSummary {
    pub brands_total: i64,
    pub brands_draft: i64,
    pub brands_active: i64,
    pub brands_archived: i64,
    pub has_default_brand: bool,
    pub domains_total: i64,
    pub domains_pending: i64,
    pub domains_verified: i64,
    pub domains_active: i64,
    pub domains_disabled: i64,
    pub templates_total: i64,
    pub templates_draft: i64,
    pub templates_active: i64,
    pub templates_archived: i64,
    pub latest_brand_at: Option<String>,
}

impl From<SummaryRow> for BrandingSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            brands_total: row.brands_total,
            brands_draft: row.brands_draft,
            brands_active: row.brands_active,
            brands_archived: row.brands_archived,
            has_default_brand: row.has_default_brand,
            domains_total: row.domains_total,
            domains_pending: row.domains_pending,
            domains_verified: row.domains_verified,
            domains_active: row.domains_active,
            domains_disabled: row.domains_disabled,
            templates_total: row.templates_total,
            templates_draft: row.templates_draft,
            templates_active: row.templates_active,
            templates_archived: row.templates_archived,
            latest_brand_at: row.latest_brand_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ResolveBrandQuery {
    /// Bare DNS hostname to resolve.
    pub hostname: String,
}

/// Public brand display fields for one active
/// hostname.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedBrand {
    pub center_slug: String,
    pub brand_slug: String,
    pub display_name: String,
    pub tagline: Option<String>,
    pub primary_color: String,
    pub accent_color: String,
    pub logo_url: Option<String>,
    pub logo_text: Option<String>,
    pub favicon_url: Option<String>,
    pub contact_email: Option<String>,
    pub contact_phone: Option<String>,
    pub hostname: String,
}

impl From<ResolvedBrandRow> for ResolvedBrand {
    fn from(row: ResolvedBrandRow) -> Self {
        Self {
            center_slug: row.center_slug,
            brand_slug: row.brand_slug,
            display_name: row.display_name,
            tagline: row.tagline,
            primary_color: row.primary_color,
            accent_color: row.accent_color,
            logo_url: row.logo_url,
            logo_text: row.logo_text,
            favicon_url: row.favicon_url,
            contact_email: row.contact_email,
            contact_phone: row.contact_phone,
            hostname: row.hostname,
        }
    }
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
// Brand profile handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/branding/brands`.
#[utoipa::path(
    get,
    path = "/api/v1/branding/brands",
    tag = "branding",
    description = "List the center brand profiles, default first then newest, optionally filtered by status, with hostname and template counts. Requires permission branding:read.",
    params(ListBrandsQuery),
    responses((status = 200, description = "Brand profile page", body = Envelope<Vec<BrandProfile>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_brands(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListBrandsQuery>,
) -> Result<Json<Envelope<Vec<BrandProfile>>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (brands, total) = service::list_brands(
        &state.pool,
        &caller,
        BrandListQuery {
            status: query.status.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        brands.into_iter().map(BrandProfile::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/branding/brands`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/brands",
    tag = "branding",
    description = "Create one draft brand profile for the center; omit slug to derive it from the name. A duplicate slug answers 409 BRAND_SLUG_ALREADY_EXISTS. Requires permission branding:manage.",
    request_body = BrandProfileRequest,
    responses((status = 201, description = "Created brand profile", body = Envelope<BrandProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_brand(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<BrandProfileRequest>,
) -> Result<(StatusCode, Json<Envelope<BrandProfile>>), ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let brand = service::create_brand(&state.pool, &caller, BrandInput::from(request)).await?;
    Ok((StatusCode::CREATED, Envelope::ok(BrandProfile::from(brand))))
}

/// `GET /api/v1/branding/brands/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/branding/brands/{id}",
    tag = "branding",
    description = "Get one brand profile of the center; another center's brand answers BRAND_NOT_FOUND. Requires permission branding:read.",
    params(("id" = String, Path, description = "Brand profile id")),
    responses((status = 200, description = "Brand profile", body = Envelope<BrandProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_brand(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(brand_id): Path<String>,
) -> Result<Json<Envelope<BrandProfile>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:read").await?;
    let brand = service::get_brand(&state.pool, &caller, &brand_id).await?;
    Ok(Envelope::ok(BrandProfile::from(brand)))
}

/// `PUT /api/v1/branding/brands/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/branding/brands/{id}",
    tag = "branding",
    description = "Replace one draft or active brand profile; an archived brand answers 422 BRAND_INVALID_TRANSITION and a duplicate slug 409 BRAND_SLUG_ALREADY_EXISTS. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand profile id")),
    request_body = BrandProfileRequest,
    responses((status = 200, description = "Updated brand profile", body = Envelope<BrandProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_brand(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(brand_id): Path<String>,
    Json(request): Json<BrandProfileRequest>,
) -> Result<Json<Envelope<BrandProfile>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let brand =
        service::update_brand(&state.pool, &caller, &brand_id, BrandInput::from(request)).await?;
    Ok(Envelope::ok(BrandProfile::from(brand)))
}

/// `POST /api/v1/branding/brands/{id}/activate`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/brands/{id}/activate",
    tag = "branding",
    description = "Activate one draft brand profile. Other states answer 422 BRAND_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand profile id")),
    responses((status = 200, description = "Activated brand profile", body = Envelope<BrandProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn activate_brand(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(brand_id): Path<String>,
) -> Result<Json<Envelope<BrandProfile>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let brand = service::set_brand_status(&state.pool, &caller, &brand_id, "active").await?;
    Ok(Envelope::ok(BrandProfile::from(brand)))
}

/// `POST /api/v1/branding/brands/{id}/archive`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/brands/{id}/archive",
    tag = "branding",
    description = "Archive one active brand profile; the default brand answers 422 BRAND_IS_DEFAULT and other states 422 BRAND_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand profile id")),
    responses((status = 200, description = "Archived brand profile", body = Envelope<BrandProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn archive_brand(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(brand_id): Path<String>,
) -> Result<Json<Envelope<BrandProfile>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let brand = service::set_brand_status(&state.pool, &caller, &brand_id, "archived").await?;
    Ok(Envelope::ok(BrandProfile::from(brand)))
}

/// `POST /api/v1/branding/brands/{id}/restore`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/brands/{id}/restore",
    tag = "branding",
    description = "Restore one archived brand profile back to draft. Other states answer 422 BRAND_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand profile id")),
    responses((status = 200, description = "Restored brand profile", body = Envelope<BrandProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn restore_brand(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(brand_id): Path<String>,
) -> Result<Json<Envelope<BrandProfile>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let brand = service::set_brand_status(&state.pool, &caller, &brand_id, "draft").await?;
    Ok(Envelope::ok(BrandProfile::from(brand)))
}

/// `POST /api/v1/branding/brands/{id}/set-default`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/brands/{id}/set-default",
    tag = "branding",
    description = "Make one active brand profile the center default, clearing the previous default. A non-active brand answers 422 BRAND_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand profile id")),
    responses((status = 200, description = "Default brand profile", body = Envelope<BrandProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn set_default_brand(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(brand_id): Path<String>,
) -> Result<Json<Envelope<BrandProfile>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let brand = service::set_default_brand(&state.pool, &caller, &brand_id).await?;
    Ok(Envelope::ok(BrandProfile::from(brand)))
}

/// `DELETE /api/v1/branding/brands/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/branding/brands/{id}",
    tag = "branding",
    description = "Soft-delete one draft or archived brand profile; an active brand answers 422 BRAND_INVALID_TRANSITION and the default brand 422 BRAND_IS_DEFAULT. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand profile id")),
    responses((status = 200, description = "Deleted brand profile", body = Envelope<BrandProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_brand(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(brand_id): Path<String>,
) -> Result<Json<Envelope<BrandProfile>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let brand = service::delete_brand(&state.pool, &caller, &brand_id).await?;
    Ok(Envelope::ok(BrandProfile::from(brand)))
}

// ---------------------------------------------------------------------
// Brand hostname handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/branding/domains`.
#[utoipa::path(
    get,
    path = "/api/v1/branding/domains",
    tag = "branding",
    description = "List the center registered hostnames, primary first then newest, optionally filtered by status and brand. Requires permission branding:read.",
    params(ListBrandDomainsQuery),
    responses((status = 200, description = "Brand hostname page", body = Envelope<Vec<BrandDomain>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_domains(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListBrandDomainsQuery>,
) -> Result<Json<Envelope<Vec<BrandDomain>>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (domains, total) = service::list_domains(
        &state.pool,
        &caller,
        DomainListQuery {
            status: query.status.as_deref(),
            brand_id: query.brand_id.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        domains.into_iter().map(BrandDomain::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/branding/domains`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/domains",
    tag = "branding",
    description = "Register one hostname for a brand and issue its DNS TXT verification code. A hostname already registered anywhere on the platform answers 409 BRAND_HOSTNAME_ALREADY_EXISTS. Requires permission branding:manage.",
    request_body = CreateBrandDomainRequest,
    responses((status = 201, description = "Registered brand hostname", body = Envelope<BrandDomain>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateBrandDomainRequest>,
) -> Result<(StatusCode, Json<Envelope<BrandDomain>>), ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let domain = service::create_domain(
        &state.pool,
        &caller,
        DomainInput {
            brand_id: request.brand_id,
            hostname: request.hostname,
            kind: request.kind,
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(BrandDomain::from(domain))))
}

/// `GET /api/v1/branding/domains/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/branding/domains/{id}",
    tag = "branding",
    description = "Get one registered hostname of the center; another center's hostname answers BRAND_DOMAIN_NOT_FOUND. Requires permission branding:read.",
    params(("id" = String, Path, description = "Brand hostname id")),
    responses((status = 200, description = "Brand hostname", body = Envelope<BrandDomain>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(domain_id): Path<String>,
) -> Result<Json<Envelope<BrandDomain>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:read").await?;
    let domain = service::get_domain(&state.pool, &caller, &domain_id).await?;
    Ok(Envelope::ok(BrandDomain::from(domain)))
}

/// `POST /api/v1/branding/domains/{id}/verify`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/domains/{id}/verify",
    tag = "branding",
    description = "Mark one pending or disabled hostname verified after staff check the DNS TXT record by hand; no DNS lookup runs in this slice. Other states answer 422 BRAND_DOMAIN_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand hostname id")),
    responses((status = 200, description = "Verified brand hostname", body = Envelope<BrandDomain>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn verify_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(domain_id): Path<String>,
) -> Result<Json<Envelope<BrandDomain>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let domain = service::set_domain_status(&state.pool, &caller, &domain_id, "verified").await?;
    Ok(Envelope::ok(BrandDomain::from(domain)))
}

/// `POST /api/v1/branding/domains/{id}/activate`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/domains/{id}/activate",
    tag = "branding",
    description = "Activate one verified hostname so it resolves publicly; the brand itself must be active. Other states answer 422 BRAND_DOMAIN_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand hostname id")),
    responses((status = 200, description = "Activated brand hostname", body = Envelope<BrandDomain>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn activate_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(domain_id): Path<String>,
) -> Result<Json<Envelope<BrandDomain>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let domain = service::set_domain_status(&state.pool, &caller, &domain_id, "active").await?;
    Ok(Envelope::ok(BrandDomain::from(domain)))
}

/// `POST /api/v1/branding/domains/{id}/disable`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/domains/{id}/disable",
    tag = "branding",
    description = "Disable one active hostname so it stops resolving publicly. Other states answer 422 BRAND_DOMAIN_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand hostname id")),
    responses((status = 200, description = "Disabled brand hostname", body = Envelope<BrandDomain>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn disable_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(domain_id): Path<String>,
) -> Result<Json<Envelope<BrandDomain>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let domain = service::set_domain_status(&state.pool, &caller, &domain_id, "disabled").await?;
    Ok(Envelope::ok(BrandDomain::from(domain)))
}

/// `POST /api/v1/branding/domains/{id}/set-primary`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/domains/{id}/set-primary",
    tag = "branding",
    description = "Make one active hostname the primary hostname of its brand, clearing the previous primary. A non-active hostname answers 422 BRAND_DOMAIN_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand hostname id")),
    responses((status = 200, description = "Primary brand hostname", body = Envelope<BrandDomain>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn set_primary_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(domain_id): Path<String>,
) -> Result<Json<Envelope<BrandDomain>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let domain = service::set_primary_domain(&state.pool, &caller, &domain_id).await?;
    Ok(Envelope::ok(BrandDomain::from(domain)))
}

/// `DELETE /api/v1/branding/domains/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/branding/domains/{id}",
    tag = "branding",
    description = "Soft-delete one non-active hostname, freeing it platform-wide; an active hostname answers 422 BRAND_DOMAIN_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand hostname id")),
    responses((status = 200, description = "Deleted brand hostname", body = Envelope<BrandDomain>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(domain_id): Path<String>,
) -> Result<Json<Envelope<BrandDomain>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let domain = service::delete_domain(&state.pool, &caller, &domain_id).await?;
    Ok(Envelope::ok(BrandDomain::from(domain)))
}

// ---------------------------------------------------------------------
// Brand template handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/branding/templates`.
#[utoipa::path(
    get,
    path = "/api/v1/branding/templates",
    tag = "branding",
    description = "List the center message templates, default first then newest, optionally filtered by status, kind and brand. Requires permission branding:read.",
    params(ListBrandTemplatesQuery),
    responses((status = 200, description = "Brand template page", body = Envelope<Vec<BrandTemplate>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_templates(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListBrandTemplatesQuery>,
) -> Result<Json<Envelope<Vec<BrandTemplate>>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (templates, total) = service::list_templates(
        &state.pool,
        &caller,
        TemplateListQuery {
            status: query.status.as_deref(),
            kind: query.kind.as_deref(),
            brand_id: query.brand_id.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        templates.into_iter().map(BrandTemplate::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/branding/templates`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/templates",
    tag = "branding",
    description = "Create one draft message template for a brand. Email templates require a subject and every placeholder must be on the allowlist, otherwise 422 BRAND_TEMPLATE_UNKNOWN_PLACEHOLDER. Requires permission branding:manage.",
    request_body = BrandTemplateRequest,
    responses((status = 201, description = "Created brand template", body = Envelope<BrandTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<BrandTemplateRequest>,
) -> Result<(StatusCode, Json<Envelope<BrandTemplate>>), ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let template =
        service::create_template(&state.pool, &caller, TemplateInput::from(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(BrandTemplate::from(template)),
    ))
}

/// `GET /api/v1/branding/templates/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/branding/templates/{id}",
    tag = "branding",
    description = "Get one message template of the center; another center's template answers BRAND_TEMPLATE_NOT_FOUND. Requires permission branding:read.",
    params(("id" = String, Path, description = "Brand template id")),
    responses((status = 200, description = "Brand template", body = Envelope<BrandTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<Json<Envelope<BrandTemplate>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:read").await?;
    let template = service::get_template(&state.pool, &caller, &template_id).await?;
    Ok(Envelope::ok(BrandTemplate::from(template)))
}

/// `PUT /api/v1/branding/templates/{id}`.
#[utoipa::path(
    put,
    path = "/api/v1/branding/templates/{id}",
    tag = "branding",
    description = "Replace one draft or active message template; an archived template answers 422 BRAND_TEMPLATE_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand template id")),
    request_body = BrandTemplateRequest,
    responses((status = 200, description = "Updated brand template", body = Envelope<BrandTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    Json(request): Json<BrandTemplateRequest>,
) -> Result<Json<Envelope<BrandTemplate>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let template = service::update_template(
        &state.pool,
        &caller,
        &template_id,
        TemplateInput::from(request),
    )
    .await?;
    Ok(Envelope::ok(BrandTemplate::from(template)))
}

/// `POST /api/v1/branding/templates/{id}/activate`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/templates/{id}/activate",
    tag = "branding",
    description = "Activate one draft message template. Other states answer 422 BRAND_TEMPLATE_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand template id")),
    responses((status = 200, description = "Activated brand template", body = Envelope<BrandTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn activate_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<Json<Envelope<BrandTemplate>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let template =
        service::set_template_status(&state.pool, &caller, &template_id, "active").await?;
    Ok(Envelope::ok(BrandTemplate::from(template)))
}

/// `POST /api/v1/branding/templates/{id}/archive`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/templates/{id}/archive",
    tag = "branding",
    description = "Archive one active message template, clearing its default flag. Other states answer 422 BRAND_TEMPLATE_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand template id")),
    responses((status = 200, description = "Archived brand template", body = Envelope<BrandTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn archive_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<Json<Envelope<BrandTemplate>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let template =
        service::set_template_status(&state.pool, &caller, &template_id, "archived").await?;
    Ok(Envelope::ok(BrandTemplate::from(template)))
}

/// `POST /api/v1/branding/templates/{id}/restore`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/templates/{id}/restore",
    tag = "branding",
    description = "Restore one archived message template back to draft. Other states answer 422 BRAND_TEMPLATE_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand template id")),
    responses((status = 200, description = "Restored brand template", body = Envelope<BrandTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn restore_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<Json<Envelope<BrandTemplate>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let template =
        service::set_template_status(&state.pool, &caller, &template_id, "draft").await?;
    Ok(Envelope::ok(BrandTemplate::from(template)))
}

/// `POST /api/v1/branding/templates/{id}/set-default`.
#[utoipa::path(
    post,
    path = "/api/v1/branding/templates/{id}/set-default",
    tag = "branding",
    description = "Make one active template the default for its brand and kind, clearing the previous default. A non-active template answers 422 BRAND_TEMPLATE_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand template id")),
    responses((status = 200, description = "Default brand template", body = Envelope<BrandTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn set_default_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<Json<Envelope<BrandTemplate>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let template = service::set_default_template(&state.pool, &caller, &template_id).await?;
    Ok(Envelope::ok(BrandTemplate::from(template)))
}

/// `DELETE /api/v1/branding/templates/{id}`.
#[utoipa::path(
    delete,
    path = "/api/v1/branding/templates/{id}",
    tag = "branding",
    description = "Soft-delete one draft or archived message template; an active template answers 422 BRAND_TEMPLATE_INVALID_TRANSITION. Requires permission branding:manage.",
    params(("id" = String, Path, description = "Brand template id")),
    responses((status = 200, description = "Deleted brand template", body = Envelope<BrandTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<Json<Envelope<BrandTemplate>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:manage").await?;
    let template = service::delete_template(&state.pool, &caller, &template_id).await?;
    Ok(Envelope::ok(BrandTemplate::from(template)))
}

// ---------------------------------------------------------------------
// Summary and public resolve handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/branding/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/branding/summary",
    tag = "branding",
    description = "Registry counts for the center: brands, hostnames and templates by status. Requires permission branding:read.",
    responses((status = 200, description = "Branding summary", body = Envelope<BrandingSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn branding_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<BrandingSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "branding:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(BrandingSummary::from(summary)))
}

/// `GET /api/v1/public/branding`.
#[utoipa::path(
    get,
    path = "/api/v1/public/branding",
    tag = "branding",
    description = "Public hostname resolve: an active hostname behind an active brand returns the brand display fields; anything else answers 404 BRAND_NOT_RESOLVED. No authentication.",
    params(ResolveBrandQuery),
    responses((status = 200, description = "Resolved brand", body = Envelope<ResolvedBrand>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn resolve_brand(
    State(state): State<AppState>,
    Query(query): Query<ResolveBrandQuery>,
) -> Result<Json<Envelope<ResolvedBrand>>, ApiError> {
    let resolved = service::resolve_brand(&state.pool, &query.hostname).await?;
    Ok(Envelope::ok(ResolvedBrand::from(resolved)))
}
