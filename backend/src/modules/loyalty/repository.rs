//! SQL repository for referral and loyalty
//! points (feature 68): every query is scoped by
//! the caller's `center_id`, and writes run
//! inside the service transaction together with
//! their audit rows. Balances live on
//! `point_accounts` rows locked `FOR UPDATE`
//! whenever points move, so concurrent awards,
//! adjustments and redemption approvals cannot
//! overdraw an account.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// Center program settings. A center without a
/// stored row reads the documented defaults with
/// `is_configured = false`.
#[derive(Debug, Clone)]
pub struct SettingsRow {
    pub is_configured: bool,
    pub enabled: bool,
    pub referrer_points: i32,
    pub referee_points: i32,
    pub point_value_vnd: i64,
    pub min_redeem_points: i32,
    pub max_redeem_points: i32,
    pub points_expiry_days: Option<i32>,
    pub monthly_referral_cap: i32,
    pub updated_at: Option<String>,
}

impl Default for SettingsRow {
    fn default() -> Self {
        Self {
            is_configured: false,
            enabled: true,
            referrer_points: 100,
            referee_points: 50,
            point_value_vnd: 1_000,
            min_redeem_points: 100,
            max_redeem_points: 10_000,
            points_expiry_days: Some(365),
            monthly_referral_cap: 20,
            updated_at: None,
        }
    }
}

