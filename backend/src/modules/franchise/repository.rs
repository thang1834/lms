//! SQL repository for the franchise partner
//! and white-label registry (feature 79):
//! every query is scoped by the caller's
//! `center_id`, and writes run inside the
//! service transaction together with their
//! audit rows. The domain reference is stored
//! as stated and never resolved; no tenant is
//! created and no branding row of feature 50
//! is read or written here.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

/// One franchise partner of a center, with
/// package and checklist rollups.
#[derive(Debug, Clone)]
pub struct PartnerRow {
    pub id: String,
    pub code: String,
    pub organization_name: String,
    pub region_label: Option<String>,
    pub description: Option<String>,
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

/// One white-label package with its partner
/// summary. `domain_reference` is an
/// unverified string, never a resolved or
/// owned hostname.
#[derive(Debug, Clone)]
pub struct PackageRow {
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
    pub logo_reference: Option<String>,
    pub domain_reference: Option<String>,
    pub status: String,
    pub activated_at: Option<String>,
    pub checklist_total: i64,
    pub checklist_done: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One operational readiness checklist item.
#[derive(Debug, Clone)]
pub struct ChecklistRow {
    pub id: String,
    pub partner_id: String,
    pub partner_code: Option<String>,
    pub partner_organization_name: Option<String>,
    pub package_id: Option<String>,
    pub package_code: Option<String>,
    pub package_display_name: Option<String>,
    pub kind: String,
    pub title: String,
    pub description: Option<String>,
    pub is_required: bool,
    pub due_date: Option<String>,
    pub is_overdue: bool,
    pub sort_order: i32,
    pub status: String,
    pub completed_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Registry counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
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

const PARTNER_COLUMNS: &str = "p.id::text AS id, p.code, \
    p.organization_name, p.region_label, \
    p.description, p.status, \
    p.status_changed_at::text AS status_changed_at, \
    (SELECT count(*) \
     FROM franchise_white_label_packages w \
     WHERE w.partner_id = p.id \
       AND w.deleted_at IS NULL) AS packages_total, \
    (SELECT count(*) \
     FROM franchise_white_label_packages w \
     WHERE w.partner_id = p.id \
       AND w.deleted_at IS NULL \
       AND w.status = 'active') AS packages_active, \
    (SELECT count(*) FROM franchise_checklist_items i \
     WHERE i.partner_id = p.id \
       AND i.deleted_at IS NULL) AS checklist_total, \
    (SELECT coalesce(sum(1), 0)::bigint \
     FROM franchise_checklist_items i \
     WHERE i.partner_id = p.id \
       AND i.deleted_at IS NULL \
       AND i.is_required) AS checklist_required_total, \
    (SELECT coalesce(sum(1), 0)::bigint \
     FROM franchise_checklist_items i \
     WHERE i.partner_id = p.id \
       AND i.deleted_at IS NULL \
       AND i.is_required \
       AND i.status IN ('done', 'waived')) \
        AS checklist_required_done, \
    (SELECT count(*) FROM franchise_checklist_items i \
     WHERE i.partner_id = p.id \
       AND i.deleted_at IS NULL \
       AND i.status = 'blocked') AS checklist_blocked, \
    (SELECT count(*) FROM franchise_checklist_items i \
     WHERE i.partner_id = p.id \
       AND i.deleted_at IS NULL \
       AND i.due_date IS NOT NULL \
       AND i.due_date < current_date \
       AND i.status NOT IN ('done', 'waived')) \
        AS checklist_overdue_open, \
    u.full_name AS created_by_name, \
    p.created_at::text AS created_at, \
    p.updated_at::text AS updated_at";

const PARTNER_FROM: &str = "FROM franchise_partners p \
    LEFT JOIN users u ON u.id = p.created_by";

const PACKAGE_COLUMNS: &str = "w.id::text AS id, \
    w.partner_id::text AS partner_id, \
    p.code AS partner_code, \
    p.organization_name AS partner_organization_name, \
    p.status AS partner_status, \
    w.code, w.display_name, w.tagline, \
    w.primary_color, w.accent_color, \
    w.logo_reference, w.domain_reference, \
    w.status, w.activated_at::text AS activated_at, \
    (SELECT count(*) FROM franchise_checklist_items i \
     WHERE i.package_id = w.id \
       AND i.deleted_at IS NULL) AS checklist_total, \
    (SELECT coalesce(sum(1), 0)::bigint \
     FROM franchise_checklist_items i \
     WHERE i.package_id = w.id \
       AND i.deleted_at IS NULL \
       AND i.status IN ('done', 'waived')) \
        AS checklist_done, \
    u.full_name AS created_by_name, \
    w.created_at::text AS created_at, \
    w.updated_at::text AS updated_at";

const PACKAGE_FROM: &str = "FROM franchise_white_label_packages w \
    LEFT JOIN franchise_partners p ON p.id = w.partner_id \
    LEFT JOIN users u ON u.id = w.created_by";

const CHECKLIST_COLUMNS: &str = "i.id::text AS id, \
    i.partner_id::text AS partner_id, \
    p.code AS partner_code, \
    p.organization_name AS partner_organization_name, \
    i.package_id::text AS package_id, \
    w.code AS package_code, \
    w.display_name AS package_display_name, \
    i.kind, i.title, i.description, i.is_required, \
    i.due_date::text AS due_date, \
    (i.due_date IS NOT NULL \
        AND i.due_date < current_date \
        AND i.status NOT IN ('done', 'waived')) \
        AS is_overdue, \
    i.sort_order, i.status, \
    i.completed_at::text AS completed_at, \
    u.full_name AS created_by_name, \
    i.created_at::text AS created_at, \
    i.updated_at::text AS updated_at";

const CHECKLIST_FROM: &str = "FROM franchise_checklist_items i \
    LEFT JOIN franchise_partners p ON p.id = i.partner_id \
    LEFT JOIN franchise_white_label_packages w \
        ON w.id = i.package_id \
    LEFT JOIN users u ON u.id = i.created_by";

fn partner_from_row(row: &sqlx::postgres::PgRow) -> Result<PartnerRow, ApiError> {
    Ok(PartnerRow {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        organization_name: row.try_get("organization_name")?,
        region_label: row.try_get("region_label")?,
        description: row.try_get("description")?,
        status: row.try_get("status")?,
        status_changed_at: row.try_get("status_changed_at")?,
        packages_total: row.try_get("packages_total")?,
        packages_active: row.try_get("packages_active")?,
        checklist_total: row.try_get("checklist_total")?,
        checklist_required_total: row.try_get("checklist_required_total")?,
        checklist_required_done: row.try_get("checklist_required_done")?,
        checklist_blocked: row.try_get("checklist_blocked")?,
        checklist_overdue_open: row.try_get("checklist_overdue_open")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn package_from_row(row: &sqlx::postgres::PgRow) -> Result<PackageRow, ApiError> {
    Ok(PackageRow {
        id: row.try_get("id")?,
        partner_id: row.try_get("partner_id")?,
        partner_code: row.try_get("partner_code")?,
        partner_organization_name: row.try_get("partner_organization_name")?,
        partner_status: row.try_get("partner_status")?,
        code: row.try_get("code")?,
        display_name: row.try_get("display_name")?,
        tagline: row.try_get("tagline")?,
        primary_color: row.try_get("primary_color")?,
        accent_color: row.try_get("accent_color")?,
        logo_reference: row.try_get("logo_reference")?,
        domain_reference: row.try_get("domain_reference")?,
        status: row.try_get("status")?,
        activated_at: row.try_get("activated_at")?,
        checklist_total: row.try_get("checklist_total")?,
        checklist_done: row.try_get("checklist_done")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn checklist_from_row(row: &sqlx::postgres::PgRow) -> Result<ChecklistRow, ApiError> {
    Ok(ChecklistRow {
        id: row.try_get("id")?,
        partner_id: row.try_get("partner_id")?,
        partner_code: row.try_get("partner_code")?,
        partner_organization_name: row.try_get("partner_organization_name")?,
        package_id: row.try_get("package_id")?,
        package_code: row.try_get("package_code")?,
        package_display_name: row.try_get("package_display_name")?,
        kind: row.try_get("kind")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        is_required: row.try_get("is_required")?,
        due_date: row.try_get("due_date")?,
        is_overdue: row.try_get("is_overdue")?,
        sort_order: row.try_get("sort_order")?,
        status: row.try_get("status")?,
        completed_at: row.try_get("completed_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

// ---------------------------------------------------------------------
// Partners
// ---------------------------------------------------------------------

/// Whether another live partner of this center
/// already uses the code.
pub async fn partner_code_taken(
    pool: &PgPool,
    center_id: &str,
    code: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM franchise_partners \
         WHERE center_id = $1::uuid AND code = $2 \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR id <> $3::uuid)",
    )
    .bind(center_id)
    .bind(code)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_partners(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PartnerRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM franchise_partners \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2)",
    )
    .bind(center_id)
    .bind(status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {PARTNER_COLUMNS} {PARTNER_FROM} \
         WHERE p.center_id = $1::uuid AND p.deleted_at IS NULL \
           AND ($2::text IS NULL OR p.status = $2) \
         ORDER BY (p.status = 'active') DESC, \
                  (p.status = 'negotiating') DESC, \
                  p.code ASC, p.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut partners = Vec::with_capacity(rows.len());
    for row in &rows {
        partners.push(partner_from_row(row)?);
    }
    Ok((partners, total))
}

pub async fn get_partner(
    pool: &PgPool,
    center_id: &str,
    partner_id: &str,
) -> Result<Option<PartnerRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {PARTNER_COLUMNS} {PARTNER_FROM} \
         WHERE p.id = $1::uuid AND p.center_id = $2::uuid \
           AND p.deleted_at IS NULL"
    )))
    .bind(partner_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(partner_from_row).transpose()
}

/// The status of one live partner of this
/// center, when it exists.
pub async fn partner_status_of(
    pool: &PgPool,
    center_id: &str,
    partner_id: &str,
) -> Result<Option<String>, ApiError> {
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM franchise_partners \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(partner_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    Ok(status)
}

/// Validated partner fields ready to persist.
pub struct PartnerFields {
    pub code: String,
    pub organization_name: String,
    pub region_label: Option<String>,
    pub description: Option<String>,
}

pub async fn insert_partner_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &PartnerFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO franchise_partners \
             (center_id, code, organization_name, \
              region_label, description, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, \
                 $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.code)
    .bind(&fields.organization_name)
    .bind(&fields.region_label)
    .bind(&fields.description)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_partner_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    partner_id: &str,
    fields: &PartnerFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE franchise_partners SET \
             code = $3, organization_name = $4, \
             region_label = $5, description = $6, \
             updated_at = now(), updated_by = $7::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(partner_id)
    .bind(center_id)
    .bind(&fields.code)
    .bind(&fields.organization_name)
    .bind(&fields.region_label)
    .bind(&fields.description)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one partner row and returns the
/// fields its lifecycle transitions decide on,
/// so concurrent transitions serialize per
/// partner.
pub struct LockedPartner {
    pub status: String,
    pub packages_active: i64,
    pub checklist_required_open: i64,
}

pub async fn lock_partner_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    partner_id: &str,
) -> Result<Option<LockedPartner>, ApiError> {
    let row = sqlx::query(
        "SELECT p.status, \
            (SELECT count(*) \
             FROM franchise_white_label_packages w \
             WHERE w.partner_id = p.id \
               AND w.deleted_at IS NULL \
               AND w.status = 'active') AS packages_active, \
            (SELECT coalesce(sum(1), 0)::bigint \
             FROM franchise_checklist_items i \
             WHERE i.partner_id = p.id \
               AND i.deleted_at IS NULL \
               AND i.is_required \
               AND i.status NOT IN ('done', 'waived')) \
                AS checklist_required_open \
         FROM franchise_partners p \
         WHERE p.id = $1::uuid AND p.center_id = $2::uuid \
           AND p.deleted_at IS NULL FOR UPDATE OF p",
    )
    .bind(partner_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedPartner {
            status: row.try_get("status")?,
            packages_active: row.try_get("packages_active")?,
            checklist_required_open: row.try_get("checklist_required_open")?,
        })
    })
    .transpose()
}

pub async fn set_partner_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    partner_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE franchise_partners SET \
             status = $3, status_changed_at = now(), \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(partner_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Returns every active package of the partner
/// to draft (suspension / termination), in the
/// same transaction. Returns how many.
pub async fn deactivate_partner_packages_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    partner_id: &str,
) -> Result<u64, ApiError> {
    let result = sqlx::query(
        "UPDATE franchise_white_label_packages SET \
             status = 'draft', activated_at = NULL, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid \
           AND partner_id = $2::uuid \
           AND status = 'active' AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(partner_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(result.rows_affected())
}

/// Soft-deletes one partner together with its
/// packages and checklist items. Returns
/// (packages closed, checklist items closed).
pub async fn delete_partner_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    partner_id: &str,
) -> Result<(u64, u64), ApiError> {
    let items = sqlx::query(
        "UPDATE franchise_checklist_items SET \
             deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid \
           AND partner_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(partner_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    let packages = sqlx::query(
        "UPDATE franchise_white_label_packages SET \
             deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid \
           AND partner_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(partner_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE franchise_partners SET \
             deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(partner_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok((packages.rows_affected(), items.rows_affected()))
}

// ---------------------------------------------------------------------
// White-label packages
// ---------------------------------------------------------------------

pub async fn package_code_taken(
    pool: &PgPool,
    center_id: &str,
    code: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM franchise_white_label_packages \
         WHERE center_id = $1::uuid AND code = $2 \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR id <> $3::uuid)",
    )
    .bind(center_id)
    .bind(code)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn package_domain_taken(
    pool: &PgPool,
    center_id: &str,
    domain_reference: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM franchise_white_label_packages \
         WHERE center_id = $1::uuid \
           AND domain_reference = $2 \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR id <> $3::uuid)",
    )
    .bind(center_id)
    .bind(domain_reference)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_packages(
    pool: &PgPool,
    center_id: &str,
    partner_id: Option<&str>,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PackageRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) \
         FROM franchise_white_label_packages w \
         JOIN franchise_partners p ON p.id = w.partner_id \
         WHERE w.center_id = $1::uuid \
           AND w.deleted_at IS NULL \
           AND p.deleted_at IS NULL \
           AND ($2::text IS NULL OR w.partner_id = $2::uuid) \
           AND ($3::text IS NULL OR w.status = $3)",
    )
    .bind(center_id)
    .bind(partner_id)
    .bind(status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {PACKAGE_COLUMNS} {PACKAGE_FROM} \
         WHERE w.center_id = $1::uuid \
           AND w.deleted_at IS NULL \
           AND p.deleted_at IS NULL \
           AND ($2::text IS NULL OR w.partner_id = $2::uuid) \
           AND ($3::text IS NULL OR w.status = $3) \
         ORDER BY (w.status = 'active') DESC, \
                  w.code ASC, w.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(partner_id)
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut packages = Vec::with_capacity(rows.len());
    for row in &rows {
        packages.push(package_from_row(row)?);
    }
    Ok((packages, total))
}

pub async fn get_package(
    pool: &PgPool,
    center_id: &str,
    package_id: &str,
) -> Result<Option<PackageRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {PACKAGE_COLUMNS} {PACKAGE_FROM} \
         WHERE w.id = $1::uuid AND w.center_id = $2::uuid \
           AND w.deleted_at IS NULL"
    )))
    .bind(package_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(package_from_row).transpose()
}

/// Validated package fields ready to persist.
pub struct PackageFields {
    pub partner_id: String,
    pub code: String,
    pub display_name: String,
    pub tagline: Option<String>,
    pub primary_color: String,
    pub accent_color: String,
    pub logo_reference: Option<String>,
    pub domain_reference: Option<String>,
}

pub async fn insert_package_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &PackageFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO franchise_white_label_packages \
             (center_id, partner_id, code, display_name, \
              tagline, primary_color, accent_color, \
              logo_reference, domain_reference, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, \
                 $8, $9, $10::uuid, $10::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.partner_id)
    .bind(&fields.code)
    .bind(&fields.display_name)
    .bind(&fields.tagline)
    .bind(&fields.primary_color)
    .bind(&fields.accent_color)
    .bind(&fields.logo_reference)
    .bind(&fields.domain_reference)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_package_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    package_id: &str,
    fields: &PackageFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE franchise_white_label_packages SET \
             partner_id = $3::uuid, code = $4, \
             display_name = $5, tagline = $6, \
             primary_color = $7, accent_color = $8, \
             logo_reference = $9, domain_reference = $10, \
             updated_at = now(), updated_by = $11::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(package_id)
    .bind(center_id)
    .bind(&fields.partner_id)
    .bind(&fields.code)
    .bind(&fields.display_name)
    .bind(&fields.tagline)
    .bind(&fields.primary_color)
    .bind(&fields.accent_color)
    .bind(&fields.logo_reference)
    .bind(&fields.domain_reference)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one package row (and reads its
/// partner status) so activation serializes
/// per package.
pub struct LockedPackage {
    pub partner_id: String,
    pub partner_status: String,
    pub status: String,
    pub has_domain_reference: bool,
    pub partner_has_other_active: bool,
}

pub async fn lock_package_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    package_id: &str,
) -> Result<Option<LockedPackage>, ApiError> {
    let row = sqlx::query(
        "SELECT w.partner_id::text AS partner_id, \
                p.status AS partner_status, w.status, \
                w.domain_reference IS NOT NULL \
                    AS has_domain_reference, \
                EXISTS (SELECT 1 \
                    FROM franchise_white_label_packages o \
                    WHERE o.partner_id = w.partner_id \
                      AND o.id <> w.id \
                      AND o.status = 'active' \
                      AND o.deleted_at IS NULL) \
                    AS partner_has_other_active \
         FROM franchise_white_label_packages w \
         JOIN franchise_partners p ON p.id = w.partner_id \
         WHERE w.id = $1::uuid AND w.center_id = $2::uuid \
           AND w.deleted_at IS NULL \
           AND p.deleted_at IS NULL FOR UPDATE OF w",
    )
    .bind(package_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedPackage {
            partner_id: row.try_get("partner_id")?,
            partner_status: row.try_get("partner_status")?,
            status: row.try_get("status")?,
            has_domain_reference: row.try_get("has_domain_reference")?,
            partner_has_other_active: row.try_get("partner_has_other_active")?,
        })
    })
    .transpose()
}

