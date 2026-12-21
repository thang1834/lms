//! Service layer for referral and loyalty
//! points (feature 68): center program settings,
//! referral code issue and lifecycle, referral
//! recording with anti-fraud guards, the reward
//! step that awards points to both members in one
//! transaction, manual point adjustments with a
//! required reason, and the redemption registry.
//! Handlers authenticate and check the permission;
//! this layer re-checks the matrix role from the
//! caller's roles, so a custom role holding a
//! permission alone reaches nothing.
//!
//! Assumptions pending the owner's word: the
//! settings defaults in the migration (100 points
//! to the referrer, 50 to the referred member,
//! 1 point = 1,000 VND, redeem 100-10,000 points
//! per request, points expire after 365 days, at
//! most 20 referrals per code per month), members
//! identified by free-text name plus an optional
//! member code, the lifecycles below, and the
//! roles in the migration. Every money figure is
//! center-configurable and points are never
//! applied to a real invoice by this slice: an
//! approved redemption records its VND value and
//! applying it only stamps the registry row.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::loyalty::repository::{
    self, CodeFields, CodeFilter, EntryFilter, LockedAccount, PointAccountRow, PointEntryRow,
    RedemptionFields, RedemptionFilter, RedemptionRow, ReferralCodeRow, ReferralFields,
    ReferralFilter, ReferralRow, SettingsFields, SettingsRow, SummaryRow,
};

pub const CODE_STATUSES: [&str; 3] = ["active", "paused", "revoked"];
pub const REFERRAL_STATUSES: [&str; 5] =
    ["pending", "qualified", "rewarded", "rejected", "cancelled"];
pub const ENTRY_TYPES: [&str; 4] = ["earn", "redeem", "adjust", "expire"];
pub const REDEMPTION_STATUSES: [&str; 5] =
    ["requested", "approved", "applied", "rejected", "cancelled"];

/// Roles that may read the referral program.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage the referral program.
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

fn program_disabled() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "LOYALTY_PROGRAM_DISABLED",
        "The referral program is disabled for this center.",
    )
}

fn code_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "REFERRAL_CODE_NOT_FOUND",
        "The requested referral code does not exist.",
    )
}

fn code_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "REFERRAL_CODE_ALREADY_EXISTS",
        "This referral code is already issued in the center.",
    )
}

fn code_invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "REFERRAL_CODE_INVALID_TRANSITION",
        "This referral code cannot change state that way.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn code_disabled(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "REFERRAL_CODE_DISABLED",
        "This referral code is paused, revoked, expired or exhausted.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn referral_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "REFERRAL_NOT_FOUND",
        "The requested referral does not exist.",
    )
}

fn referral_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "REFERRAL_ALREADY_EXISTS",
        "This member already has a live referral in the center.",
    )
}

fn self_referral() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "REFERRAL_SELF_REFERRAL",
        "A member cannot refer themselves.",
    )
}

fn referral_cap_reached() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "REFERRAL_MONTHLY_CAP_REACHED",
        "This referral code reached its monthly referral cap.",
    )
}

fn referral_invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "REFERRAL_INVALID_TRANSITION",
        "This referral cannot change state that way.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn insufficient_points(balance: i32, requested: i64) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "POINTS_INSUFFICIENT_BALANCE",
        "The member point balance does not cover this move.",
    );
    error.details = Some(serde_json::json!({
        "balance": balance,
        "requested": requested,
    }));
    error
}

fn redemption_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "POINT_REDEMPTION_NOT_FOUND",
        "The requested point redemption does not exist.",
    )
}

fn redemption_invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "POINT_REDEMPTION_INVALID_TRANSITION",
        "This point redemption cannot change state that way.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

// ---------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------

/// Canonical UUID text form, so a malformed id
/// answers the same not-found as a foreign one.
pub fn valid_uuid(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.chars().all(|ch| ch.is_ascii_hexdigit()))
}

/// Collapses whitespace and lowercases, so
/// identity matching ignores casing and spacing.
pub fn normalize_identity(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Stable member identity key: normalized name
/// plus normalized member code. Two members with
/// the same name stay distinct when their codes
/// differ; the same person typed with different
/// casing or spacing resolves to one account.
pub fn member_key(name: &str, code: Option<&str>) -> String {
    format!(
        "{}|{}",
        normalize_identity(name),
        code.map_or_default(normalize_identity)
    )
}

/// Self-referral check: same identity key, or the
/// same non-empty member code on both sides even
/// when the typed names differ.
pub fn is_self_referral(
    referrer_name: &str,
    referrer_code: Option<&str>,
    referee_name: &str,
    referee_code: Option<&str>,
) -> bool {
    if member_key(referrer_name, referrer_code) == member_key(referee_name, referee_code) {
        return true;
    }
    match (referrer_code, referee_code) {
        (Some(left), Some(right)) => {
            !normalize_identity(left).is_empty()
                && normalize_identity(left) == normalize_identity(right)
        }
        _ => false,
    }
}

/// Referral codes are uppercase letters, digits
/// and inner hyphens, 4-32 characters, so they
/// survive being read aloud and typed by hand.
pub fn clean_referral_code(raw: &str) -> Result<String, ApiError> {
    let code = raw.trim().to_uppercase();
    let valid = (4..=32).contains(&code.chars().count())
        && code
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric())
        && code
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        && !code.ends_with('-');
    if valid {
        Ok(code)
    } else {
        Err(ApiError::validation(
            "code must be 4-32 uppercase letters, digits or inner hyphens.",
        ))
    }
}