/// One referral code issued to a member.
#[derive(Debug)]
pub struct ReferralCodeRow {
    pub id: String,
    pub owner_name: String,
    pub owner_code: Option<String>,
    pub code: String,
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

/// One recorded referral between two members.
#[derive(Debug)]
pub struct ReferralRow {
    pub id: String,
    pub code_id: String,
    pub code: Option<String>,
    pub referrer_name: String,
    pub referrer_code: Option<String>,
    pub referee_name: String,
    pub referee_code: Option<String>,
    pub status: String,
    pub referrer_points: i32,
    pub referee_points: i32,
    pub note: Option<String>,
    pub qualified_at: Option<String>,
    pub rewarded_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One member point account with its balance.
#[derive(Debug)]
pub struct PointAccountRow {
    pub id: String,
    pub member_name: String,
    pub member_code: Option<String>,
    pub balance: i32,
    pub lifetime_earned: i32,
    pub lifetime_redeemed: i32,
    pub pending_redemption_points: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// One ledger entry moving a member balance.
#[derive(Debug)]
pub struct PointEntryRow {
    pub id: String,
    pub account_id: String,
    pub member_name: String,
    pub member_code: Option<String>,
    pub entry_type: String,
    pub points: i32,
    pub balance_after: i32,
    pub source_type: String,
    pub source_id: Option<String>,
    pub reason: Option<String>,
    pub expires_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
}

/// One redemption request against a balance.
#[derive(Debug)]
pub struct RedemptionRow {
    pub id: String,
    pub account_id: String,
    pub member_name: String,
    pub member_code: Option<String>,
    pub points: i32,
    pub value_vnd: i64,
    pub status: String,
    pub note: Option<String>,
    pub decided_at: Option<String>,
    pub applied_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Program counts for the summary cards, scoped
/// to the caller's center.
#[derive(Debug, Default)]
pub struct SummaryRow {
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

/// The fields referral recording checks under a
/// row lock on the code.
pub struct LockedCode {
    pub owner_name: String,
    pub owner_code: Option<String>,
    pub owner_key: String,
    pub status: String,
    pub max_uses: Option<i32>,
    pub usage_count: i32,
    pub expired: bool,
    pub referrals_this_month: i64,
}

/// The fields referral transitions check under a
/// row lock.
pub struct LockedReferral {
    pub status: String,
    pub referrer_name: String,
    pub referrer_code: Option<String>,
    pub referrer_key: String,
    pub referee_name: String,
    pub referee_code: Option<String>,
    pub referee_key: String,
}

/// The fields redemption transitions check under
/// a row lock.
pub struct LockedRedemption {
    pub status: String,
    pub account_id: String,
    pub member_name: String,
    pub member_code: Option<String>,
    pub member_key: String,
    pub points: i32,
}

/// A locked point account ready for a balance
/// move.
pub struct LockedAccount {
    pub id: String,
    pub balance: i32,
}

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

// ---------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------

pub async fn fetch_settings(pool: &PgPool, center_id: &str) -> Result<SettingsRow, ApiError> {
    let row = sqlx::query(
        "SELECT enabled, referrer_points, referee_points, \
                point_value_vnd, min_redeem_points, \
                max_redeem_points, points_expiry_days, \
                monthly_referral_cap, \
                updated_at::text AS updated_at \
         FROM loyalty_settings WHERE center_id = $1::uuid",
    )
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => Ok(SettingsRow {
            is_configured: true,
            enabled: row.try_get("enabled")?,
            referrer_points: row.try_get("referrer_points")?,
            referee_points: row.try_get("referee_points")?,
            point_value_vnd: row.try_get("point_value_vnd")?,
            min_redeem_points: row.try_get("min_redeem_points")?,
            max_redeem_points: row.try_get("max_redeem_points")?,
            points_expiry_days: row.try_get("points_expiry_days")?,
            monthly_referral_cap: row.try_get("monthly_referral_cap")?,
            updated_at: row.try_get("updated_at")?,
        }),
        None => Ok(SettingsRow::default()),
    }
}

/// Settings fields, already validated.
pub struct SettingsFields {
    pub enabled: bool,
    pub referrer_points: i32,
    pub referee_points: i32,
    pub point_value_vnd: i64,
    pub min_redeem_points: i32,
    pub max_redeem_points: i32,
    pub points_expiry_days: Option<i32>,
    pub monthly_referral_cap: i32,
}

pub async fn upsert_settings(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &SettingsFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO loyalty_settings \
             (center_id, enabled, referrer_points, \
              referee_points, point_value_vnd, \
              min_redeem_points, max_redeem_points, \
              points_expiry_days, monthly_referral_cap, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, $9, \
                 $10::uuid, $10::uuid) \
         ON CONFLICT (center_id) DO UPDATE SET \
             enabled = EXCLUDED.enabled, \
             referrer_points = EXCLUDED.referrer_points, \
             referee_points = EXCLUDED.referee_points, \
             point_value_vnd = EXCLUDED.point_value_vnd, \
             min_redeem_points = EXCLUDED.min_redeem_points, \
             max_redeem_points = EXCLUDED.max_redeem_points, \
             points_expiry_days = EXCLUDED.points_expiry_days, \
             monthly_referral_cap = EXCLUDED.monthly_referral_cap, \
             updated_at = now(), \
             updated_by = EXCLUDED.updated_by",
    )
    .bind(center_id)
    .bind(fields.enabled)
    .bind(fields.referrer_points)
    .bind(fields.referee_points)
    .bind(fields.point_value_vnd)
    .bind(fields.min_redeem_points)
    .bind(fields.max_redeem_points)
    .bind(fields.points_expiry_days)
    .bind(fields.monthly_referral_cap)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Referral codes
// ---------------------------------------------------------------------

const CODE_COLUMNS: &str = "c.id::text AS id, c.owner_name, \
     c.owner_code, c.code, c.status, c.max_uses, \
     c.usage_count, \
     (SELECT count(*) FROM referrals r \
      WHERE r.code_id = c.id \
        AND r.deleted_at IS NULL) AS referrals_total, \
     (SELECT count(*) FROM referrals r \
      WHERE r.code_id = c.id AND r.status = 'rewarded' \
        AND r.deleted_at IS NULL) AS referrals_rewarded, \
     c.expires_at::text AS expires_at, \
     c.revoked_at::text AS revoked_at, \
     creator.full_name AS created_by_name, \
     c.created_at::text AS created_at, \
     c.updated_at::text AS updated_at";

const CODE_FROM: &str = "FROM referral_codes c \
     LEFT JOIN users creator ON creator.id = c.created_by";

fn code_from_row(row: &sqlx::postgres::PgRow) -> Result<ReferralCodeRow, ApiError> {
    Ok(ReferralCodeRow {
        id: row.try_get("id")?,
        owner_name: row.try_get("owner_name")?,
        owner_code: row.try_get("owner_code")?,
        code: row.try_get("code")?,
        status: row.try_get("status")?,
        max_uses: row.try_get("max_uses")?,
        usage_count: row.try_get("usage_count")?,
        referrals_total: row.try_get("referrals_total")?,
        referrals_rewarded: row.try_get("referrals_rewarded")?,
        expires_at: row.try_get("expires_at")?,
        revoked_at: row.try_get("revoked_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub struct CodeFilter<'a> {
    pub status: Option<&'a str>,
}

pub async fn list_codes(
    pool: &PgPool,
    center_id: &str,
    filter: &CodeFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ReferralCodeRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM referral_codes \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2)",
    )
    .bind(center_id)
    .bind(filter.status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CODE_COLUMNS} {CODE_FROM} \
         WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
           AND ($2::text IS NULL OR c.status = $2) \
         ORDER BY c.created_at DESC, c.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let codes = rows.iter().map(code_from_row).collect::<Result<_, _>>()?;
    Ok((codes, total))
}

pub async fn fetch_code(
    pool: &PgPool,
    center_id: &str,
    code_id: &str,
) -> Result<Option<ReferralCodeRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CODE_COLUMNS} {CODE_FROM} \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL"
    )))
    .bind(code_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(code_from_row).transpose()
}

/// New code fields, already validated.
pub struct CodeFields<'a> {
    pub owner_name: &'a str,
    pub owner_code: Option<&'a str>,
    pub owner_key: &'a str,
    pub code: &'a str,
    pub max_uses: Option<i32>,
    pub expires_in_days: Option<i32>,
}