pub async fn set_package_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    package_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE franchise_white_label_packages SET \
             status = $3, \
             activated_at = CASE WHEN $3 = 'active' \
                 THEN now() ELSE NULL END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(package_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Soft-deletes one package; checklist items
/// that pointed at it keep their partner and
/// lose the package link. Returns how many
/// items were unlinked.
pub async fn delete_package_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    package_id: &str,
) -> Result<u64, ApiError> {
    let items = sqlx::query(
        "UPDATE franchise_checklist_items SET \
             package_id = NULL, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE center_id = $1::uuid \
           AND package_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(package_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE franchise_white_label_packages SET \
             deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(package_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(items.rows_affected())
}

// ---------------------------------------------------------------------
// Checklist items
// ---------------------------------------------------------------------

/// The partner one live package belongs to,
/// when the package exists in this center.
pub async fn package_partner_of(
    pool: &PgPool,
    center_id: &str,
    package_id: &str,
) -> Result<Option<String>, ApiError> {
    let partner_id: Option<String> = sqlx::query_scalar(
        "SELECT partner_id::text \
         FROM franchise_white_label_packages \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(package_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    Ok(partner_id)
}

pub async fn list_checklist_items(
    pool: &PgPool,
    center_id: &str,
    partner_id: Option<&str>,
    status: Option<&str>,
    kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ChecklistRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM franchise_checklist_items i \
         JOIN franchise_partners p ON p.id = i.partner_id \
         WHERE i.center_id = $1::uuid \
           AND i.deleted_at IS NULL \
           AND p.deleted_at IS NULL \
           AND ($2::text IS NULL OR i.partner_id = $2::uuid) \
           AND ($3::text IS NULL OR i.status = $3) \
           AND ($4::text IS NULL OR i.kind = $4)",
    )
    .bind(center_id)
    .bind(partner_id)
    .bind(status)
    .bind(kind)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CHECKLIST_COLUMNS} {CHECKLIST_FROM} \
         WHERE i.center_id = $1::uuid \
           AND i.deleted_at IS NULL \
           AND p.deleted_at IS NULL \
           AND ($2::text IS NULL OR i.partner_id = $2::uuid) \
           AND ($3::text IS NULL OR i.status = $3) \
           AND ($4::text IS NULL OR i.kind = $4) \
         ORDER BY (i.status = 'blocked') DESC, \
                  i.sort_order ASC, \
                  i.due_date ASC NULLS LAST, i.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(center_id)
    .bind(partner_id)
    .bind(status)
    .bind(kind)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(checklist_from_row(row)?);
    }
    Ok((items, total))
}