/// Generates a readable referral code from the
/// owner name plus a random suffix, used when the
/// manager does not pick a code.
pub fn generate_referral_code(owner_name: &str) -> String {
    let stem: String = normalize_identity(owner_name)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect::<String>()
        .to_uppercase();
    let stem = if stem.len() >= 2 {
        stem
    } else {
        "MEMBER".to_string()
    };
    let suffix: u32 = rand::random::<u32>() % 90_000 + 10_000;
    format!("{stem}-{suffix}")
}

/// VND value of a redemption under the settings
/// at decision time.
pub fn redemption_value_vnd(points: i32, point_value_vnd: i64) -> i64 {
    i64::from(points) * point_value_vnd
}

fn clean_member_name(raw: &str, field: &str) -> Result<String, ApiError> {
    let trimmed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() || trimmed.chars().count() > 120 {
        Err(ApiError::validation(match field {
            "ownerName" => "ownerName must be 1-120 characters.",
            "refereeName" => "refereeName must be 1-120 characters.",
            _ => "memberName must be 1-120 characters.",
        }))
    } else {
        Ok(trimmed)
    }
}

fn clean_member_code(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) => {
            let trimmed = value.trim().to_string();
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.chars().count() > 40 {
                Err(ApiError::validation(
                    "member code must be at most 40 characters.",
                ))
            } else {
                Ok(Some(trimmed))
            }
        }
    }
}

fn clean_note(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) => {
            let trimmed = value.trim().to_string();
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.chars().count() > 500 {
                Err(ApiError::validation("note must be at most 500 characters."))
            } else {
                Ok(Some(trimmed))
            }
        }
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

fn require_enabled(settings: &SettingsRow) -> Result<(), ApiError> {
    if settings.enabled {
        Ok(())
    } else {
        Err(program_disabled())
    }
}

// ---------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------

pub async fn get_settings(pool: &PgPool, caller: &Caller) -> Result<SettingsRow, ApiError> {
    require_reader(caller)?;
    repository::fetch_settings(pool, &caller.center_id).await
}

/// Settings replacement input from the handler
/// DTO. Omitted fields keep their current (or
/// default) values.
#[derive(Default)]
pub struct SettingsInput {
    pub enabled: Option<bool>,
    pub referrer_points: Option<i32>,
    pub referee_points: Option<i32>,
    pub point_value_vnd: Option<i64>,
    pub min_redeem_points: Option<i32>,
    pub max_redeem_points: Option<i32>,
    pub points_expiry_days: Option<Option<i32>>,
    pub monthly_referral_cap: Option<i32>,
}

pub fn validate_settings(fields: &SettingsFields) -> Result<(), ApiError> {
    if !(0..=100_000).contains(&fields.referrer_points)
        || !(0..=100_000).contains(&fields.referee_points)
    {
        return Err(ApiError::validation(
            "referrerPoints and refereePoints must be between 0 and 100000.",
        ));
    }
    if !(1..=1_000_000).contains(&fields.point_value_vnd) {
        return Err(ApiError::validation(
            "pointValueVnd must be between 1 and 1000000.",
        ));
    }
    if !(1..=100_000).contains(&fields.min_redeem_points)
        || !(1..=1_000_000).contains(&fields.max_redeem_points)
        || fields.max_redeem_points < fields.min_redeem_points
    {
        return Err(ApiError::validation(
            "minRedeemPoints must be 1-100000 and maxRedeemPoints 1-1000000, at least the minimum.",
        ));
    }
    if let Some(days) = fields.points_expiry_days {
        if !(30..=1825).contains(&days) {
            return Err(ApiError::validation(
                "pointsExpiryDays must be between 30 and 1825, or null for no expiry.",
            ));
        }
    }
    if !(1..=1000).contains(&fields.monthly_referral_cap) {
        return Err(ApiError::validation(
            "monthlyReferralCap must be between 1 and 1000.",
        ));
    }
    Ok(())
}

pub async fn update_settings(
    pool: &PgPool,
    caller: &Caller,
    input: SettingsInput,
) -> Result<SettingsRow, ApiError> {
    require_manager(caller)?;
    let current = repository::fetch_settings(pool, &caller.center_id).await?;
    let fields = SettingsFields {
        enabled: input.enabled.unwrap_or(current.enabled),
        referrer_points: input.referrer_points.unwrap_or(current.referrer_points),
        referee_points: input.referee_points.unwrap_or(current.referee_points),
        point_value_vnd: input.point_value_vnd.unwrap_or(current.point_value_vnd),
        min_redeem_points: input.min_redeem_points.unwrap_or(current.min_redeem_points),
        max_redeem_points: input.max_redeem_points.unwrap_or(current.max_redeem_points),
        points_expiry_days: input
            .points_expiry_days
            .unwrap_or(current.points_expiry_days),
        monthly_referral_cap: input
            .monthly_referral_cap
            .unwrap_or(current.monthly_referral_cap),
    };
    validate_settings(&fields)?;
    let mut tx = pool.begin().await?;
    repository::upsert_settings(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "loyalty_settings.updated",
        "loyalty_settings",
        &caller.center_id,
        serde_json::json!({
            "enabled": fields.enabled,
            "referrerPoints": fields.referrer_points,
            "refereePoints": fields.referee_points,
            "pointValueVnd": fields.point_value_vnd,
            "minRedeemPoints": fields.min_redeem_points,
            "maxRedeemPoints": fields.max_redeem_points,
            "pointsExpiryDays": fields.points_expiry_days,
            "monthlyReferralCap": fields.monthly_referral_cap,
        }),
    )
    .await?;
    tx.commit().await?;
    repository::fetch_settings(pool, &caller.center_id).await
}