/// Inserts one referral code. Returns the raw
/// database error so the service can map the
/// duplicate-code conflict.
pub async fn insert_code(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &CodeFields<'_>,
) -> Result<String, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        "INSERT INTO referral_codes \
             (center_id, owner_name, owner_code, owner_key, \
              code, max_uses, expires_at, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, \
                 CASE WHEN $7::integer IS NULL THEN NULL \
                      ELSE now() + make_interval(days => $7) \
                 END, \
                 $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.owner_name)
    .bind(fields.owner_code)
    .bind(fields.owner_key)
    .bind(fields.code)
    .bind(fields.max_uses)
    .bind(fields.expires_in_days)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await
}

pub async fn lock_code(
    tx: &mut Tx<'_>,
    center_id: &str,
    code_id: &str,
) -> Result<Option<LockedCode>, ApiError> {
    let row = sqlx::query(
        "SELECT c.owner_name, c.owner_code, c.owner_key, \
                c.status, c.max_uses, c.usage_count, \
                (c.expires_at IS NOT NULL \
                 AND c.expires_at <= now()) AS expired, \
                (SELECT count(*) FROM referrals r \
                 WHERE r.code_id = c.id \
                   AND r.deleted_at IS NULL \
                   AND r.status IN \
                       ('pending', 'qualified', 'rewarded') \
                   AND r.created_at >= \
                       date_trunc('month', now())) \
                    AS referrals_this_month \
         FROM referral_codes c \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL \
         FOR UPDATE OF c",
    )
    .bind(code_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedCode {
            owner_name: row.try_get("owner_name")?,
            owner_code: row.try_get("owner_code")?,
            owner_key: row.try_get("owner_key")?,
            status: row.try_get("status")?,
            max_uses: row.try_get("max_uses")?,
            usage_count: row.try_get("usage_count")?,
            expired: row.try_get("expired")?,
            referrals_this_month: row.try_get("referrals_this_month")?,
        })),
        None => Ok(None),
    }
}