pub async fn get_checklist_item(
    pool: &PgPool,
    center_id: &str,
    item_id: &str,
) -> Result<Option<ChecklistRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CHECKLIST_COLUMNS} {CHECKLIST_FROM} \
         WHERE i.id = $1::uuid AND i.center_id = $2::uuid \
           AND i.deleted_at IS NULL"
    )))
    .bind(item_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(checklist_from_row).transpose()
}

/// Validated checklist fields ready to persist.
pub struct ChecklistFields {
    pub partner_id: String,
    pub package_id: Option<String>,
    pub kind: String,
    pub title: String,
    pub description: Option<String>,
    pub is_required: bool,
    pub due_date: Option<String>,
    pub sort_order: i32,
}

pub async fn insert_checklist_item_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &ChecklistFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO franchise_checklist_items \
             (center_id, partner_id, package_id, kind, \
              title, description, is_required, \
              due_date, sort_order, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, \
                 $6, $7, $8::date, $9, \
                 $10::uuid, $10::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.partner_id)
    .bind(&fields.package_id)
    .bind(&fields.kind)
    .bind(&fields.title)
    .bind(&fields.description)
    .bind(fields.is_required)
    .bind(&fields.due_date)
    .bind(fields.sort_order)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_checklist_item_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    item_id: &str,
    fields: &ChecklistFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE franchise_checklist_items SET \
             partner_id = $3::uuid, package_id = $4::uuid, \
             kind = $5, title = $6, description = $7, \
             is_required = $8, due_date = $9::date, \
             sort_order = $10, \
             updated_at = now(), updated_by = $11::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(item_id)
    .bind(center_id)
    .bind(&fields.partner_id)
    .bind(&fields.package_id)
    .bind(&fields.kind)
    .bind(&fields.title)
    .bind(&fields.description)
    .bind(fields.is_required)
    .bind(&fields.due_date)
    .bind(fields.sort_order)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one checklist item and returns the