// ---------------------------------------------------------------------
// Referral codes
// ---------------------------------------------------------------------

/// Code issue input from the handler DTO.
pub struct CodeInput {
    pub owner_name: String,
    pub owner_code: Option<String>,
    pub code: Option<String>,
    pub max_uses: Option<i32>,
    pub expires_in_days: Option<i32>,
}

pub struct CodeListQuery<'a> {
    pub status: Option<&'a str>,
}

pub async fn list_codes(
    pool: &PgPool,
    caller: &Caller,
    query: CodeListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ReferralCodeRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if CODE_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be active, paused or revoked.",
            ));
        }
    };
    repository::list_codes(
        pool,
        &caller.center_id,
        &CodeFilter { status },
        limit,
        offset,
    )
    .await
}

pub async fn get_code(
    pool: &PgPool,
    caller: &Caller,
    code_id: &str,
) -> Result<ReferralCodeRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(code_id) {
        return Err(code_not_found());
    }
    repository::fetch_code(pool, &caller.center_id, code_id)
        .await?
        .ok_or_else(code_not_found)
}

/// Issues one referral code. A manager-picked
/// code that already exists answers 409; a
/// generated code retries on the unlikely
/// collision.
pub async fn create_code(
    pool: &PgPool,
    caller: &Caller,
    input: CodeInput,
) -> Result<ReferralCodeRow, ApiError> {
    require_manager(caller)?;
    let settings = repository::fetch_settings(pool, &caller.center_id).await?;
    require_enabled(&settings)?;
    let owner_name = clean_member_name(&input.owner_name, "ownerName")?;
    let owner_code = clean_member_code(input.owner_code.as_deref())?;
    let owner_key = member_key(&owner_name, owner_code.as_deref());
    if let Some(max_uses) = input.max_uses {
        if !(1..=100_000).contains(&max_uses) {
            return Err(ApiError::validation(
                "maxUses must be between 1 and 100000.",
            ));
        }
    }
    if let Some(days) = input.expires_in_days {
        if !(1..=1825).contains(&days) {
            return Err(ApiError::validation(
                "expiresInDays must be between 1 and 1825.",
            ));
        }
    }
    let picked = match &input.code {
        Some(raw) if !raw.trim().is_empty() => Some(clean_referral_code(raw)?),
        _ => None,
    };
    let attempts = if picked.is_some() { 1 } else { 5 };
    for _ in 0..attempts {
        let code = picked
            .clone()
            .unwrap_or_else(|| generate_referral_code(&owner_name));
        let fields = CodeFields {
            owner_name: &owner_name,
            owner_code: owner_code.as_deref(),
            owner_key: &owner_key,
            code: &code,
            max_uses: input.max_uses,
            expires_in_days: input.expires_in_days,
        };
        let mut tx = pool.begin().await?;
        match repository::insert_code(&mut tx, &caller.center_id, &caller.user_id, &fields).await {
            Ok(code_id) => {
                repository::audit_tx(
                    &mut tx,
                    &caller.center_id,
                    &caller.user_id,
                    "referral_code.created",
                    "referral_code",
                    &code_id,
                    serde_json::json!({
                        "status": "active",
                        "maxUses": input.max_uses,
                        "expiresInDays": input.expires_in_days,
                    }),
                )
                .await?;
                tx.commit().await?;
                return get_code(pool, caller, &code_id).await;
            }
            Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
                drop(tx);
                if picked.is_some() {
                    return Err(code_already_exists());
                }
            }
            Err(other) => return Err(ApiError::from(other)),
        }
    }
    Err(code_already_exists())
}

/// Pauses, resumes or revokes one code. Revoked
/// is final; a code already in the target state
/// answers 422.
pub async fn set_code_status(
    pool: &PgPool,
    caller: &Caller,
    code_id: &str,
    status: &str,
) -> Result<ReferralCodeRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(code_id) {
        return Err(code_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_code(&mut tx, &caller.center_id, code_id)
        .await?
        .ok_or_else(code_not_found)?;
    let allowed = matches!(
        (locked.status.as_str(), status),
        ("active", "paused") | ("paused", "active") | ("active" | "paused", "revoked")
    );
    if !allowed {
        return Err(code_invalid_transition(&locked.status));
    }
    repository::set_code_status(&mut tx, &caller.center_id, code_id, &caller.user_id, status)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        match status {
            "paused" => "referral_code.paused",
            "revoked" => "referral_code.revoked",
            _ => "referral_code.resumed",
        },
        "referral_code",
        code_id,
        serde_json::json!({ "status": status }),
    )
    .await?;
    tx.commit().await?;
    get_code(pool, caller, code_id).await
}