pub async fn set_code_status(
    tx: &mut Tx<'_>,
    center_id: &str,
    code_id: &str,
    user_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE referral_codes \
         SET status = $3, \
             revoked_at = CASE WHEN $3 = 'revoked' \
                               THEN now() ELSE revoked_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(code_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn increment_code_usage(
    tx: &mut Tx<'_>,
    center_id: &str,
    code_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE referral_codes \
         SET usage_count = usage_count + 1, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(code_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Referrals
// ---------------------------------------------------------------------

const REFERRAL_COLUMNS: &str = "r.id::text AS id, \
     r.code_id::text AS code_id, c.code AS code, \
     r.referrer_name, r.referrer_code, \
     r.referee_name, r.referee_code, r.status, \
     r.referrer_points, r.referee_points, r.note, \
     r.qualified_at::text AS qualified_at, \
     r.rewarded_at::text AS rewarded_at, \
     creator.full_name AS created_by_name, \
     r.created_at::text AS created_at, \
     r.updated_at::text AS updated_at";

const REFERRAL_FROM: &str = "FROM referrals r \
     LEFT JOIN referral_codes c ON c.id = r.code_id \
     LEFT JOIN users creator ON creator.id = r.created_by";

fn referral_from_row(row: &sqlx::postgres::PgRow) -> Result<ReferralRow, ApiError> {
    Ok(ReferralRow {
        id: row.try_get("id")?,
        code_id: row.try_get("code_id")?,
        code: row.try_get("code")?,
        referrer_name: row.try_get("referrer_name")?,
        referrer_code: row.try_get("referrer_code")?,
        referee_name: row.try_get("referee_name")?,
        referee_code: row.try_get("referee_code")?,
        status: row.try_get("status")?,
        referrer_points: row.try_get("referrer_points")?,
        referee_points: row.try_get("referee_points")?,
        note: row.try_get("note")?,
        qualified_at: row.try_get("qualified_at")?,
        rewarded_at: row.try_get("rewarded_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub struct ReferralFilter<'a> {
    pub status: Option<&'a str>,
    pub code_id: Option<&'a str>,
}

pub async fn list_referrals(
    pool: &PgPool,
    center_id: &str,
    filter: &ReferralFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ReferralRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM referrals \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::uuid IS NULL OR code_id = $3::uuid)",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.code_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {REFERRAL_COLUMNS} {REFERRAL_FROM} \
         WHERE r.center_id = $1::uuid AND r.deleted_at IS NULL \
           AND ($2::text IS NULL OR r.status = $2) \
           AND ($3::uuid IS NULL OR r.code_id = $3::uuid) \
         ORDER BY r.created_at DESC, r.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.code_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let referrals = rows
        .iter()
        .map(referral_from_row)
        .collect::<Result<_, _>>()?;
    Ok((referrals, total))
}

pub async fn fetch_referral(
    pool: &PgPool,
    center_id: &str,
    referral_id: &str,
) -> Result<Option<ReferralRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {REFERRAL_COLUMNS} {REFERRAL_FROM} \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL"
    )))
    .bind(referral_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(referral_from_row).transpose()
}

/// New referral fields, already validated. The
/// referrer identity snapshots the code owner.
pub struct ReferralFields<'a> {
    pub code_id: &'a str,
    pub referrer_name: &'a str,
    pub referrer_code: Option<&'a str>,
    pub referrer_key: &'a str,
    pub referee_name: &'a str,
    pub referee_code: Option<&'a str>,
    pub referee_key: &'a str,
    pub note: Option<&'a str>,
}

/// Inserts one referral. Returns the raw database
/// error so the service can map the duplicate
/// referee conflict.
pub async fn insert_referral(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &ReferralFields<'_>,
) -> Result<String, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        "INSERT INTO referrals \
             (center_id, code_id, referrer_name, \
              referrer_code, referrer_key, referee_name, \
              referee_code, referee_key, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, \
                 $8, $9, $10::uuid, $10::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.code_id)
    .bind(fields.referrer_name)
    .bind(fields.referrer_code)
    .bind(fields.referrer_key)
    .bind(fields.referee_name)
    .bind(fields.referee_code)
    .bind(fields.referee_key)
    .bind(fields.note)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await
}

pub async fn lock_referral(
    tx: &mut Tx<'_>,
    center_id: &str,
    referral_id: &str,
) -> Result<Option<LockedReferral>, ApiError> {
    let row = sqlx::query(
        "SELECT status, referrer_name, referrer_code, \
                referrer_key, referee_name, referee_code, \
                referee_key \
         FROM referrals \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(referral_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedReferral {
            status: row.try_get("status")?,
            referrer_name: row.try_get("referrer_name")?,
            referrer_code: row.try_get("referrer_code")?,
            referrer_key: row.try_get("referrer_key")?,
            referee_name: row.try_get("referee_name")?,
            referee_code: row.try_get("referee_code")?,
            referee_key: row.try_get("referee_key")?,
        })),
        None => Ok(None),
    }
}