/// fields its transitions decide on.
pub struct LockedChecklistItem {
    pub kind: String,
    pub is_required: bool,
    pub status: String,
}

pub async fn lock_checklist_item_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    item_id: &str,
) -> Result<Option<LockedChecklistItem>, ApiError> {
    let row = sqlx::query(
        "SELECT kind, is_required, status \
         FROM franchise_checklist_items \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(item_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedChecklistItem {
            kind: row.try_get("kind")?,
            is_required: row.try_get("is_required")?,
            status: row.try_get("status")?,
        })
    })
    .transpose()
}

pub async fn set_checklist_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    item_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE franchise_checklist_items SET \
             status = $3, \
             completed_at = CASE WHEN $3 = 'done' \
                 THEN now() ELSE NULL END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(item_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_checklist_item_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    item_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE franchise_checklist_items SET \
             deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(item_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM franchise_partners \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS partners_total, \
           (SELECT count(*) FROM franchise_partners \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'prospect') AS partners_prospect, \
           (SELECT count(*) FROM franchise_partners \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'negotiating') \
               AS partners_negotiating, \
           (SELECT count(*) FROM franchise_partners \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'active') AS partners_active, \
           (SELECT count(*) FROM franchise_partners \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'suspended') AS partners_suspended, \
           (SELECT count(*) FROM franchise_partners \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'terminated') \
               AS partners_terminated, \
           (SELECT count(*) \
            FROM franchise_white_label_packages w \
            JOIN franchise_partners p \
              ON p.id = w.partner_id \
            WHERE w.center_id = $1::uuid \
              AND w.deleted_at IS NULL \
              AND p.deleted_at IS NULL) AS packages_total, \
           (SELECT count(*) \
            FROM franchise_white_label_packages w \
            JOIN franchise_partners p \
              ON p.id = w.partner_id \
            WHERE w.center_id = $1::uuid \
              AND w.deleted_at IS NULL \
              AND p.deleted_at IS NULL \
              AND w.status = 'draft') AS packages_draft, \
           (SELECT count(*) \
            FROM franchise_white_label_packages w \
            JOIN franchise_partners p \
              ON p.id = w.partner_id \
            WHERE w.center_id = $1::uuid \
              AND w.deleted_at IS NULL \
              AND p.deleted_at IS NULL \
              AND w.status = 'active') AS packages_active, \
           (SELECT count(*) FROM franchise_checklist_items i \
            JOIN franchise_partners p \
              ON p.id = i.partner_id \
            WHERE i.center_id = $1::uuid \
              AND i.deleted_at IS NULL \
              AND p.deleted_at IS NULL) AS checklist_total, \
           (SELECT count(*) FROM franchise_checklist_items i \
            JOIN franchise_partners p \
              ON p.id = i.partner_id \
            WHERE i.center_id = $1::uuid \
              AND i.deleted_at IS NULL \
              AND p.deleted_at IS NULL \
              AND i.status = 'pending') AS checklist_pending, \
           (SELECT count(*) FROM franchise_checklist_items i \
            JOIN franchise_partners p \
              ON p.id = i.partner_id \
            WHERE i.center_id = $1::uuid \
              AND i.deleted_at IS NULL \
              AND p.deleted_at IS NULL \
              AND i.status = 'in_progress') \
               AS checklist_in_progress, \
           (SELECT count(*) FROM franchise_checklist_items i \
            JOIN franchise_partners p \
              ON p.id = i.partner_id \
            WHERE i.center_id = $1::uuid \
              AND i.deleted_at IS NULL \
              AND p.deleted_at IS NULL \
              AND i.status = 'done') AS checklist_done, \
           (SELECT count(*) FROM franchise_checklist_items i \
            JOIN franchise_partners p \
              ON p.id = i.partner_id \
            WHERE i.center_id = $1::uuid \
              AND i.deleted_at IS NULL \
              AND p.deleted_at IS NULL \
              AND i.status = 'blocked') AS checklist_blocked, \
           (SELECT count(*) FROM franchise_checklist_items i \
            JOIN franchise_partners p \
              ON p.id = i.partner_id \
            WHERE i.center_id = $1::uuid \
              AND i.deleted_at IS NULL \
              AND p.deleted_at IS NULL \
              AND i.status = 'waived') AS checklist_waived, \
           (SELECT coalesce(sum(1), 0)::bigint \
            FROM franchise_checklist_items i \
            JOIN franchise_partners p \
              ON p.id = i.partner_id \
            WHERE i.center_id = $1::uuid \
              AND i.deleted_at IS NULL \
              AND p.deleted_at IS NULL \
              AND i.is_required \
              AND i.status NOT IN ('done', 'waived')) \
               AS checklist_required_open, \
           (SELECT count(*) FROM franchise_checklist_items i \
            JOIN franchise_partners p \
              ON p.id = i.partner_id \
            WHERE i.center_id = $1::uuid \
              AND i.deleted_at IS NULL \
              AND p.deleted_at IS NULL \
              AND i.due_date IS NOT NULL \
              AND i.due_date < current_date \
              AND i.status NOT IN ('done', 'waived')) \
               AS checklist_overdue_open",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        partners_total: row.try_get("partners_total")?,
        partners_prospect: row.try_get("partners_prospect")?,
        partners_negotiating: row.try_get("partners_negotiating")?,
        partners_active: row.try_get("partners_active")?,
        partners_suspended: row.try_get("partners_suspended")?,
        partners_terminated: row.try_get("partners_terminated")?,
        packages_total: row.try_get("packages_total")?,
        packages_draft: row.try_get("packages_draft")?,
        packages_active: row.try_get("packages_active")?,
        checklist_total: row.try_get("checklist_total")?,
        checklist_pending: row.try_get("checklist_pending")?,
        checklist_in_progress: row.try_get("checklist_in_progress")?,
        checklist_done: row.try_get("checklist_done")?,
        checklist_blocked: row.try_get("checklist_blocked")?,
        checklist_waived: row.try_get("checklist_waived")?,
        checklist_required_open: row.try_get("checklist_required_open")?,
        checklist_overdue_open: row.try_get("checklist_overdue_open")?,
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