// ---------------------------------------------------------------------
// Referrals
// ---------------------------------------------------------------------

/// Referral recording input from the handler DTO.
pub struct ReferralInput {
    pub code_id: String,
    pub referee_name: String,
    pub referee_code: Option<String>,
    pub note: Option<String>,
}

pub struct ReferralListQuery<'a> {
    pub status: Option<&'a str>,
    pub code_id: Option<&'a str>,
}

pub async fn list_referrals(
    pool: &PgPool,
    caller: &Caller,
    query: ReferralListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ReferralRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if REFERRAL_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be pending, qualified, rewarded, rejected or cancelled.",
            ));
        }
    };
    let code_id = match query.code_id {
        None => None,
        Some(raw) if valid_uuid(raw) => Some(raw),
        Some(_) => return Err(code_not_found()),
    };
    repository::list_referrals(
        pool,
        &caller.center_id,
        &ReferralFilter { status, code_id },
        limit,
        offset,
    )
    .await
}

pub async fn get_referral(
    pool: &PgPool,
    caller: &Caller,
    referral_id: &str,
) -> Result<ReferralRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(referral_id) {
        return Err(referral_not_found());
    }
    repository::fetch_referral(pool, &caller.center_id, referral_id)
        .await?
        .ok_or_else(referral_not_found)
}

/// Records one referral under an active code.
/// Anti-fraud: no self-referral, one live
/// referral per referred member, code use cap
/// and monthly cap enforced under the code lock.
pub async fn create_referral(
    pool: &PgPool,
    caller: &Caller,
    input: ReferralInput,
) -> Result<ReferralRow, ApiError> {
    require_manager(caller)?;
    let settings = repository::fetch_settings(pool, &caller.center_id).await?;
    require_enabled(&settings)?;
    if !valid_uuid(&input.code_id) {
        return Err(code_not_found());
    }
    let referee_name = clean_member_name(&input.referee_name, "refereeName")?;
    let referee_code = clean_member_code(input.referee_code.as_deref())?;
    let referee_key = member_key(&referee_name, referee_code.as_deref());
    let note = clean_note(input.note.as_deref())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_code(&mut tx, &caller.center_id, &input.code_id)
        .await?
        .ok_or_else(code_not_found)?;
    if locked.status != "active" || locked.expired {
        let status = if locked.expired && locked.status == "active" {
            "expired"
        } else {
            locked.status.as_str()
        };
        return Err(code_disabled(status));
    }
    if locked
        .max_uses
        .is_some_and(|max_uses| locked.usage_count >= max_uses)
    {
        return Err(code_disabled("exhausted"));
    }
    if is_self_referral(
        &locked.owner_name,
        locked.owner_code.as_deref(),
        &referee_name,
        referee_code.as_deref(),
    ) {
        return Err(self_referral());
    }
    if locked.referrals_this_month >= i64::from(settings.monthly_referral_cap) {
        return Err(referral_cap_reached());
    }
    let fields = ReferralFields {
        code_id: &input.code_id,
        referrer_name: &locked.owner_name,
        referrer_code: locked.owner_code.as_deref(),
        referrer_key: &locked.owner_key,
        referee_name: &referee_name,
        referee_code: referee_code.as_deref(),
        referee_key: &referee_key,
        note: note.as_deref(),
    };
    let referral_id =
        match repository::insert_referral(&mut tx, &caller.center_id, &caller.user_id, &fields)
            .await
        {
            Ok(id) => id,
            Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
                return Err(referral_already_exists());
            }
            Err(other) => return Err(ApiError::from(other)),
        };
    repository::increment_code_usage(&mut tx, &caller.center_id, &input.code_id, &caller.user_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "referral.created",
        "referral",
        &referral_id,
        serde_json::json!({ "status": "pending" }),
    )
    .await?;
    tx.commit().await?;
    get_referral(pool, caller, &referral_id).await
}