pub async fn set_referral_status(
    tx: &mut Tx<'_>,
    center_id: &str,
    referral_id: &str,
    user_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE referrals \
         SET status = $3, \
             qualified_at = CASE WHEN $3 = 'qualified' \
                                 THEN now() \
                                 ELSE qualified_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(referral_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn mark_referral_rewarded(
    tx: &mut Tx<'_>,
    center_id: &str,
    referral_id: &str,
    user_id: &str,
    referrer_points: i32,
    referee_points: i32,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE referrals \
         SET status = 'rewarded', rewarded_at = now(), \
             referrer_points = $3, referee_points = $4, \
             updated_at = now(), updated_by = $5::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(referral_id)
    .bind(center_id)
    .bind(referrer_points)
    .bind(referee_points)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Point accounts and ledger
// ---------------------------------------------------------------------

const ACCOUNT_COLUMNS: &str = "a.id::text AS id, \
     a.member_name, a.member_code, a.balance, \
     a.lifetime_earned, a.lifetime_redeemed, \
     (SELECT COALESCE(sum(points), 0)::bigint \
      FROM point_redemptions p \
      WHERE p.account_id = a.id AND p.status = 'requested' \
        AND p.deleted_at IS NULL) \
         AS pending_redemption_points, \
     a.created_at::text AS created_at, \
     a.updated_at::text AS updated_at";

fn account_from_row(row: &sqlx::postgres::PgRow) -> Result<PointAccountRow, ApiError> {
    Ok(PointAccountRow {
        id: row.try_get("id")?,
        member_name: row.try_get("member_name")?,
        member_code: row.try_get("member_code")?,
        balance: row.try_get("balance")?,
        lifetime_earned: row.try_get("lifetime_earned")?,
        lifetime_redeemed: row.try_get("lifetime_redeemed")?,
        pending_redemption_points: row.try_get("pending_redemption_points")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub async fn list_accounts(
    pool: &PgPool,
    center_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PointAccountRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM point_accounts \
         WHERE center_id = $1::uuid",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ACCOUNT_COLUMNS} FROM point_accounts a \
         WHERE a.center_id = $1::uuid \
         ORDER BY a.balance DESC, a.member_name ASC, a.id ASC \
         LIMIT $2 OFFSET $3"
    )))
    .bind(center_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let accounts = rows
        .iter()
        .map(account_from_row)
        .collect::<Result<_, _>>()?;
    Ok((accounts, total))
}

/// Ensures the member account exists, then locks
/// it for a balance move inside the transaction.
pub async fn lock_or_create_account(
    tx: &mut Tx<'_>,
    center_id: &str,
    member_name: &str,
    member_code: Option<&str>,
    member_key: &str,
) -> Result<LockedAccount, ApiError> {
    sqlx::query(
        "INSERT INTO point_accounts \
             (center_id, member_name, member_code, member_key) \
         VALUES ($1::uuid, $2, $3, $4) \
         ON CONFLICT (center_id, member_key) DO NOTHING",
    )
    .bind(center_id)
    .bind(member_name)
    .bind(member_code)
    .bind(member_key)
    .execute(&mut **tx)
    .await?;
    let row = sqlx::query(
        "SELECT id::text AS id, balance \
         FROM point_accounts \
         WHERE center_id = $1::uuid AND member_key = $2 \
         FOR UPDATE",
    )
    .bind(center_id)
    .bind(member_key)
    .fetch_one(&mut **tx)
    .await?;
    Ok(LockedAccount {
        id: row.try_get("id")?,
        balance: row.try_get("balance")?,
    })
}

/// Applies a signed point move to a locked
/// account and appends the ledger entry. The
/// caller has already checked the balance covers
/// a negative move.
#[expect(
    clippy::too_many_arguments,
    reason = "one ledger write carries the account, member snapshot, move and provenance together"
)]
pub async fn apply_point_move(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    account: &LockedAccount,
    member_name: &str,
    member_code: Option<&str>,
    member_key: &str,
    entry_type: &str,
    points: i32,
    source_type: &str,
    source_id: Option<&str>,
    reason: Option<&str>,
    expiry_days: Option<i32>,
) -> Result<(String, i32), ApiError> {
    let balance_after = account.balance + points;
    sqlx::query(
        "UPDATE point_accounts \
         SET balance = $3, \
             lifetime_earned = lifetime_earned + \
                 CASE WHEN $4 > 0 AND $5 = 'earn' \
                      THEN $4 ELSE 0 END, \
             lifetime_redeemed = lifetime_redeemed + \
                 CASE WHEN $4 < 0 AND $5 = 'redeem' \
                      THEN -$4 ELSE 0 END, \
             member_name = $6, \
             member_code = COALESCE($7, member_code), \
             updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(&account.id)
    .bind(center_id)
    .bind(balance_after)
    .bind(points)
    .bind(entry_type)
    .bind(member_name)
    .bind(member_code)
    .execute(&mut **tx)
    .await?;
    let entry_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO point_entries \
             (center_id, account_id, member_name, \
              member_code, member_key, entry_type, \
              points, balance_after, source_type, \
              source_id, reason, expires_at, created_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, \
                 $8, $9, $10::uuid, $11, \
                 CASE WHEN $12::integer IS NULL \
                           OR $7 <= 0 THEN NULL \
                      ELSE now() + make_interval(days => $12) \
                 END, \
                 $13::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&account.id)
    .bind(member_name)
    .bind(member_code)
    .bind(member_key)
    .bind(entry_type)
    .bind(points)
    .bind(balance_after)
    .bind(source_type)
    .bind(source_id)
    .bind(reason)
    .bind(expiry_days)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok((entry_id, balance_after))
}

const ENTRY_COLUMNS: &str = "e.id::text AS id, \
     e.account_id::text AS account_id, e.member_name, \
     e.member_code, e.entry_type, e.points, \
     e.balance_after, e.source_type, \
     e.source_id::text AS source_id, e.reason, \
     e.expires_at::text AS expires_at, \
     creator.full_name AS created_by_name, \
     e.created_at::text AS created_at";

fn entry_from_row(row: &sqlx::postgres::PgRow) -> Result<PointEntryRow, ApiError> {
    Ok(PointEntryRow {
        id: row.try_get("id")?,
        account_id: row.try_get("account_id")?,
        member_name: row.try_get("member_name")?,
        member_code: row.try_get("member_code")?,
        entry_type: row.try_get("entry_type")?,
        points: row.try_get("points")?,
        balance_after: row.try_get("balance_after")?,
        source_type: row.try_get("source_type")?,
        source_id: row.try_get("source_id")?,
        reason: row.try_get("reason")?,
        expires_at: row.try_get("expires_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
    })
}

pub struct EntryFilter<'a> {
    pub entry_type: Option<&'a str>,
    pub member_key: Option<&'a str>,
}

pub async fn list_entries(
    pool: &PgPool,
    center_id: &str,
    filter: &EntryFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PointEntryRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM point_entries \
         WHERE center_id = $1::uuid \
           AND ($2::text IS NULL OR entry_type = $2) \
           AND ($3::text IS NULL OR member_key = $3)",
    )
    .bind(center_id)
    .bind(filter.entry_type)
    .bind(filter.member_key)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ENTRY_COLUMNS} FROM point_entries e \
         LEFT JOIN users creator ON creator.id = e.created_by \
         WHERE e.center_id = $1::uuid \
           AND ($2::text IS NULL OR e.entry_type = $2) \
           AND ($3::text IS NULL OR e.member_key = $3) \
         ORDER BY e.created_at DESC, e.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(filter.entry_type)
    .bind(filter.member_key)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let entries = rows.iter().map(entry_from_row).collect::<Result<_, _>>()?;
    Ok((entries, total))
}

pub async fn fetch_entry(
    pool: &PgPool,
    center_id: &str,
    entry_id: &str,
) -> Result<Option<PointEntryRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ENTRY_COLUMNS} FROM point_entries e \
         LEFT JOIN users creator ON creator.id = e.created_by \
         WHERE e.id = $1::uuid AND e.center_id = $2::uuid"
    )))
    .bind(entry_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(entry_from_row).transpose()
}

