//! HTTP handlers for referral and loyalty
//! points (feature 68): managers configure the
//! center program, issue referral codes, record
//! and move referrals, adjust points and decide
//! redemptions; coordinators read the registry.
//! The service layer owns validation, anti-fraud
//! guards, lifecycles and balance moves; these
//! handlers authenticate, check the permission
//! plus a matrix role and center scope, and map
//! DTOs.
//!
//! RBAC: `loyalty:read` for `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER` and `CLASS_COORDINATOR`;
//! `loyalty:manage` for `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER`. Points are never applied
//! to a real invoice by this slice; audit rows
//! carry statuses, point counts and values only.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::loyalty::repository::{
    PointAccountRow, PointEntryRow, RedemptionRow, ReferralCodeRow, ReferralRow, SettingsRow,
    SummaryRow,
};
use crate::modules::loyalty::service::{
    self, AdjustmentInput, Caller, CodeInput, CodeListQuery, EntryListQuery, RedemptionInput,
    RedemptionListQuery, ReferralInput, ReferralListQuery, SettingsInput,
};

/// Roles that may read the referral program;
/// the service narrows management writes to
/// `SUPER_ADMIN` and `ACADEMIC_MANAGER`.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Center referral program settings. A center
/// that never saved settings reads the defaults
/// with `isConfigured` false.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoyaltySettings {
    pub is_configured: bool,
    pub enabled: bool,
    pub referrer_points: i32,
    pub referee_points: i32,
    /// VND value of one point at redemption
    /// approval time.
    pub point_value_vnd: i64,
    pub min_redeem_points: i32,
    pub max_redeem_points: i32,
    /// Null means awarded points never expire.
    pub points_expiry_days: Option<i32>,
    pub monthly_referral_cap: i32,
    pub updated_at: Option<String>,
}

impl From<SettingsRow> for LoyaltySettings {
    fn from(row: SettingsRow) -> Self {
        Self {
            is_configured: row.is_configured,
            enabled: row.enabled,
            referrer_points: row.referrer_points,
            referee_points: row.referee_points,
            point_value_vnd: row.point_value_vnd,
            min_redeem_points: row.min_redeem_points,
            max_redeem_points: row.max_redeem_points,
            points_expiry_days: row.points_expiry_days,
            monthly_referral_cap: row.monthly_referral_cap,
            updated_at: row.updated_at,
        }
    }
}

/// Replace the center program settings; omitted
/// fields keep their current values.
/// `pointsExpiryDays` accepts null for no expiry.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateLoyaltySettingsRequest {
    pub enabled: Option<bool>,
    pub referrer_points: Option<i32>,
    pub referee_points: Option<i32>,
    pub point_value_vnd: Option<i64>,
    pub min_redeem_points: Option<i32>,
    pub max_redeem_points: Option<i32>,
    #[serde(default, deserialize_with = "double_option")]
    pub points_expiry_days: Option<Option<i32>>,
    pub monthly_referral_cap: Option<i32>,
}

/// Distinguishes an omitted field from an
/// explicit null for `pointsExpiryDays`.
#[expect(
    clippy::option_option,
    reason = "tri-state settings field: absent vs explicit null vs value"
)]
fn double_option<'de, D>(deserializer: D) -> Result<Option<Option<i32>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::deserialize(deserializer)?))
}

