//! SQL repository for the multi-center /
//! multi-brand registry (feature 50): every
//! staff query is scoped by the caller's
//! `center_id`, and writes run inside the
//! service transaction together with their audit
//! rows. The single exception is the public
//! hostname resolve lookup, which reads only the
//! display fields of an active brand behind an
//! active hostname. Live hostnames are globally
//! unique, so one hostname resolves to exactly
//! one brand on the platform.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// One brand profile of a center, with the
/// counts the list view shows.
#[derive(Debug)]
pub struct BrandRow {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub display_name: String,
    pub tagline: Option<String>,
    pub primary_color: String,
    pub accent_color: String,
    pub logo_url: Option<String>,
    pub logo_text: Option<String>,
    pub favicon_url: Option<String>,
    pub contact_email: Option<String>,
    pub contact_phone: Option<String>,
    pub status: String,
    pub is_default: bool,
    pub domains_total: i64,
    pub domains_active: i64,
    pub templates_total: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One registered hostname of a brand.
#[derive(Debug)]
pub struct DomainRow {
    pub id: String,
    pub brand_id: String,
    pub brand_slug: Option<String>,
    pub hostname: String,
    pub kind: String,
    pub status: String,
    /// DNS TXT value staff publish to prove
    /// ownership; public by design once in DNS.
    pub verification_code: String,
    pub is_primary: bool,
    pub verified_at: Option<String>,
    pub activated_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One message template of a brand.
#[derive(Debug)]
pub struct TemplateRow {
    pub id: String,
    pub brand_id: String,
    pub brand_slug: Option<String>,
    pub kind: String,
    pub name: String,
    pub subject: Option<String>,
    pub body: String,
    pub status: String,
    pub is_default: bool,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// The public display fields an active hostname
/// resolves to. Nothing else about the center
/// or brand leaves through this lookup.
#[derive(Debug)]
pub struct ResolvedBrandRow {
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

/// Registry counts for the summary cards,
/// scoped to the caller's center.
#[derive(Debug, Default)]
pub struct SummaryRow {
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

/// The fields brand transitions check under a
/// row lock.
pub struct LockedBrand {
    pub status: String,
    pub is_default: bool,
    pub slug: String,
}

/// The fields hostname transitions check under
/// a row lock.
pub struct LockedDomain {
    pub brand_id: String,
    pub status: String,
    pub is_primary: bool,
    pub kind: String,
}

/// The fields template transitions check under
/// a row lock.
pub struct LockedTemplate {
    pub brand_id: String,
    pub kind: String,
    pub status: String,
    pub is_default: bool,
}

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

// The three SELECT prefixes below are compile-time
// constants; list/fetch queries interpolate only
// those constants and bind every value, which is
// what the `AssertSqlSafe` wraps at the call sites
// attest.
const BRAND_SELECT: &str = "SELECT b.id::text AS id, b.name, b.slug, \
        b.display_name, b.tagline, b.primary_color, \
        b.accent_color, b.logo_url, b.logo_text, \
        b.favicon_url, b.contact_email, \
        b.contact_phone, b.status, b.is_default, \
        (SELECT count(*) FROM brand_domains d \
          WHERE d.brand_id = b.id \
            AND d.deleted_at IS NULL) AS domains_total, \
        (SELECT count(*) FROM brand_domains d \
          WHERE d.brand_id = b.id \
            AND d.deleted_at IS NULL \
            AND d.status = 'active') AS domains_active, \
        (SELECT count(*) FROM brand_templates t \
          WHERE t.brand_id = b.id \
            AND t.deleted_at IS NULL) AS templates_total, \
        u.full_name AS created_by_name, \
        b.created_at::text AS created_at, \
        b.updated_at::text AS updated_at \
     FROM brand_profiles b \
     LEFT JOIN users u ON u.id = b.created_by ";

fn brand_from_row(row: &sqlx::postgres::PgRow) -> Result<BrandRow, ApiError> {
    Ok(BrandRow {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        slug: row.try_get("slug")?,
        display_name: row.try_get("display_name")?,
        tagline: row.try_get("tagline")?,
        primary_color: row.try_get("primary_color")?,
        accent_color: row.try_get("accent_color")?,
        logo_url: row.try_get("logo_url")?,
        logo_text: row.try_get("logo_text")?,
        favicon_url: row.try_get("favicon_url")?,
        contact_email: row.try_get("contact_email")?,
        contact_phone: row.try_get("contact_phone")?,
        status: row.try_get("status")?,
        is_default: row.try_get("is_default")?,
        domains_total: row.try_get("domains_total")?,
        domains_active: row.try_get("domains_active")?,
        templates_total: row.try_get("templates_total")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const DOMAIN_SELECT: &str = "SELECT d.id::text AS id, \
        d.brand_id::text AS brand_id, \
        b.slug AS brand_slug, d.hostname, d.kind, \
        d.status, d.verification_code, d.is_primary, \
        d.verified_at::text AS verified_at, \
        d.activated_at::text AS activated_at, \
        u.full_name AS created_by_name, \
        d.created_at::text AS created_at, \
        d.updated_at::text AS updated_at \
     FROM brand_domains d \
     LEFT JOIN brand_profiles b ON b.id = d.brand_id \
     LEFT JOIN users u ON u.id = d.created_by ";

fn domain_from_row(row: &sqlx::postgres::PgRow) -> Result<DomainRow, ApiError> {
    Ok(DomainRow {
        id: row.try_get("id")?,
        brand_id: row.try_get("brand_id")?,
        brand_slug: row.try_get("brand_slug")?,
        hostname: row.try_get("hostname")?,
        kind: row.try_get("kind")?,
        status: row.try_get("status")?,
        verification_code: row.try_get("verification_code")?,
        is_primary: row.try_get("is_primary")?,
        verified_at: row.try_get("verified_at")?,
        activated_at: row.try_get("activated_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const TEMPLATE_SELECT: &str = "SELECT t.id::text AS id, \
        t.brand_id::text AS brand_id, \
        b.slug AS brand_slug, t.kind, t.name, \
        t.subject, t.body, t.status, t.is_default, \
        u.full_name AS created_by_name, \
        t.created_at::text AS created_at, \
        t.updated_at::text AS updated_at \
     FROM brand_templates t \
     LEFT JOIN brand_profiles b ON b.id = t.brand_id \
     LEFT JOIN users u ON u.id = t.created_by ";

fn template_from_row(row: &sqlx::postgres::PgRow) -> Result<TemplateRow, ApiError> {
    Ok(TemplateRow {
        id: row.try_get("id")?,
        brand_id: row.try_get("brand_id")?,
        brand_slug: row.try_get("brand_slug")?,
        kind: row.try_get("kind")?,
        name: row.try_get("name")?,
        subject: row.try_get("subject")?,
        body: row.try_get("body")?,
        status: row.try_get("status")?,
        is_default: row.try_get("is_default")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

// ---------------------------------------------------------------------
// Brand profiles
// ---------------------------------------------------------------------

/// Brand fields, already validated.
pub struct BrandFields {
    pub name: String,
    pub slug: String,
    pub display_name: String,
    pub tagline: Option<String>,
    pub primary_color: String,
    pub accent_color: String,
    pub logo_url: Option<String>,
    pub logo_text: Option<String>,
    pub favicon_url: Option<String>,
    pub contact_email: Option<String>,
    pub contact_phone: Option<String>,
}

pub struct BrandFilter<'a> {
    pub status: Option<&'a str>,
}

pub async fn list_brands(
    pool: &PgPool,
    center_id: &str,
    filter: &BrandFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<BrandRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM brand_profiles \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2)",
    )
    .bind(center_id)
    .bind(filter.status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{BRAND_SELECT} \
         WHERE b.center_id = $1::uuid \
           AND b.deleted_at IS NULL \
           AND ($2::text IS NULL OR b.status = $2) \
         ORDER BY b.is_default DESC, b.created_at DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let brands = rows.iter().map(brand_from_row).collect::<Result<_, _>>()?;
    Ok((brands, total))
}

pub async fn fetch_brand(
    pool: &PgPool,
    center_id: &str,
    brand_id: &str,
) -> Result<Option<BrandRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{BRAND_SELECT} \
         WHERE b.center_id = $1::uuid \
           AND b.id = $2::uuid \
           AND b.deleted_at IS NULL"
    )))
    .bind(center_id)
    .bind(brand_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(brand_from_row).transpose()
}

async fn fetch_brand_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    brand_id: &str,
) -> Result<Option<BrandRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{BRAND_SELECT} \
         WHERE b.center_id = $1::uuid \
           AND b.id = $2::uuid \
           AND b.deleted_at IS NULL"
    )))
    .bind(center_id)
    .bind(brand_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.as_ref().map(brand_from_row).transpose()
}

pub async fn brand_slug_taken(
    pool: &PgPool,
    center_id: &str,
    slug: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM brand_profiles \
         WHERE center_id = $1::uuid AND slug = $2 \
           AND deleted_at IS NULL \
           AND ($3::uuid IS NULL OR id <> $3::uuid))",
    )
    .bind(center_id)
    .bind(slug)
    .bind(except_id)
    .fetch_one(pool)
    .await?;
    Ok(taken)
}

pub async fn insert_brand(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &BrandFields,
) -> Result<BrandRow, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO brand_profiles \
             (center_id, name, slug, display_name, \
              tagline, primary_color, accent_color, \
              logo_url, logo_text, favicon_url, \
              contact_email, contact_phone, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, \
                 $8, $9, $10, $11, $12, \
                 $13::uuid, $13::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.name)
    .bind(&fields.slug)
    .bind(&fields.display_name)
    .bind(&fields.tagline)
    .bind(&fields.primary_color)
    .bind(&fields.accent_color)
    .bind(&fields.logo_url)
    .bind(&fields.logo_text)
    .bind(&fields.favicon_url)
    .bind(&fields.contact_email)
    .bind(&fields.contact_phone)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    fetch_brand_tx(tx, center_id, &id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn lock_brand(
    tx: &mut Tx<'_>,
    center_id: &str,
    brand_id: &str,
) -> Result<Option<LockedBrand>, ApiError> {
    let row = sqlx::query(
        "SELECT status, is_default, slug \
         FROM brand_profiles \
         WHERE center_id = $1::uuid \
           AND id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(center_id)
    .bind(brand_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedBrand {
            status: row.try_get("status")?,
            is_default: row.try_get("is_default")?,
            slug: row.try_get("slug")?,
        })),
        None => Ok(None),
    }
}

pub async fn update_brand(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    brand_id: &str,
    fields: &BrandFields,
) -> Result<BrandRow, ApiError> {
    sqlx::query(
        "UPDATE brand_profiles SET \
             name = $3, slug = $4, display_name = $5, \
             tagline = $6, primary_color = $7, \
             accent_color = $8, logo_url = $9, \
             logo_text = $10, favicon_url = $11, \
             contact_email = $12, contact_phone = $13, \
             updated_at = now(), updated_by = $14::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid",
    )
    .bind(center_id)
    .bind(brand_id)
    .bind(&fields.name)
    .bind(&fields.slug)
    .bind(&fields.display_name)
    .bind(&fields.tagline)
    .bind(&fields.primary_color)
    .bind(&fields.accent_color)
    .bind(&fields.logo_url)
    .bind(&fields.logo_text)
    .bind(&fields.favicon_url)
    .bind(&fields.contact_email)
    .bind(&fields.contact_phone)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    fetch_brand_tx(tx, center_id, brand_id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn set_brand_status(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    brand_id: &str,
    status: &str,
) -> Result<BrandRow, ApiError> {
    sqlx::query(
        "UPDATE brand_profiles SET status = $3, \
             is_default = CASE WHEN $3 = 'active' \
                               THEN is_default ELSE FALSE END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid",
    )
    .bind(center_id)
    .bind(brand_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    fetch_brand_tx(tx, center_id, brand_id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn set_default_brand(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    brand_id: &str,
) -> Result<BrandRow, ApiError> {
    sqlx::query(
        "UPDATE brand_profiles SET is_default = FALSE, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid \
           AND id <> $2::uuid AND is_default",
    )
    .bind(center_id)
    .bind(brand_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE brand_profiles SET is_default = TRUE, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid",
    )
    .bind(center_id)
    .bind(brand_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    fetch_brand_tx(tx, center_id, brand_id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn soft_delete_brand(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    brand_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE brand_profiles SET deleted_at = now(), \
             deleted_by = $3::uuid, is_default = FALSE, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid",
    )
    .bind(center_id)
    .bind(brand_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Brand hostnames
// ---------------------------------------------------------------------

/// Hostname fields, already validated.
pub struct DomainFields {
    pub brand_id: String,
    pub hostname: String,
    pub kind: String,
    pub verification_code: String,
}

pub struct DomainFilter<'a> {
    pub status: Option<&'a str>,
    pub brand_id: Option<&'a str>,
}

pub async fn list_domains(
    pool: &PgPool,
    center_id: &str,
    filter: &DomainFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<DomainRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM brand_domains \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::uuid IS NULL OR brand_id = $3::uuid)",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.brand_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{DOMAIN_SELECT} \
         WHERE d.center_id = $1::uuid \
           AND d.deleted_at IS NULL \
           AND ($2::text IS NULL OR d.status = $2) \
           AND ($3::uuid IS NULL OR d.brand_id = $3::uuid) \
         ORDER BY d.is_primary DESC, d.created_at DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.brand_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let domains = rows.iter().map(domain_from_row).collect::<Result<_, _>>()?;
    Ok((domains, total))
}

pub async fn fetch_domain(
    pool: &PgPool,
    center_id: &str,
    domain_id: &str,
) -> Result<Option<DomainRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{DOMAIN_SELECT} \
         WHERE d.center_id = $1::uuid \
           AND d.id = $2::uuid \
           AND d.deleted_at IS NULL"
    )))
    .bind(center_id)
    .bind(domain_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(domain_from_row).transpose()
}

async fn fetch_domain_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    domain_id: &str,
) -> Result<Option<DomainRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{DOMAIN_SELECT} \
         WHERE d.center_id = $1::uuid \
           AND d.id = $2::uuid \
           AND d.deleted_at IS NULL"
    )))
    .bind(center_id)
    .bind(domain_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.as_ref().map(domain_from_row).transpose()
}

/// Live hostnames are unique across the whole
/// platform, not only inside one center.
pub async fn hostname_taken(pool: &PgPool, hostname: &str) -> Result<bool, ApiError> {
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM brand_domains \
         WHERE hostname = $1 AND deleted_at IS NULL)",
    )
    .bind(hostname)
    .fetch_one(pool)
    .await?;
    Ok(taken)
}

pub async fn insert_domain(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &DomainFields,
) -> Result<DomainRow, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO brand_domains \
             (center_id, brand_id, hostname, kind, \
              verification_code, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, \
                 $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.brand_id)
    .bind(&fields.hostname)
    .bind(&fields.kind)
    .bind(&fields.verification_code)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    fetch_domain_tx(tx, center_id, &id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn lock_domain(
    tx: &mut Tx<'_>,
    center_id: &str,
    domain_id: &str,
) -> Result<Option<LockedDomain>, ApiError> {
    let row = sqlx::query(
        "SELECT brand_id::text AS brand_id, status, \
                is_primary, kind \
         FROM brand_domains \
         WHERE center_id = $1::uuid \
           AND id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(center_id)
    .bind(domain_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedDomain {
            brand_id: row.try_get("brand_id")?,
            status: row.try_get("status")?,
            is_primary: row.try_get("is_primary")?,
            kind: row.try_get("kind")?,
        })),
        None => Ok(None),
    }
}

pub async fn set_domain_status(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    domain_id: &str,
    status: &str,
) -> Result<DomainRow, ApiError> {
    sqlx::query(
        "UPDATE brand_domains SET status = $3, \
             is_primary = CASE WHEN $3 = 'active' \
                               THEN is_primary ELSE FALSE END, \
             verified_at = CASE \
                 WHEN $3 = 'verified' AND verified_at IS NULL \
                 THEN now() ELSE verified_at END, \
             activated_at = CASE \
                 WHEN $3 = 'active' THEN now() \
                 ELSE activated_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid",
    )
    .bind(center_id)
    .bind(domain_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    fetch_domain_tx(tx, center_id, domain_id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn set_primary_domain(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    domain_id: &str,
    brand_id: &str,
) -> Result<DomainRow, ApiError> {
    sqlx::query(
        "UPDATE brand_domains SET is_primary = FALSE, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE center_id = $1::uuid \
           AND brand_id = $3::uuid \
           AND id <> $2::uuid AND is_primary",
    )
    .bind(center_id)
    .bind(domain_id)
    .bind(brand_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE brand_domains SET is_primary = TRUE, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid",
    )
    .bind(center_id)
    .bind(domain_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    fetch_domain_tx(tx, center_id, domain_id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn soft_delete_domain(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    domain_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE brand_domains SET deleted_at = now(), \
             deleted_by = $3::uuid, is_primary = FALSE, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid",
    )
    .bind(center_id)
    .bind(domain_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Brand templates
// ---------------------------------------------------------------------

/// Template fields, already validated.
pub struct TemplateFields {
    pub brand_id: String,
    pub kind: String,
    pub name: String,
    pub subject: Option<String>,
    pub body: String,
}

pub struct TemplateFilter<'a> {
    pub status: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub brand_id: Option<&'a str>,
}

pub async fn list_templates(
    pool: &PgPool,
    center_id: &str,
    filter: &TemplateFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<TemplateRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM brand_templates \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR kind = $3) \
           AND ($4::uuid IS NULL OR brand_id = $4::uuid)",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.kind)
    .bind(filter.brand_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{TEMPLATE_SELECT} \
         WHERE t.center_id = $1::uuid \
           AND t.deleted_at IS NULL \
           AND ($2::text IS NULL OR t.status = $2) \
           AND ($3::text IS NULL OR t.kind = $3) \
           AND ($4::uuid IS NULL OR t.brand_id = $4::uuid) \
         ORDER BY t.is_default DESC, t.created_at DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.kind)
    .bind(filter.brand_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let templates = rows
        .iter()
        .map(template_from_row)
        .collect::<Result<_, _>>()?;
    Ok((templates, total))
}

pub async fn fetch_template(
    pool: &PgPool,
    center_id: &str,
    template_id: &str,
) -> Result<Option<TemplateRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{TEMPLATE_SELECT} \
         WHERE t.center_id = $1::uuid \
           AND t.id = $2::uuid \
           AND t.deleted_at IS NULL"
    )))
    .bind(center_id)
    .bind(template_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(template_from_row).transpose()
}

async fn fetch_template_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    template_id: &str,
) -> Result<Option<TemplateRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{TEMPLATE_SELECT} \
         WHERE t.center_id = $1::uuid \
           AND t.id = $2::uuid \
           AND t.deleted_at IS NULL"
    )))
    .bind(center_id)
    .bind(template_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.as_ref().map(template_from_row).transpose()
}

pub async fn insert_template(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &TemplateFields,
) -> Result<TemplateRow, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO brand_templates \
             (center_id, brand_id, kind, name, \
              subject, body, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.brand_id)
    .bind(&fields.kind)
    .bind(&fields.name)
    .bind(&fields.subject)
    .bind(&fields.body)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    fetch_template_tx(tx, center_id, &id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn lock_template(
    tx: &mut Tx<'_>,
    center_id: &str,
    template_id: &str,
) -> Result<Option<LockedTemplate>, ApiError> {
    let row = sqlx::query(
        "SELECT brand_id::text AS brand_id, kind, \
                status, is_default \
         FROM brand_templates \
         WHERE center_id = $1::uuid \
           AND id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(center_id)
    .bind(template_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedTemplate {
            brand_id: row.try_get("brand_id")?,
            kind: row.try_get("kind")?,
            status: row.try_get("status")?,
            is_default: row.try_get("is_default")?,
        })),
        None => Ok(None),
    }
}

pub async fn update_template(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    template_id: &str,
    fields: &TemplateFields,
) -> Result<TemplateRow, ApiError> {
    sqlx::query(
        "UPDATE brand_templates SET \
             brand_id = $3::uuid, kind = $4, name = $5, \
             subject = $6, body = $7, \
             updated_at = now(), updated_by = $8::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid",
    )
    .bind(center_id)
    .bind(template_id)
    .bind(&fields.brand_id)
    .bind(&fields.kind)
    .bind(&fields.name)
    .bind(&fields.subject)
    .bind(&fields.body)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    fetch_template_tx(tx, center_id, template_id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn set_template_status(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    template_id: &str,
    status: &str,
) -> Result<TemplateRow, ApiError> {
    sqlx::query(
        "UPDATE brand_templates SET status = $3, \
             is_default = CASE WHEN $3 = 'active' \
                               THEN is_default ELSE FALSE END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid",
    )
    .bind(center_id)
    .bind(template_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    fetch_template_tx(tx, center_id, template_id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn set_default_template(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    template_id: &str,
    brand_id: &str,
    kind: &str,
) -> Result<TemplateRow, ApiError> {
    sqlx::query(
        "UPDATE brand_templates SET is_default = FALSE, \
             updated_at = now(), updated_by = $5::uuid \
         WHERE center_id = $1::uuid \
           AND brand_id = $3::uuid AND kind = $4 \
           AND id <> $2::uuid AND is_default",
    )
    .bind(center_id)
    .bind(template_id)
    .bind(brand_id)
    .bind(kind)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE brand_templates SET is_default = TRUE, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid",
    )
    .bind(center_id)
    .bind(template_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    fetch_template_tx(tx, center_id, template_id)
        .await?
        .ok_or_else(ApiError::internal)
}

pub async fn soft_delete_template(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    template_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE brand_templates SET deleted_at = now(), \
             deleted_by = $3::uuid, is_default = FALSE, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid AND id = $2::uuid",
    )
    .bind(center_id)
    .bind(template_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Public resolve, summary and audit
// ---------------------------------------------------------------------

/// Public lookup: an active hostname behind an
/// active brand resolves to the brand display
/// fields. Anything else resolves to nothing, so
/// the endpoint never reveals whether a hostname
/// or brand exists in another state.
pub async fn resolve_hostname(
    pool: &PgPool,
    hostname: &str,
) -> Result<Option<ResolvedBrandRow>, ApiError> {
    let row = sqlx::query(
        "SELECT c.slug AS center_slug, \
                b.slug AS brand_slug, b.display_name, \
                b.tagline, b.primary_color, \
                b.accent_color, b.logo_url, b.logo_text, \
                b.favicon_url, b.contact_email, \
                b.contact_phone, d.hostname \
         FROM brand_domains d \
         JOIN brand_profiles b \
           ON b.id = d.brand_id \
          AND b.center_id = d.center_id \
         JOIN centers c ON c.id = d.center_id \
         WHERE d.hostname = $1 \
           AND d.deleted_at IS NULL \
           AND d.status = 'active' \
           AND b.deleted_at IS NULL \
           AND b.status = 'active'",
    )
    .bind(hostname)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => Ok(Some(ResolvedBrandRow {
            center_slug: row.try_get("center_slug")?,
            brand_slug: row.try_get("brand_slug")?,
            display_name: row.try_get("display_name")?,
            tagline: row.try_get("tagline")?,
            primary_color: row.try_get("primary_color")?,
            accent_color: row.try_get("accent_color")?,
            logo_url: row.try_get("logo_url")?,
            logo_text: row.try_get("logo_text")?,
            favicon_url: row.try_get("favicon_url")?,
            contact_email: row.try_get("contact_email")?,
            contact_phone: row.try_get("contact_phone")?,
            hostname: row.try_get("hostname")?,
        })),
        None => Ok(None),
    }
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let brands = sqlx::query(
        "SELECT count(*) AS brands_total, \
           count(*) FILTER (WHERE status = 'draft') \
               AS brands_draft, \
           count(*) FILTER (WHERE status = 'active') \
               AS brands_active, \
           count(*) FILTER (WHERE status = 'archived') \
               AS brands_archived, \
           COALESCE(bool_or(is_default), FALSE) \
               AS has_default_brand, \
           max(created_at)::text AS latest_brand_at \
         FROM brand_profiles \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    let domains = sqlx::query(
        "SELECT count(*) AS domains_total, \
           count(*) FILTER \
               (WHERE status = 'pending_verification') \
               AS domains_pending, \
           count(*) FILTER (WHERE status = 'verified') \
               AS domains_verified, \
           count(*) FILTER (WHERE status = 'active') \
               AS domains_active, \
           count(*) FILTER (WHERE status = 'disabled') \
               AS domains_disabled \
         FROM brand_domains \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    let templates = sqlx::query(
        "SELECT count(*) AS templates_total, \
           count(*) FILTER (WHERE status = 'draft') \
               AS templates_draft, \
           count(*) FILTER (WHERE status = 'active') \
               AS templates_active, \
           count(*) FILTER (WHERE status = 'archived') \
               AS templates_archived \
         FROM brand_templates \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        brands_total: brands.try_get("brands_total")?,
        brands_draft: brands.try_get("brands_draft")?,
        brands_active: brands.try_get("brands_active")?,
        brands_archived: brands.try_get("brands_archived")?,
        has_default_brand: brands.try_get("has_default_brand")?,
        domains_total: domains.try_get("domains_total")?,
        domains_pending: domains.try_get("domains_pending")?,
        domains_verified: domains.try_get("domains_verified")?,
        domains_active: domains.try_get("domains_active")?,
        domains_disabled: domains.try_get("domains_disabled")?,
        templates_total: templates.try_get("templates_total")?,
        templates_draft: templates.try_get("templates_draft")?,
        templates_active: templates.try_get("templates_active")?,
        templates_archived: templates.try_get("templates_archived")?,
        latest_brand_at: brands.try_get("latest_brand_at")?,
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