// ---------------------------------------------------------------------
// Redemptions
// ---------------------------------------------------------------------

const REDEMPTION_COLUMNS: &str = "p.id::text AS id, \
     p.account_id::text AS account_id, p.member_name, \
     p.member_code, p.points, p.value_vnd, p.status, \
     p.note, p.decided_at::text AS decided_at, \
     p.applied_at::text AS applied_at, \
     creator.full_name AS created_by_name, \
     p.created_at::text AS created_at, \
     p.updated_at::text AS updated_at";

fn redemption_from_row(row: &sqlx::postgres::PgRow) -> Result<RedemptionRow, ApiError> {
    Ok(RedemptionRow {
        id: row.try_get("id")?,
        account_id: row.try_get("account_id")?,
        member_name: row.try_get("member_name")?,
        member_code: row.try_get("member_code")?,
        points: row.try_get("points")?,
        value_vnd: row.try_get("value_vnd")?,
        status: row.try_get("status")?,
        note: row.try_get("note")?,
        decided_at: row.try_get("decided_at")?,
        applied_at: row.try_get("applied_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub struct RedemptionFilter<'a> {
    pub status: Option<&'a str>,
}

pub async fn list_redemptions(
    pool: &PgPool,
    center_id: &str,
    filter: &RedemptionFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RedemptionRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM point_redemptions \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2)",
    )
    .bind(center_id)
    .bind(filter.status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {REDEMPTION_COLUMNS} FROM point_redemptions p \
         LEFT JOIN users creator ON creator.id = p.created_by \
         WHERE p.center_id = $1::uuid AND p.deleted_at IS NULL \
           AND ($2::text IS NULL OR p.status = $2) \
         ORDER BY p.created_at DESC, p.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let redemptions = rows
        .iter()
        .map(redemption_from_row)
        .collect::<Result<_, _>>()?;
    Ok((redemptions, total))
}

pub async fn fetch_redemption(
    pool: &PgPool,
    center_id: &str,
    redemption_id: &str,
) -> Result<Option<RedemptionRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {REDEMPTION_COLUMNS} FROM point_redemptions p \
         LEFT JOIN users creator ON creator.id = p.created_by \
         WHERE p.id = $1::uuid AND p.center_id = $2::uuid \
           AND p.deleted_at IS NULL"
    )))
    .bind(redemption_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(redemption_from_row).transpose()
}