/// Qualifies, rejects or cancels one referral.
/// Rewarding has its own step because it moves
/// points; rewarded is final.
pub async fn set_referral_status(
    pool: &PgPool,
    caller: &Caller,
    referral_id: &str,
    status: &str,
) -> Result<ReferralRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(referral_id) {
        return Err(referral_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_referral(&mut tx, &caller.center_id, referral_id)
        .await?
        .ok_or_else(referral_not_found)?;
    let allowed = matches!(
        (locked.status.as_str(), status),
        ("pending", "qualified" | "rejected" | "cancelled")
            | ("qualified", "rejected" | "cancelled")
    );
    if !allowed {
        return Err(referral_invalid_transition(&locked.status));
    }
    repository::set_referral_status(
        &mut tx,
        &caller.center_id,
        referral_id,
        &caller.user_id,
        status,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        match status {
            "qualified" => "referral.qualified",
            "rejected" => "referral.rejected",
            _ => "referral.cancelled",
        },
        "referral",
        referral_id,
        serde_json::json!({ "status": status }),
    )
    .await?;
    tx.commit().await?;
    get_referral(pool, caller, referral_id).await
}

/// Awards one qualified referral: points from the
/// current settings land on both member accounts
/// with ledger entries, in the same transaction
/// as the status change and audit row. A zero
/// award on one side writes no entry for it.
pub async fn reward_referral(
    pool: &PgPool,
    caller: &Caller,
    referral_id: &str,
) -> Result<ReferralRow, ApiError> {
    require_manager(caller)?;
    let settings = repository::fetch_settings(pool, &caller.center_id).await?;
    require_enabled(&settings)?;
    if !valid_uuid(referral_id) {
        return Err(referral_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_referral(&mut tx, &caller.center_id, referral_id)
        .await?
        .ok_or_else(referral_not_found)?;
    if locked.status != "qualified" {
        return Err(referral_invalid_transition(&locked.status));
    }
    // Lock both accounts in key order so two
    // concurrent rewards touching the same pair
    // cannot deadlock.
    let mut sides = [
        (
            locked.referrer_key.as_str(),
            locked.referrer_name.as_str(),
            locked.referrer_code.as_deref(),
            settings.referrer_points,
        ),
        (
            locked.referee_key.as_str(),
            locked.referee_name.as_str(),
            locked.referee_code.as_deref(),
            settings.referee_points,
        ),
    ];
    sides.sort_by(|left, right| left.0.cmp(right.0));
    for (member_key, member_name, member_code, points) in sides {
        let account = repository::lock_or_create_account(
            &mut tx,
            &caller.center_id,
            member_name,
            member_code,
            member_key,
        )
        .await?;
        if points > 0 {
            repository::apply_point_move(
                &mut tx,
                &caller.center_id,
                &caller.user_id,
                &account,
                member_name,
                member_code,
                member_key,
                "earn",
                points,
                "referral",
                Some(referral_id),
                None,
                settings.points_expiry_days,
            )
            .await?;
        }
    }
    repository::mark_referral_rewarded(
        &mut tx,
        &caller.center_id,
        referral_id,
        &caller.user_id,
        settings.referrer_points,
        settings.referee_points,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "referral.rewarded",
        "referral",
        referral_id,
        serde_json::json!({
            "status": "rewarded",
            "referrerPoints": settings.referrer_points,
            "refereePoints": settings.referee_points,
        }),
    )
    .await?;
    tx.commit().await?;
    get_referral(pool, caller, referral_id).await
}

// ---------------------------------------------------------------------
// Accounts, ledger and manual adjustments
// ---------------------------------------------------------------------

pub async fn list_accounts(
    pool: &PgPool,
    caller: &Caller,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PointAccountRow>, i64), ApiError> {
    require_reader(caller)?;
    repository::list_accounts(pool, &caller.center_id, limit, offset).await
}

pub struct EntryListQuery<'a> {
    pub entry_type: Option<&'a str>,
    pub member_name: Option<&'a str>,
    pub member_code: Option<&'a str>,
}

pub async fn list_entries(
    pool: &PgPool,
    caller: &Caller,
    query: EntryListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PointEntryRow>, i64), ApiError> {
    require_reader(caller)?;
    let entry_type = match query.entry_type {
        None => None,
        Some(raw) if ENTRY_TYPES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "entryType must be earn, redeem, adjust or expire.",
            ));
        }
    };
    let member_key = query
        .member_name
        .map(|name| member_key(name, query.member_code));
    repository::list_entries(
        pool,
        &caller.center_id,
        &EntryFilter {
            entry_type,
            member_key: member_key.as_deref(),
        },
        limit,
        offset,
    )
    .await
}

/// Manual point adjustment input from the handler
/// DTO. Positive points credit the member,
/// negative points debit; a reason is required.
pub struct AdjustmentInput {
    pub member_name: String,
    pub member_code: Option<String>,
    pub points: i32,
    pub reason: String,
}

/// Records one manual adjustment. Debits never
/// overdraw the balance, and requested
/// redemptions keep their reservation.
pub async fn adjust_points(
    pool: &PgPool,
    caller: &Caller,
    input: AdjustmentInput,
) -> Result<PointEntryRow, ApiError> {
    require_manager(caller)?;
    let settings = repository::fetch_settings(pool, &caller.center_id).await?;
    require_enabled(&settings)?;
    let member_name = clean_member_name(&input.member_name, "memberName")?;
    let member_code = clean_member_code(input.member_code.as_deref())?;
    let member_key = member_key(&member_name, member_code.as_deref());
    if input.points == 0 || !(-100_000..=100_000).contains(&input.points) {
        return Err(ApiError::validation(
            "points must be between -100000 and 100000, excluding zero.",
        ));
    }
    let reason = clean_note(Some(&input.reason))?
        .ok_or_else(|| ApiError::validation("reason is required for a manual point adjustment."))?;
    let mut tx = pool.begin().await?;
    let account = repository::lock_or_create_account(
        &mut tx,
        &caller.center_id,
        &member_name,
        member_code.as_deref(),
        &member_key,
    )
    .await?;
    if input.points < 0 {
        let pending =
            repository::pending_redemption_points(&mut tx, &caller.center_id, &member_key).await?;
        let available = i64::from(account.balance) - pending;
        if i64::from(-input.points) > available {
            return Err(insufficient_points(
                account.balance,
                i64::from(-input.points),
            ));
        }
    }
    let (entry_id, balance_after) = repository::apply_point_move(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &account,
        &member_name,
        member_code.as_deref(),
        &member_key,
        "adjust",
        input.points,
        "manual",
        None,
        Some(&reason),
        if input.points > 0 {
            settings.points_expiry_days
        } else {
            None
        },
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "point_entry.adjusted",
        "point_entry",
        &entry_id,
        serde_json::json!({
            "points": input.points,
            "balanceAfter": balance_after,
        }),
    )
    .await?;
    tx.commit().await?;
    repository::fetch_entry(pool, &caller.center_id, &entry_id)
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL_ERROR",
                "The point entry could not be read back.",
            )
        })
}