/// One referral code issued to a member.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReferralCode {
    pub id: String,
    pub owner_name: String,
    pub owner_code: Option<String>,
    pub code: String,
    /// `active`, `paused` or `revoked`.
    pub status: String,
    pub max_uses: Option<i32>,
    pub usage_count: i32,
    pub referrals_total: i64,
    pub referrals_rewarded: i64,
    pub expires_at: Option<String>,
    pub revoked_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<ReferralCodeRow> for ReferralCode {
    fn from(row: ReferralCodeRow) -> Self {
        Self {
            id: row.id,
            owner_name: row.owner_name,
            owner_code: row.owner_code,
            code: row.code,
            status: row.status,
            max_uses: row.max_uses,
            usage_count: row.usage_count,
            referrals_total: row.referrals_total,
            referrals_rewarded: row.referrals_rewarded,
            expires_at: row.expires_at,
            revoked_at: row.revoked_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Issue one referral code. Omit `code` to
/// generate a readable one from the owner name.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateReferralCodeRequest {
    pub owner_name: String,
    pub owner_code: Option<String>,
    /// 4-32 uppercase letters, digits or inner
    /// hyphens; generated when omitted.
    pub code: Option<String>,
    pub max_uses: Option<i32>,
    pub expires_in_days: Option<i32>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListReferralCodesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `active`, `paused` or `revoked`.
    pub status: Option<String>,
}

/// One recorded referral between two members.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Referral {
    pub id: String,
    pub code_id: String,
    pub code: Option<String>,
    pub referrer_name: String,
    pub referrer_code: Option<String>,
    pub referee_name: String,
    pub referee_code: Option<String>,
    /// `pending`, `qualified`, `rewarded`,
    /// `rejected` or `cancelled`.
    pub status: String,
    /// Points awarded at reward time; zero before.
    pub referrer_points: i32,
    pub referee_points: i32,
    pub note: Option<String>,
    pub qualified_at: Option<String>,
    pub rewarded_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<ReferralRow> for Referral {
    fn from(row: ReferralRow) -> Self {
        Self {
            id: row.id,
            code_id: row.code_id,
            code: row.code,
            referrer_name: row.referrer_name,
            referrer_code: row.referrer_code,
            referee_name: row.referee_name,
            referee_code: row.referee_code,
            status: row.status,
            referrer_points: row.referrer_points,
            referee_points: row.referee_points,
            note: row.note,
            qualified_at: row.qualified_at,
            rewarded_at: row.rewarded_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Record one referral under an active code.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateReferralRequest {
    pub code_id: String,
    pub referee_name: String,
    pub referee_code: Option<String>,
    pub note: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListReferralsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `pending`, `qualified`, `rewarded`,
    /// `rejected` or `cancelled`.
    pub status: Option<String>,
    pub code_id: Option<String>,
}

/// One member point account with its balance.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PointAccount {
    pub id: String,
    pub member_name: String,
    pub member_code: Option<String>,
    pub balance: i32,
    pub lifetime_earned: i32,
    pub lifetime_redeemed: i32,
    /// Points reserved by requested redemptions.
    pub pending_redemption_points: i64,
    pub created_at: String,
    pub updated_at: String,
}

impl From<PointAccountRow> for PointAccount {
    fn from(row: PointAccountRow) -> Self {
        Self {
            id: row.id,
            member_name: row.member_name,
            member_code: row.member_code,
            balance: row.balance,
            lifetime_earned: row.lifetime_earned,
            lifetime_redeemed: row.lifetime_redeemed,
            pending_redemption_points: row.pending_redemption_points,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListPointAccountsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// One ledger entry moving a member balance.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PointEntry {
    pub id: String,
    pub account_id: String,
    pub member_name: String,
    pub member_code: Option<String>,
    /// `earn`, `redeem`, `adjust` or `expire`.
    pub entry_type: String,
    /// Signed points: positive credits, negative
    /// debits.
    pub points: i32,
    pub balance_after: i32,
    /// `referral`, `manual` or `redemption`.
    pub source_type: String,
    pub source_id: Option<String>,
    pub reason: Option<String>,
    pub expires_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
}

impl From<PointEntryRow> for PointEntry {
    fn from(row: PointEntryRow) -> Self {
        Self {
            id: row.id,
            account_id: row.account_id,
            member_name: row.member_name,
            member_code: row.member_code,
            entry_type: row.entry_type,
            points: row.points,
            balance_after: row.balance_after,
            source_type: row.source_type,
            source_id: row.source_id,
            reason: row.reason,
            expires_at: row.expires_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListPointEntriesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `earn`, `redeem`, `adjust` or `expire`.
    pub entry_type: Option<String>,
    pub member_name: Option<String>,
    pub member_code: Option<String>,
}

/// Manual point adjustment; a reason is
/// required and debits never overdraw.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdjustPointsRequest {
    pub member_name: String,
    pub member_code: Option<String>,
    /// Signed, non-zero, within 100000.
    pub points: i32,
    pub reason: String,
}

/// One redemption request against a balance.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PointRedemption {
    pub id: String,
    pub account_id: String,
    pub member_name: String,
    pub member_code: Option<String>,
    pub points: i32,
    /// VND value stamped at approval; zero before.
    pub value_vnd: i64,
    /// `requested`, `approved`, `applied`,
    /// `rejected` or `cancelled`.
    pub status: String,
    pub note: Option<String>,
    pub decided_at: Option<String>,
    pub applied_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<RedemptionRow> for PointRedemption {
    fn from(row: RedemptionRow) -> Self {
        Self {
            id: row.id,
            account_id: row.account_id,
            member_name: row.member_name,
            member_code: row.member_code,
            points: row.points,
            value_vnd: row.value_vnd,
            status: row.status,
            note: row.note,
            decided_at: row.decided_at,
            applied_at: row.applied_at,
            created_by_name: row.created_by_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Request one redemption within the center
/// limits; points move only at approval.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreatePointRedemptionRequest {
    pub member_name: String,
    pub member_code: Option<String>,
    pub points: i32,
    pub note: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListPointRedemptionsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `requested`, `approved`, `applied`,
    /// `rejected` or `cancelled`.
    pub status: Option<String>,
}

/// Program counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoyaltySummary {
    pub codes_total: i64,
    pub codes_active: i64,
    pub referrals_total: i64,
    pub referrals_pending: i64,
    pub referrals_qualified: i64,
    pub referrals_rewarded: i64,
    pub referrals_rejected: i64,
    pub referrals_cancelled: i64,
    pub accounts_total: i64,
    pub points_outstanding: i64,
    pub points_earned_total: i64,
    pub points_redeemed_total: i64,
    pub redemptions_total: i64,
    pub redemptions_requested: i64,
    pub redemptions_approved: i64,
    pub redemptions_applied: i64,
    pub redeemed_value_vnd: i64,
    pub latest_referral_at: Option<String>,
}

impl From<SummaryRow> for LoyaltySummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            codes_total: row.codes_total,
            codes_active: row.codes_active,
            referrals_total: row.referrals_total,
            referrals_pending: row.referrals_pending,
            referrals_qualified: row.referrals_qualified,
            referrals_rewarded: row.referrals_rewarded,
            referrals_rejected: row.referrals_rejected,
            referrals_cancelled: row.referrals_cancelled,
            accounts_total: row.accounts_total,
            points_outstanding: row.points_outstanding,
            points_earned_total: row.points_earned_total,
            points_redeemed_total: row.points_redeemed_total,
            redemptions_total: row.redemptions_total,
            redemptions_requested: row.redemptions_requested,
            redemptions_approved: row.redemptions_approved,
            redemptions_applied: row.redemptions_applied,
            redeemed_value_vnd: row.redeemed_value_vnd,
            latest_referral_at: row.latest_referral_at,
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
// Settings handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/loyalty/settings`.
#[utoipa::path(
    get,
    path = "/api/v1/loyalty/settings",
    tag = "loyalty",
    description = "Read the center referral program settings; a center that never saved settings reads the documented defaults with isConfigured false. Requires permission loyalty:read.",
    responses((status = 200, description = "Loyalty settings", body = Envelope<LoyaltySettings>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<LoyaltySettings>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:read").await?;
    let settings = service::get_settings(&state.pool, &caller).await?;
    Ok(Envelope::ok(LoyaltySettings::from(settings)))
}

/// `PUT /api/v1/loyalty/settings`.
#[utoipa::path(
    put,
    path = "/api/v1/loyalty/settings",
    tag = "loyalty",
    description = "Replace the center referral program settings (points per side, VND value of one point, redemption limits, point expiry, monthly per-code cap, enabled flag); omitted fields keep current values and pointsExpiryDays null means no expiry. Requires permission loyalty:manage.",
    request_body = UpdateLoyaltySettingsRequest,
    responses((status = 200, description = "Updated loyalty settings", body = Envelope<LoyaltySettings>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpdateLoyaltySettingsRequest>,
) -> Result<Json<Envelope<LoyaltySettings>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let settings = service::update_settings(
        &state.pool,
        &caller,
        SettingsInput {
            enabled: request.enabled,
            referrer_points: request.referrer_points,
            referee_points: request.referee_points,
            point_value_vnd: request.point_value_vnd,
            min_redeem_points: request.min_redeem_points,
            max_redeem_points: request.max_redeem_points,
            points_expiry_days: request.points_expiry_days,
            monthly_referral_cap: request.monthly_referral_cap,
        },
    )
    .await?;
    Ok(Envelope::ok(LoyaltySettings::from(settings)))
}

// ---------------------------------------------------------------------
// Referral code handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/loyalty/referral-codes`.
#[utoipa::path(
    get,
    path = "/api/v1/loyalty/referral-codes",
    tag = "loyalty",
    description = "List the center referral codes newest first, optionally filtered by status, with referral counts. Requires permission loyalty:read.",
    params(ListReferralCodesQuery),
    responses((status = 200, description = "Referral code page", body = Envelope<Vec<ReferralCode>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_referral_codes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListReferralCodesQuery>,
) -> Result<Json<Envelope<Vec<ReferralCode>>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (codes, total) = service::list_codes(
        &state.pool,
        &caller,
        CodeListQuery {
            status: query.status.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        codes.into_iter().map(ReferralCode::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/loyalty/referral-codes`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/referral-codes",
    tag = "loyalty",
    description = "Issue one referral code to a member, with an optional use cap and expiry; omit code to generate a readable one. A duplicate code answers 409 REFERRAL_CODE_ALREADY_EXISTS and a disabled program 422 LOYALTY_PROGRAM_DISABLED. Requires permission loyalty:manage.",
    request_body = CreateReferralCodeRequest,
    responses((status = 201, description = "Issued referral code", body = Envelope<ReferralCode>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_referral_code(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateReferralCodeRequest>,
) -> Result<(StatusCode, Json<Envelope<ReferralCode>>), ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let code = service::create_code(
        &state.pool,
        &caller,
        CodeInput {
            owner_name: request.owner_name,
            owner_code: request.owner_code,
            code: request.code,
            max_uses: request.max_uses,
            expires_in_days: request.expires_in_days,
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(ReferralCode::from(code))))
}

/// `GET /api/v1/loyalty/referral-codes/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/loyalty/referral-codes/{id}",
    tag = "loyalty",
    description = "Get one referral code of the center; another center's code answers REFERRAL_CODE_NOT_FOUND. Requires permission loyalty:read.",
    params(("id" = String, Path, description = "Referral code id")),
    responses((status = 200, description = "Referral code", body = Envelope<ReferralCode>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_referral_code(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(code_id): Path<String>,
) -> Result<Json<Envelope<ReferralCode>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:read").await?;
    let code = service::get_code(&state.pool, &caller, &code_id).await?;
    Ok(Envelope::ok(ReferralCode::from(code)))
}

/// `POST /api/v1/loyalty/referral-codes/{id}/pause`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/referral-codes/{id}/pause",
    tag = "loyalty",
    description = "Pause one active referral code; it refuses new referrals while recorded ones keep their lifecycle. Other states answer 422 REFERRAL_CODE_INVALID_TRANSITION. Requires permission loyalty:manage.",
    params(("id" = String, Path, description = "Referral code id")),
    responses((status = 200, description = "Paused referral code", body = Envelope<ReferralCode>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn pause_referral_code(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(code_id): Path<String>,
) -> Result<Json<Envelope<ReferralCode>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let code = service::set_code_status(&state.pool, &caller, &code_id, "paused").await?;
    Ok(Envelope::ok(ReferralCode::from(code)))
}

/// `POST /api/v1/loyalty/referral-codes/{id}/resume`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/referral-codes/{id}/resume",
    tag = "loyalty",
    description = "Resume one paused referral code. Other states answer 422 REFERRAL_CODE_INVALID_TRANSITION. Requires permission loyalty:manage.",
    params(("id" = String, Path, description = "Referral code id")),
    responses((status = 200, description = "Resumed referral code", body = Envelope<ReferralCode>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn resume_referral_code(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(code_id): Path<String>,
) -> Result<Json<Envelope<ReferralCode>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let code = service::set_code_status(&state.pool, &caller, &code_id, "active").await?;
    Ok(Envelope::ok(ReferralCode::from(code)))
}

/// `POST /api/v1/loyalty/referral-codes/{id}/revoke`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/referral-codes/{id}/revoke",
    tag = "loyalty",
    description = "Revoke one active or paused referral code; revocation is final. A revoked code answers 422 REFERRAL_CODE_INVALID_TRANSITION. Requires permission loyalty:manage.",
    params(("id" = String, Path, description = "Referral code id")),
    responses((status = 200, description = "Revoked referral code", body = Envelope<ReferralCode>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn revoke_referral_code(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(code_id): Path<String>,
) -> Result<Json<Envelope<ReferralCode>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let code = service::set_code_status(&state.pool, &caller, &code_id, "revoked").await?;
    Ok(Envelope::ok(ReferralCode::from(code)))
}

// ---------------------------------------------------------------------
// Referral handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/loyalty/referrals`.
#[utoipa::path(
    get,
    path = "/api/v1/loyalty/referrals",
    tag = "loyalty",
    description = "List referrals newest first, optionally filtered by status and code. Requires permission loyalty:read.",
    params(ListReferralsQuery),
    responses((status = 200, description = "Referral page", body = Envelope<Vec<Referral>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_referrals(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListReferralsQuery>,
) -> Result<Json<Envelope<Vec<Referral>>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (referrals, total) = service::list_referrals(
        &state.pool,
        &caller,
        ReferralListQuery {
            status: query.status.as_deref(),
            code_id: query.code_id.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        referrals.into_iter().map(Referral::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/loyalty/referrals`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/referrals",
    tag = "loyalty",
    description = "Record one referral under an active code. Self-referral answers 422 REFERRAL_SELF_REFERRAL, a second live referral for the same member 409 REFERRAL_ALREADY_EXISTS, a paused/revoked/expired/exhausted code 422 REFERRAL_CODE_DISABLED and the monthly cap 422 REFERRAL_MONTHLY_CAP_REACHED. Requires permission loyalty:manage.",
    request_body = CreateReferralRequest,
    responses((status = 201, description = "Recorded referral", body = Envelope<Referral>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_referral(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateReferralRequest>,
) -> Result<(StatusCode, Json<Envelope<Referral>>), ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let referral = service::create_referral(
        &state.pool,
        &caller,
        ReferralInput {
            code_id: request.code_id,
            referee_name: request.referee_name,
            referee_code: request.referee_code,
            note: request.note,
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(Referral::from(referral))))
}

/// `GET /api/v1/loyalty/referrals/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/loyalty/referrals/{id}",
    tag = "loyalty",
    description = "Get one referral of the center; another center's referral answers REFERRAL_NOT_FOUND. Requires permission loyalty:read.",
    params(("id" = String, Path, description = "Referral id")),
    responses((status = 200, description = "Referral", body = Envelope<Referral>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_referral(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(referral_id): Path<String>,
) -> Result<Json<Envelope<Referral>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:read").await?;
    let referral = service::get_referral(&state.pool, &caller, &referral_id).await?;
    Ok(Envelope::ok(Referral::from(referral)))
}

/// `POST /api/v1/loyalty/referrals/{id}/qualify`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/referrals/{id}/qualify",
    tag = "loyalty",
    description = "Qualify one pending referral (the referred member met the center condition, e.g. enrolled and paid); only qualified referrals can be rewarded. Other states answer 422 REFERRAL_INVALID_TRANSITION. Requires permission loyalty:manage.",
    params(("id" = String, Path, description = "Referral id")),
    responses((status = 200, description = "Qualified referral", body = Envelope<Referral>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn qualify_referral(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(referral_id): Path<String>,
) -> Result<Json<Envelope<Referral>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let referral =
        service::set_referral_status(&state.pool, &caller, &referral_id, "qualified").await?;
    Ok(Envelope::ok(Referral::from(referral)))
}

/// `POST /api/v1/loyalty/referrals/{id}/reward`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/referrals/{id}/reward",
    tag = "loyalty",
    description = "Reward one qualified referral: the configured points land on both member accounts with ledger entries in one transaction. Other states answer 422 REFERRAL_INVALID_TRANSITION and a disabled program 422 LOYALTY_PROGRAM_DISABLED. Requires permission loyalty:manage.",
    params(("id" = String, Path, description = "Referral id")),
    responses((status = 200, description = "Rewarded referral", body = Envelope<Referral>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reward_referral(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(referral_id): Path<String>,
) -> Result<Json<Envelope<Referral>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let referral = service::reward_referral(&state.pool, &caller, &referral_id).await?;
    Ok(Envelope::ok(Referral::from(referral)))
}

/// `POST /api/v1/loyalty/referrals/{id}/reject`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/referrals/{id}/reject",
    tag = "loyalty",
    description = "Reject one pending or qualified referral; the referred member may be referred again afterwards. Rewarded referrals answer 422 REFERRAL_INVALID_TRANSITION. Requires permission loyalty:manage.",
    params(("id" = String, Path, description = "Referral id")),
    responses((status = 200, description = "Rejected referral", body = Envelope<Referral>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reject_referral(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(referral_id): Path<String>,
) -> Result<Json<Envelope<Referral>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let referral =
        service::set_referral_status(&state.pool, &caller, &referral_id, "rejected").await?;
    Ok(Envelope::ok(Referral::from(referral)))
}

/// `POST /api/v1/loyalty/referrals/{id}/cancel`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/referrals/{id}/cancel",
    tag = "loyalty",
    description = "Cancel one pending or qualified referral. Rewarded referrals answer 422 REFERRAL_INVALID_TRANSITION. Requires permission loyalty:manage.",
    params(("id" = String, Path, description = "Referral id")),
    responses((status = 200, description = "Cancelled referral", body = Envelope<Referral>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_referral(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(referral_id): Path<String>,
) -> Result<Json<Envelope<Referral>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let referral =
        service::set_referral_status(&state.pool, &caller, &referral_id, "cancelled").await?;
    Ok(Envelope::ok(Referral::from(referral)))
}

// ---------------------------------------------------------------------
// Account, ledger and adjustment handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/loyalty/accounts`.
#[utoipa::path(
    get,
    path = "/api/v1/loyalty/accounts",
    tag = "loyalty",
    description = "List member point accounts by balance descending, with lifetime totals and points reserved by requested redemptions. Requires permission loyalty:read.",
    params(ListPointAccountsQuery),
    responses((status = 200, description = "Point account page", body = Envelope<Vec<PointAccount>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_point_accounts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPointAccountsQuery>,
) -> Result<Json<Envelope<Vec<PointAccount>>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (accounts, total) =
        service::list_accounts(&state.pool, &caller, per_page, (page - 1) * per_page).await?;
    Ok(Envelope::paged(
        accounts.into_iter().map(PointAccount::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/loyalty/point-entries`.
#[utoipa::path(
    get,
    path = "/api/v1/loyalty/point-entries",
    tag = "loyalty",
    description = "List point ledger entries newest first, optionally filtered by entry type and member identity. Requires permission loyalty:read.",
    params(ListPointEntriesQuery),
    responses((status = 200, description = "Point entry page", body = Envelope<Vec<PointEntry>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_point_entries(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPointEntriesQuery>,
) -> Result<Json<Envelope<Vec<PointEntry>>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (entries, total) = service::list_entries(
        &state.pool,
        &caller,
        EntryListQuery {
            entry_type: query.entry_type.as_deref(),
            member_name: query.member_name.as_deref(),
            member_code: query.member_code.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        entries.into_iter().map(PointEntry::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/loyalty/point-entries/adjust`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/point-entries/adjust",
    tag = "loyalty",
    description = "Record one manual point adjustment with a required reason; positive points credit the member, negative points debit and never overdraw the balance or the points reserved by requested redemptions (422 POINTS_INSUFFICIENT_BALANCE). Requires permission loyalty:manage.",
    request_body = AdjustPointsRequest,
    responses((status = 201, description = "Recorded adjustment entry", body = Envelope<PointEntry>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn adjust_points(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AdjustPointsRequest>,
) -> Result<(StatusCode, Json<Envelope<PointEntry>>), ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let entry = service::adjust_points(
        &state.pool,
        &caller,
        AdjustmentInput {
            member_name: request.member_name,
            member_code: request.member_code,
            points: request.points,
            reason: request.reason,
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(PointEntry::from(entry))))
}

// ---------------------------------------------------------------------
// Redemption handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/loyalty/redemptions`.
#[utoipa::path(
    get,
    path = "/api/v1/loyalty/redemptions",
    tag = "loyalty",
    description = "List point redemptions newest first, optionally filtered by status. Requires permission loyalty:read.",
    params(ListPointRedemptionsQuery),
    responses((status = 200, description = "Point redemption page", body = Envelope<Vec<PointRedemption>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_point_redemptions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPointRedemptionsQuery>,
) -> Result<Json<Envelope<Vec<PointRedemption>>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (redemptions, total) = service::list_redemptions(
        &state.pool,
        &caller,
        RedemptionListQuery {
            status: query.status.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        redemptions.into_iter().map(PointRedemption::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/loyalty/redemptions`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/redemptions",
    tag = "loyalty",
    description = "Request one point redemption within the center limits; the balance minus already-requested redemptions must cover it (422 POINTS_INSUFFICIENT_BALANCE) and points move only at approval. Requires permission loyalty:manage.",
    request_body = CreatePointRedemptionRequest,
    responses((status = 201, description = "Requested point redemption", body = Envelope<PointRedemption>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_point_redemption(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreatePointRedemptionRequest>,
) -> Result<(StatusCode, Json<Envelope<PointRedemption>>), ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let redemption = service::create_redemption(
        &state.pool,
        &caller,
        RedemptionInput {
            member_name: request.member_name,
            member_code: request.member_code,
            points: request.points,
            note: request.note,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(PointRedemption::from(redemption)),
    ))
}

/// `GET /api/v1/loyalty/redemptions/{id}`.
#[utoipa::path(
    get,
    path = "/api/v1/loyalty/redemptions/{id}",
    tag = "loyalty",
    description = "Get one point redemption of the center; another center's redemption answers POINT_REDEMPTION_NOT_FOUND. Requires permission loyalty:read.",
    params(("id" = String, Path, description = "Point redemption id")),
    responses((status = 200, description = "Point redemption", body = Envelope<PointRedemption>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_point_redemption(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(redemption_id): Path<String>,
) -> Result<Json<Envelope<PointRedemption>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:read").await?;
    let redemption = service::get_redemption(&state.pool, &caller, &redemption_id).await?;
    Ok(Envelope::ok(PointRedemption::from(redemption)))
}

/// `POST /api/v1/loyalty/redemptions/{id}/approve`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/redemptions/{id}/approve",
    tag = "loyalty",
    description = "Approve one requested redemption: the points are debited with a ledger entry and the VND value is stamped under the current settings. Other states answer 422 POINT_REDEMPTION_INVALID_TRANSITION. Requires permission loyalty:manage.",
    params(("id" = String, Path, description = "Point redemption id")),
    responses((status = 200, description = "Approved point redemption", body = Envelope<PointRedemption>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn approve_point_redemption(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(redemption_id): Path<String>,
) -> Result<Json<Envelope<PointRedemption>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let redemption =
        service::set_redemption_status(&state.pool, &caller, &redemption_id, "approved").await?;
    Ok(Envelope::ok(PointRedemption::from(redemption)))
}

/// `POST /api/v1/loyalty/redemptions/{id}/apply`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/redemptions/{id}/apply",
    tag = "loyalty",
    description = "Mark one approved redemption as applied in the registry; no real invoice is touched by this slice. Other states answer 422 POINT_REDEMPTION_INVALID_TRANSITION. Requires permission loyalty:manage.",
    params(("id" = String, Path, description = "Point redemption id")),
    responses((status = 200, description = "Applied point redemption", body = Envelope<PointRedemption>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn apply_point_redemption(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(redemption_id): Path<String>,
) -> Result<Json<Envelope<PointRedemption>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let redemption =
        service::set_redemption_status(&state.pool, &caller, &redemption_id, "applied").await?;
    Ok(Envelope::ok(PointRedemption::from(redemption)))
}

/// `POST /api/v1/loyalty/redemptions/{id}/reject`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/redemptions/{id}/reject",
    tag = "loyalty",
    description = "Reject one requested redemption, releasing its reservation; no points move. Other states answer 422 POINT_REDEMPTION_INVALID_TRANSITION. Requires permission loyalty:manage.",
    params(("id" = String, Path, description = "Point redemption id")),
    responses((status = 200, description = "Rejected point redemption", body = Envelope<PointRedemption>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reject_point_redemption(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(redemption_id): Path<String>,
) -> Result<Json<Envelope<PointRedemption>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let redemption =
        service::set_redemption_status(&state.pool, &caller, &redemption_id, "rejected").await?;
    Ok(Envelope::ok(PointRedemption::from(redemption)))
}

/// `POST /api/v1/loyalty/redemptions/{id}/cancel`.
#[utoipa::path(
    post,
    path = "/api/v1/loyalty/redemptions/{id}/cancel",
    tag = "loyalty",
    description = "Cancel one requested redemption, releasing its reservation; no points move. Other states answer 422 POINT_REDEMPTION_INVALID_TRANSITION. Requires permission loyalty:manage.",
    params(("id" = String, Path, description = "Point redemption id")),
    responses((status = 200, description = "Cancelled point redemption", body = Envelope<PointRedemption>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn cancel_point_redemption(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(redemption_id): Path<String>,
) -> Result<Json<Envelope<PointRedemption>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:manage").await?;
    let redemption =
        service::set_redemption_status(&state.pool, &caller, &redemption_id, "cancelled").await?;
    Ok(Envelope::ok(PointRedemption::from(redemption)))
}

/// `GET /api/v1/loyalty/summary`.
#[utoipa::path(
    get,
    path = "/api/v1/loyalty/summary",
    tag = "loyalty",
    description = "Count referral codes, referrals and redemptions by status for the center, with outstanding points and redeemed VND value. Requires permission loyalty:read.",
    responses((status = 200, description = "Loyalty summary", body = Envelope<LoyaltySummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn loyalty_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<LoyaltySummary>>, ApiError> {
    let caller = authorize(&state, &headers, "loyalty:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(LoyaltySummary::from(summary)))
}