/// Points already reserved by requested
/// redemptions of one member.
pub async fn pending_redemption_points(
    tx: &mut Tx<'_>,
    center_id: &str,
    member_key: &str,
) -> Result<i64, ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(points), 0)::bigint \
         FROM point_redemptions \
         WHERE center_id = $1::uuid AND member_key = $2 \
           AND status = 'requested' AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(member_key)
    .fetch_one(&mut **tx)
    .await?;
    Ok(total)
}

/// New redemption fields, already validated. The
/// VND value is stamped at approval time, so the
/// request row starts at zero.
pub struct RedemptionFields<'a> {
    pub account_id: &'a str,
    pub member_name: &'a str,
    pub member_code: Option<&'a str>,
    pub member_key: &'a str,
    pub points: i32,
    pub note: Option<&'a str>,
}

pub async fn insert_redemption(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &RedemptionFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO point_redemptions \
             (center_id, account_id, member_name, \
              member_code, member_key, points, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, \
                 $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.account_id)
    .bind(fields.member_name)
    .bind(fields.member_code)
    .bind(fields.member_key)
    .bind(fields.points)
    .bind(fields.note)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn lock_redemption(
    tx: &mut Tx<'_>,
    center_id: &str,
    redemption_id: &str,
) -> Result<Option<LockedRedemption>, ApiError> {
    let row = sqlx::query(
        "SELECT status, account_id::text AS account_id, \
                member_name, member_code, member_key, points \
         FROM point_redemptions \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(redemption_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedRedemption {
            status: row.try_get("status")?,
            account_id: row.try_get("account_id")?,
            member_name: row.try_get("member_name")?,
            member_code: row.try_get("member_code")?,
            member_key: row.try_get("member_key")?,
            points: row.try_get("points")?,
        })),
        None => Ok(None),
    }
}