// ---------------------------------------------------------------------
// Redemptions
// ---------------------------------------------------------------------

/// Redemption request input from the handler DTO.
pub struct RedemptionInput {
    pub member_name: String,
    pub member_code: Option<String>,
    pub points: i32,
    pub note: Option<String>,
}

pub struct RedemptionListQuery<'a> {
    pub status: Option<&'a str>,
}

pub async fn list_redemptions(
    pool: &PgPool,
    caller: &Caller,
    query: RedemptionListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RedemptionRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if REDEMPTION_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be requested, approved, applied, rejected or cancelled.",
            ));
        }
    };
    repository::list_redemptions(
        pool,
        &caller.center_id,
        &RedemptionFilter { status },
        limit,
        offset,
    )
    .await
}

pub async fn get_redemption(
    pool: &PgPool,
    caller: &Caller,
    redemption_id: &str,
) -> Result<RedemptionRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(redemption_id) {
        return Err(redemption_not_found());
    }
    repository::fetch_redemption(pool, &caller.center_id, redemption_id)
        .await?
        .ok_or_else(redemption_not_found)
}

/// Requests one redemption. The balance minus
/// already-requested redemptions must cover it,
/// so parallel requests cannot promise the same
/// points twice. Points move only at approval.
pub async fn create_redemption(
    pool: &PgPool,
    caller: &Caller,
    input: RedemptionInput,
) -> Result<RedemptionRow, ApiError> {
    require_manager(caller)?;
    let settings = repository::fetch_settings(pool, &caller.center_id).await?;
    require_enabled(&settings)?;
    let member_name = clean_member_name(&input.member_name, "memberName")?;
    let member_code = clean_member_code(input.member_code.as_deref())?;
    let member_key = member_key(&member_name, member_code.as_deref());
    let note = clean_note(input.note.as_deref())?;
    if input.points < settings.min_redeem_points || input.points > settings.max_redeem_points {
        return Err(ApiError::validation(
            "points must be within the center redemption limits.",
        ));
    }
    let mut tx = pool.begin().await?;
    let account = repository::lock_or_create_account(
        &mut tx,
        &caller.center_id,
        &member_name,
        member_code.as_deref(),
        &member_key,
    )
    .await?;
    let pending =
        repository::pending_redemption_points(&mut tx, &caller.center_id, &member_key).await?;
    if i64::from(input.points) > i64::from(account.balance) - pending {
        return Err(insufficient_points(
            account.balance,
            i64::from(input.points),
        ));
    }
    let fields = RedemptionFields {
        account_id: &account.id,
        member_name: &member_name,
        member_code: member_code.as_deref(),
        member_key: &member_key,
        points: input.points,
        note: note.as_deref(),
    };
    let redemption_id =
        repository::insert_redemption(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "point_redemption.requested",
        "point_redemption",
        &redemption_id,
        serde_json::json!({
            "status": "requested",
            "points": input.points,
        }),
    )
    .await?;
    tx.commit().await?;
    get_redemption(pool, caller, &redemption_id).await
}