pub async fn set_redemption_status(
    tx: &mut Tx<'_>,
    center_id: &str,
    redemption_id: &str,
    user_id: &str,
    status: &str,
    value_vnd: Option<i64>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE point_redemptions \
         SET status = $3, \
             value_vnd = COALESCE($4, value_vnd), \
             decided_at = CASE \
                 WHEN $3 IN ('approved', 'rejected') \
                 THEN now() ELSE decided_at END, \
             applied_at = CASE WHEN $3 = 'applied' \
                               THEN now() ELSE applied_at END, \
             updated_at = now(), updated_by = $5::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(redemption_id)
    .bind(center_id)
    .bind(status)
    .bind(value_vnd)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Summary and audit
// ---------------------------------------------------------------------

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let codes = sqlx::query(
        "SELECT count(*) AS codes_total, \
           count(*) FILTER (WHERE status = 'active') \
               AS codes_active \
         FROM referral_codes \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    let referrals = sqlx::query(
        "SELECT count(*) AS referrals_total, \
           count(*) FILTER (WHERE status = 'pending') \
               AS referrals_pending, \
           count(*) FILTER (WHERE status = 'qualified') \
               AS referrals_qualified, \
           count(*) FILTER (WHERE status = 'rewarded') \
               AS referrals_rewarded, \
           count(*) FILTER (WHERE status = 'rejected') \
               AS referrals_rejected, \
           count(*) FILTER (WHERE status = 'cancelled') \
               AS referrals_cancelled, \
           max(created_at)::text AS latest_referral_at \
         FROM referrals \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    let accounts = sqlx::query(
        "SELECT count(*) AS accounts_total, \
           COALESCE(sum(balance), 0)::bigint \
               AS points_outstanding, \
           COALESCE(sum(lifetime_earned), 0)::bigint \
               AS points_earned_total, \
           COALESCE(sum(lifetime_redeemed), 0)::bigint \
               AS points_redeemed_total \
         FROM point_accounts WHERE center_id = $1::uuid",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    let redemptions = sqlx::query(
        "SELECT count(*) AS redemptions_total, \
           count(*) FILTER (WHERE status = 'requested') \
               AS redemptions_requested, \
           count(*) FILTER (WHERE status = 'approved') \
               AS redemptions_approved, \
           count(*) FILTER (WHERE status = 'applied') \
               AS redemptions_applied, \
           COALESCE(sum(value_vnd) FILTER \
               (WHERE status IN ('approved', 'applied')), 0)::bigint \
               AS redeemed_value_vnd \
         FROM point_redemptions \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        codes_total: codes.try_get("codes_total")?,
        codes_active: codes.try_get("codes_active")?,
        referrals_total: referrals.try_get("referrals_total")?,
        referrals_pending: referrals.try_get("referrals_pending")?,
        referrals_qualified: referrals.try_get("referrals_qualified")?,
        referrals_rewarded: referrals.try_get("referrals_rewarded")?,
        referrals_rejected: referrals.try_get("referrals_rejected")?,
        referrals_cancelled: referrals.try_get("referrals_cancelled")?,
        accounts_total: accounts.try_get("accounts_total")?,
        points_outstanding: accounts.try_get("points_outstanding")?,
        points_earned_total: accounts.try_get("points_earned_total")?,
        points_redeemed_total: accounts.try_get("points_redeemed_total")?,
        redemptions_total: redemptions.try_get("redemptions_total")?,
        redemptions_requested: redemptions.try_get("redemptions_requested")?,
        redemptions_approved: redemptions.try_get("redemptions_approved")?,
        redemptions_applied: redemptions.try_get("redemptions_applied")?,
        redeemed_value_vnd: redemptions.try_get("redeemed_value_vnd")?,
        latest_referral_at: referrals.try_get("latest_referral_at")?,
    })
}

pub async fn audit_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    action: &str,
    entity: &str,
    entity_id: &str,
    metadata: serde_json::Value,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::jsonb)",
    )
    .bind(center_id)
    .bind(user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}