/// Approves, applies, rejects or cancels one
/// redemption. Approval debits the points and
/// stamps the VND value under current settings;
/// applying only stamps the registry row (no real
/// invoice is touched by this slice).
pub async fn set_redemption_status(
    pool: &PgPool,
    caller: &Caller,
    redemption_id: &str,
    status: &str,
) -> Result<RedemptionRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(redemption_id) {
        return Err(redemption_not_found());
    }
    let settings = repository::fetch_settings(pool, &caller.center_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_redemption(&mut tx, &caller.center_id, redemption_id)
        .await?
        .ok_or_else(redemption_not_found)?;
    let allowed = matches!(
        (locked.status.as_str(), status),
        ("requested", "approved" | "rejected" | "cancelled") | ("approved", "applied")
    );
    if !allowed {
        return Err(redemption_invalid_transition(&locked.status));
    }
    let mut value_vnd = None;
    if status == "approved" {
        require_enabled(&settings)?;
        let account: LockedAccount = repository::lock_or_create_account(
            &mut tx,
            &caller.center_id,
            &locked.member_name,
            locked.member_code.as_deref(),
            &locked.member_key,
        )
        .await?;
        if locked.points > account.balance {
            return Err(insufficient_points(
                account.balance,
                i64::from(locked.points),
            ));
        }
        repository::apply_point_move(
            &mut tx,
            &caller.center_id,
            &caller.user_id,
            &account,
            &locked.member_name,
            locked.member_code.as_deref(),
            &locked.member_key,
            "redeem",
            -locked.points,
            "redemption",
            Some(redemption_id),
            None,
            None,
        )
        .await?;
        value_vnd = Some(redemption_value_vnd(
            locked.points,
            settings.point_value_vnd,
        ));
    }
    repository::set_redemption_status(
        &mut tx,
        &caller.center_id,
        redemption_id,
        &caller.user_id,
        status,
        value_vnd,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        match status {
            "approved" => "point_redemption.approved",
            "applied" => "point_redemption.applied",
            "rejected" => "point_redemption.rejected",
            _ => "point_redemption.cancelled",
        },
        "point_redemption",
        redemption_id,
        serde_json::json!({
            "status": status,
            "points": locked.points,
            "valueVnd": value_vnd,
        }),
    )
    .await?;
    tx.commit().await?;
    get_redemption(pool, caller, redemption_id).await
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_identity_ignores_casing_and_spacing() {
        assert_eq!(
            member_key("  Nguyen   Van A ", Some(" st-1 ")),
            member_key("nguyen van a", Some("ST-1"))
        );
        assert_ne!(
            member_key("Nguyen Van A", Some("ST-1")),
            member_key("Nguyen Van A", Some("ST-2"))
        );
        assert_ne!(
            member_key("Nguyen Van A", None),
            member_key("Nguyen Van A", Some("ST-1"))
        );
    }

    #[test]
    fn self_referral_catches_name_and_code_matches() {
        assert!(is_self_referral("An", None, " an ", None));
        assert!(is_self_referral("An", Some("ST-1"), "Binh", Some("st-1")));
        assert!(!is_self_referral("An", Some("ST-1"), "Binh", Some("ST-2")));
        assert!(!is_self_referral("An", None, "Binh", None));
    }

    #[test]
    fn referral_codes_are_readable_and_bounded() {
        assert_eq!(clean_referral_code(" an-2026 ").unwrap(), "AN-2026");
        assert!(clean_referral_code("AB").is_err());
        assert!(clean_referral_code("-ABCD").is_err());
        assert!(clean_referral_code("ABCD-").is_err());
        assert!(clean_referral_code("AB CD").is_err());
        assert!(clean_referral_code(&"A".repeat(33)).is_err());
        let generated = generate_referral_code("Nguyen Van An");
        assert!(clean_referral_code(&generated).is_ok(), "{generated}");
        let fallback = generate_referral_code("!!!");
        assert!(clean_referral_code(&fallback).is_ok(), "{fallback}");
    }

    #[test]
    fn settings_validation_bounds_money_rules() {
        let valid = SettingsFields {
            enabled: true,
            referrer_points: 100,
            referee_points: 50,
            point_value_vnd: 1_000,
            min_redeem_points: 100,
            max_redeem_points: 10_000,
            points_expiry_days: Some(365),
            monthly_referral_cap: 20,
        };
        assert!(validate_settings(&valid).is_ok());
        let inverted = SettingsFields {
            min_redeem_points: 500,
            max_redeem_points: 100,
            ..SettingsFields {
                enabled: true,
                referrer_points: 100,
                referee_points: 50,
                point_value_vnd: 1_000,
                min_redeem_points: 100,
                max_redeem_points: 10_000,
                points_expiry_days: Some(365),
                monthly_referral_cap: 20,
            }
        };
        assert!(validate_settings(&inverted).is_err());
        assert_eq!(redemption_value_vnd(250, 1_000), 250_000);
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
        let slug = format!("loyalty-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Loyalty Test', $1) RETURNING id::text",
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

    fn code_input(code: &str) -> CodeInput {
        CodeInput {
            owner_name: "Member One".to_string(),
            owner_code: Some("ST-1".to_string()),
            code: Some(code.to_string()),
            max_uses: None,
            expires_in_days: None,
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn referral_reward_and_redemption_lifecycle() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let teacher = caller(&fixture, &fixture.teacher_id, "TEACHER");

        // A teacher is outside the reader matrix.
        let denied = create_code(&pool, &teacher, code_input("ONE-2026"))
            .await
            .expect_err("teacher cannot issue a code");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let settings = get_settings(&pool, &manager).await.expect("defaults");
        assert!(!settings.is_configured);
        assert_eq!(settings.referrer_points, 100);

        let code = create_code(&pool, &manager, code_input("ONE-2026"))
            .await
            .expect("issue code");
        assert_eq!(code.status, "active");
        let duplicate = create_code(&pool, &manager, code_input("one-2026"))
            .await
            .expect_err("same code twice");
        assert_eq!(duplicate.code, "REFERRAL_CODE_ALREADY_EXISTS");

        // Self-referral and duplicate referee are
        // refused before any points move.
        let selfish = create_referral(
            &pool,
            &manager,
            ReferralInput {
                code_id: code.id.clone(),
                referee_name: "Someone Else".to_string(),
                referee_code: Some("st-1".to_string()),
                note: None,
            },
        )
        .await
        .expect_err("same member code is self-referral");
        assert_eq!(selfish.code, "REFERRAL_SELF_REFERRAL");

        let referral = create_referral(
            &pool,
            &manager,
            ReferralInput {
                code_id: code.id.clone(),
                referee_name: "Member Two".to_string(),
                referee_code: Some("ST-2".to_string()),
                note: None,
            },
        )
        .await
        .expect("record referral");
        assert_eq!(referral.status, "pending");
        let again = create_referral(
            &pool,
            &manager,
            ReferralInput {
                code_id: code.id.clone(),
                referee_name: "member two".to_string(),
                referee_code: Some("ST-2".to_string()),
                note: None,
            },
        )
        .await
        .expect_err("one live referral per referee");
        assert_eq!(again.code, "REFERRAL_ALREADY_EXISTS");

        // Reward waits for qualification.
        let early = reward_referral(&pool, &manager, &referral.id)
            .await
            .expect_err("pending referral cannot be rewarded");
        assert_eq!(early.code, "REFERRAL_INVALID_TRANSITION");
        set_referral_status(&pool, &manager, &referral.id, "qualified")
            .await
            .expect("qualify referral");
        let rewarded = reward_referral(&pool, &manager, &referral.id)
            .await
            .expect("reward referral");
        assert_eq!(rewarded.status, "rewarded");
        assert_eq!(rewarded.referrer_points, 100);
        assert_eq!(rewarded.referee_points, 50);

        let (accounts, total) = list_accounts(&pool, &manager, 20, 0)
            .await
            .expect("accounts");
        assert_eq!(total, 2);
        assert_eq!(accounts[0].balance, 100);
        assert_eq!(accounts[1].balance, 50);

        // Redemption reserves against the balance,
        // approval debits and stamps the VND value.
        let too_much = create_redemption(
            &pool,
            &manager,
            RedemptionInput {
                member_name: "Member One".to_string(),
                member_code: Some("ST-1".to_string()),
                points: 200,
                note: None,
            },
        )
        .await
        .expect_err("balance is only 100");
        assert_eq!(too_much.code, "POINTS_INSUFFICIENT_BALANCE");
        let redemption = create_redemption(
            &pool,
            &manager,
            RedemptionInput {
                member_name: "Member One".to_string(),
                member_code: Some("ST-1".to_string()),
                points: 100,
                note: None,
            },
        )
        .await
        .expect("request redemption");
        assert_eq!(redemption.status, "requested");
        let reserved = adjust_points(
            &pool,
            &manager,
            AdjustmentInput {
                member_name: "Member One".to_string(),
                member_code: Some("ST-1".to_string()),
                points: -1,
                reason: "Correction".to_string(),
            },
        )
        .await
        .expect_err("requested redemption reserves the balance");
        assert_eq!(reserved.code, "POINTS_INSUFFICIENT_BALANCE");
        let approved = set_redemption_status(&pool, &manager, &redemption.id, "approved")
            .await
            .expect("approve redemption");
        assert_eq!(approved.value_vnd, 100_000);
        let applied = set_redemption_status(&pool, &manager, &redemption.id, "applied")
            .await
            .expect("apply redemption");
        assert_eq!(applied.status, "applied");
        assert!(applied.applied_at.is_some());

        let summary = summary(&pool, &manager).await.expect("summary");
        assert_eq!(summary.referrals_rewarded, 1);
        assert_eq!(summary.points_outstanding, 50);
        assert_eq!(summary.redeemed_value_vnd, 100_000);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn disabled_program_caps_and_foreign_center() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let foreign = Caller {
            user_id: other.manager_id.clone(),
            center_id: other.center_id.clone(),
            roles: vec!["ACADEMIC_MANAGER".to_string()],
        };

        // Monthly cap of one referral per code.
        update_settings(
            &pool,
            &manager,
            SettingsInput {
                monthly_referral_cap: Some(1),
                ..SettingsInput::default()
            },
        )
        .await
        .expect("cap settings");
        let code = create_code(&pool, &manager, code_input("CAP-2026"))
            .await
            .expect("issue code");
        create_referral(
            &pool,
            &manager,
            ReferralInput {
                code_id: code.id.clone(),
                referee_name: "Member Two".to_string(),
                referee_code: None,
                note: None,
            },
        )
        .await
        .expect("first referral");
        let capped = create_referral(
            &pool,
            &manager,
            ReferralInput {
                code_id: code.id.clone(),
                referee_name: "Member Three".to_string(),
                referee_code: None,
                note: None,
            },
        )
        .await
        .expect_err("monthly cap reached");
        assert_eq!(capped.code, "REFERRAL_MONTHLY_CAP_REACHED");

        // Another center sees none of it.
        let foreign_code = get_code(&pool, &foreign, &code.id)
            .await
            .expect_err("foreign code reads as missing");
        assert_eq!(foreign_code.code, "REFERRAL_CODE_NOT_FOUND");

        // Pausing blocks new referrals; disabling
        // the program blocks issuing and rewarding.
        set_code_status(&pool, &manager, &code.id, "paused")
            .await
            .expect("pause code");
        let paused = create_referral(
            &pool,
            &manager,
            ReferralInput {
                code_id: code.id.clone(),
                referee_name: "Member Four".to_string(),
                referee_code: None,
                note: None,
            },
        )
        .await
        .expect_err("paused code takes no referral");
        assert_eq!(paused.code, "REFERRAL_CODE_DISABLED");
        update_settings(
            &pool,
            &manager,
            SettingsInput {
                enabled: Some(false),
                ..SettingsInput::default()
            },
        )
        .await
        .expect("disable program");
        let disabled = create_code(&pool, &manager, code_input("OFF-2026"))
            .await
            .expect_err("disabled program issues no code");
        assert_eq!(disabled.code, "LOYALTY_PROGRAM_DISABLED");
    }
}
