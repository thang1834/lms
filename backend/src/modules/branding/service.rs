//! Service layer for the multi-center /
//! multi-brand registry (feature 50): brand
//! profiles with a draft/active/archived
//! lifecycle and one default per center,
//! hostname registration with a
//! pending-verification/verified/active/disabled
//! lifecycle and one primary per brand, message
//! templates with a placeholder allowlist and
//! one default per brand and kind, and the
//! public hostname resolve lookup. Handlers
//! authenticate and check the permission; this
//! layer re-checks the matrix role from the
//! caller's roles, so a custom role holding a
//! permission alone reaches nothing.
//!
//! Boundary: no domain is bought, no DNS record
//! is checked and no template is rendered or
//! sent here. Verification and activation are
//! registry states staff move by hand; logo and
//! favicon stay URL or text references because
//! no file storage is wired yet. The existing
//! `website_settings` record stays the center
//! website branding; brand profiles are the
//! multi-brand layer above it.
//!
//! Assumptions pending the owner's word: the
//! lifecycles above, hostnames unique across
//! the whole platform, the template kinds and
//! placeholder allowlist, and the roles in the
//! migration.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::branding::repository::{
    self, BrandFields, BrandFilter, BrandRow, DomainFields, DomainFilter, DomainRow,
    ResolvedBrandRow, SummaryRow, TemplateFields, TemplateFilter, TemplateRow,
};

pub const BRAND_STATUSES: [&str; 3] = ["draft", "active", "archived"];
pub const DOMAIN_STATUSES: [&str; 4] = ["pending_verification", "verified", "active", "disabled"];
pub const DOMAIN_KINDS: [&str; 2] = ["subdomain", "custom_domain"];
pub const TEMPLATE_KINDS: [&str; 4] = ["email", "certificate", "invoice", "receipt"];
pub const TEMPLATE_STATUSES: [&str; 3] = ["draft", "active", "archived"];

/// Placeholders a template body or subject may
/// use, written `{{student_name}}` and so on.
/// Anything outside this list is refused at
/// write time so a typo never reaches a render
/// follow-up.
pub const TEMPLATE_PLACEHOLDERS: [&str; 12] = [
    "brand_name",
    "center_name",
    "student_name",
    "parent_name",
    "course_name",
    "class_name",
    "teacher_name",
    "amount_vnd",
    "due_date",
    "certificate_code",
    "issue_date",
    "support_email",
];

/// Roles that may read the brand registry.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage the brand registry.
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

fn brand_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "BRAND_NOT_FOUND",
        "The requested brand does not exist.",
    )
}

fn brand_slug_taken() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "BRAND_SLUG_ALREADY_EXISTS",
        "This brand slug is already used in the center.",
    )
}

fn brand_invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "BRAND_INVALID_TRANSITION",
        "This brand cannot change state that way.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn brand_is_default() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "BRAND_IS_DEFAULT",
        "The default brand cannot be archived or deleted; set another default first.",
    )
}

fn domain_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "BRAND_DOMAIN_NOT_FOUND",
        "The requested brand hostname does not exist.",
    )
}

fn hostname_taken() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "BRAND_HOSTNAME_ALREADY_EXISTS",
        "This hostname is already registered on the platform.",
    )
}

fn domain_invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "BRAND_DOMAIN_INVALID_TRANSITION",
        "This hostname cannot change state that way.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn template_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "BRAND_TEMPLATE_NOT_FOUND",
        "The requested brand template does not exist.",
    )
}

fn template_invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "BRAND_TEMPLATE_INVALID_TRANSITION",
        "This template cannot change state that way.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn unknown_placeholder(name: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "BRAND_TEMPLATE_UNKNOWN_PLACEHOLDER",
        "This template uses a placeholder outside the allowlist.",
    );
    error.details = Some(serde_json::json!({ "placeholder": name }));
    error
}

fn brand_not_resolved() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "BRAND_NOT_RESOLVED",
        "No active brand resolves for this hostname.",
    )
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

/// Brand slugs are lowercase letters, digits and
/// inner hyphens, 3-64 characters, so they stay
/// safe in URLs and subdomains.
pub fn clean_slug(raw: &str) -> Result<String, ApiError> {
    let slug = raw.trim().to_lowercase();
    let valid = (3..=64).contains(&slug.chars().count())
        && slug
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric())
        && slug
            .chars()
            .last()
            .is_some_and(|ch| ch.is_ascii_alphanumeric())
        && slug
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        && !slug.contains("--");
    if valid {
        Ok(slug)
    } else {
        Err(ApiError::validation(
            "slug must be 3-64 lowercase letters, digits or inner hyphens.",
        ))
    }
}

/// Derives a slug from the brand name when the
/// manager does not pick one. Non-ASCII letters
/// (Vietnamese diacritics included) are dropped,
/// so a name with no ASCII stem falls back to a
/// generated `brand-…` slug.
pub fn slug_from_name(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = true;
    for ch in name.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            slug.push(lower);
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
        if slug.chars().count() >= 48 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.chars().count() >= 3 {
        slug
    } else {
        let suffix: u32 = rand::random::<u32>() % 90_000 + 10_000;
        format!("brand-{suffix}")
    }
}

/// Brand colors are `#rrggbb` hex, stored
/// lowercase.
pub fn clean_color(raw: &str, field: &'static str) -> Result<String, ApiError> {
    let color = raw.trim().to_lowercase();
    let valid = color.len() == 7
        && color.starts_with('#')
        && color[1..].chars().all(|ch| ch.is_ascii_hexdigit());
    if valid {
        Ok(color)
    } else {
        Err(ApiError::validation(match field {
            "accentColor" => "accentColor must be a #rrggbb hex color.",
            _ => "primaryColor must be a #rrggbb hex color.",
        }))
    }
}

/// Logo and favicon references are https URLs or
/// root-relative paths. Credentials in the URL
/// are refused, the same seam document storage
/// references keep.
pub fn clean_asset_url(raw: Option<&str>, field: &'static str) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) => {
            let trimmed = value.trim().to_string();
            if trimmed.is_empty() {
                return Ok(None);
            }
            let valid = trimmed.chars().count() <= 500
                && !trimmed.contains(char::is_whitespace)
                && (trimmed.starts_with("https://") || trimmed.starts_with('/'))
                && !trimmed.contains('@');
            if valid {
                Ok(Some(trimmed))
            } else {
                Err(ApiError::validation(match field {
                    "faviconUrl" => {
                        "faviconUrl must be an https URL or root-relative path without credentials."
                    }
                    _ => "logoUrl must be an https URL or root-relative path without credentials.",
                }))
            }
        }
    }
}

/// Hostnames are lowercase DNS names with at
/// least one dot, labels of letters, digits and
/// inner hyphens. Schemes, ports, paths and
/// wildcards are refused: staff register the
/// bare hostname only.
pub fn clean_hostname(raw: &str) -> Result<String, ApiError> {
    let hostname = raw.trim().trim_end_matches('.').to_lowercase();
    let labels: Vec<&str> = hostname.split('.').collect();
    let valid = (4..=253).contains(&hostname.chars().count())
        && labels.len() >= 2
        && labels.iter().all(|label| {
            (1..=63).contains(&label.chars().count())
                && label
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric())
                && label
                    .chars()
                    .last()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric())
                && label
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        })
        && labels.last().is_some_and(|tld| {
            tld.chars().count() >= 2 && tld.chars().all(|ch| ch.is_ascii_alphabetic())
        });
    if valid {
        Ok(hostname)
    } else {
        Err(ApiError::validation(
            "hostname must be a bare DNS name such as hoc.example.edu.vn, without scheme, port or path.",
        ))
    }
}

/// Generates the DNS TXT verification value staff
/// publish to prove hostname ownership. It is
/// public once in DNS, so it is stored and shown
/// in the registry.
pub fn generate_verification_code() -> String {
    let mut bytes = [0u8; 16];
    for byte in &mut bytes {
        *byte = rand::random::<u8>();
    }
    let mut hex = String::with_capacity(32);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    format!("lms-brand-verify={hex}")
}

/// Extracts `{{placeholder}}` names from a
/// template text, in order, without duplicates.
pub fn template_placeholders(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let name = after[..end].trim().to_string();
        if !name.is_empty() && !found.contains(&name) {
            found.push(name);
        }
        rest = &after[end + 2..];
    }
    found
}

/// Every placeholder in subject and body must be
/// on the allowlist.
pub fn validate_placeholders(subject: Option<&str>, body: &str) -> Result<(), ApiError> {
    for text in subject.into_iter().chain(std::iter::once(body)) {
        for name in template_placeholders(text) {
            if !TEMPLATE_PLACEHOLDERS.contains(&name.as_str()) {
                return Err(unknown_placeholder(&name));
            }
        }
    }
    Ok(())
}

fn clean_text(raw: &str, max: usize, message: &'static str) -> Result<String, ApiError> {
    let trimmed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() || trimmed.chars().count() > max {
        Err(ApiError::validation(message))
    } else {
        Ok(trimmed)
    }
}

fn clean_optional_text(
    raw: Option<&str>,
    max: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) => {
            let trimmed = value.split_whitespace().collect::<Vec<_>>().join(" ");
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.chars().count() > max {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(trimmed))
            }
        }
    }
}

fn clean_contact_email(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    match clean_optional_text(raw, 160, "contactEmail must be at most 160 characters.")? {
        None => Ok(None),
        Some(email) => {
            let mut parts = email.split('@');
            let valid = matches!(
                (parts.next(), parts.next(), parts.next()),
                (Some(local), Some(domain), None)
                    if !local.is_empty()
                        && domain.contains('.')
                        && !email.contains(char::is_whitespace)
            );
            if valid {
                Ok(Some(email.to_lowercase()))
            } else {
                Err(ApiError::validation(
                    "contactEmail must be a valid email address.",
                ))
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

fn clean_status_filter(
    raw: Option<&str>,
    allowed: &[&str],
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) => {
            let status = value.trim().to_lowercase();
            if allowed.contains(&status.as_str()) {
                Ok(Some(status))
            } else {
                Err(ApiError::validation(message))
            }
        }
    }
}

// ---------------------------------------------------------------------
// Brand profiles
// ---------------------------------------------------------------------

pub struct BrandInput {
    pub name: String,
    pub slug: Option<String>,
    pub display_name: Option<String>,
    pub tagline: Option<String>,
    pub primary_color: Option<String>,
    pub accent_color: Option<String>,
    pub logo_url: Option<String>,
    pub logo_text: Option<String>,
    pub favicon_url: Option<String>,
    pub contact_email: Option<String>,
    pub contact_phone: Option<String>,
}

fn brand_fields(input: &BrandInput) -> Result<BrandFields, ApiError> {
    let name = clean_text(&input.name, 120, "name must be 1-120 characters.")?;
    let slug = match input.slug.as_deref() {
        Some(raw) if !raw.trim().is_empty() => clean_slug(raw)?,
        _ => slug_from_name(&name),
    };
    let display_name = match input.display_name.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            clean_text(raw, 160, "displayName must be 1-160 characters.")?
        }
        _ => name.clone(),
    };
    Ok(BrandFields {
        name,
        slug,
        display_name,
        tagline: clean_optional_text(
            input.tagline.as_deref(),
            240,
            "tagline must be at most 240 characters.",
        )?,
        primary_color: match input.primary_color.as_deref() {
            Some(raw) if !raw.trim().is_empty() => clean_color(raw, "primaryColor")?,
            _ => "#0f766e".to_string(),
        },
        accent_color: match input.accent_color.as_deref() {
            Some(raw) if !raw.trim().is_empty() => clean_color(raw, "accentColor")?,
            _ => "#f59e0b".to_string(),
        },
        logo_url: clean_asset_url(input.logo_url.as_deref(), "logoUrl")?,
        logo_text: clean_optional_text(
            input.logo_text.as_deref(),
            40,
            "logoText must be at most 40 characters.",
        )?,
        favicon_url: clean_asset_url(input.favicon_url.as_deref(), "faviconUrl")?,
        contact_email: clean_contact_email(input.contact_email.as_deref())?,
        contact_phone: clean_optional_text(
            input.contact_phone.as_deref(),
            40,
            "contactPhone must be at most 40 characters.",
        )?,
    })
}

pub struct BrandListQuery<'a> {
    pub status: Option<&'a str>,
}

pub async fn list_brands(
    pool: &PgPool,
    caller: &Caller,
    query: BrandListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<BrandRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = clean_status_filter(
        query.status,
        &BRAND_STATUSES,
        "status must be draft, active or archived.",
    )?;
    repository::list_brands(
        pool,
        &caller.center_id,
        &BrandFilter {
            status: status.as_deref(),
        },
        limit,
        offset,
    )
    .await
}

pub async fn get_brand(
    pool: &PgPool,
    caller: &Caller,
    brand_id: &str,
) -> Result<BrandRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(brand_id) {
        return Err(brand_not_found());
    }
    repository::fetch_brand(pool, &caller.center_id, brand_id)
        .await?
        .ok_or_else(brand_not_found)
}

pub async fn create_brand(
    pool: &PgPool,
    caller: &Caller,
    input: BrandInput,
) -> Result<BrandRow, ApiError> {
    require_manager(caller)?;
    let fields = brand_fields(&input)?;
    if repository::brand_slug_taken(pool, &caller.center_id, &fields.slug, None).await? {
        return Err(brand_slug_taken());
    }
    let mut tx = pool.begin().await?;
    let brand =
        repository::insert_brand(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.brand.create",
        "brand_profile",
        &brand.id,
        serde_json::json!({ "slug": brand.slug, "status": brand.status }),
    )
    .await?;
    tx.commit().await?;
    Ok(brand)
}

pub async fn update_brand(
    pool: &PgPool,
    caller: &Caller,
    brand_id: &str,
    input: BrandInput,
) -> Result<BrandRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(brand_id) {
        return Err(brand_not_found());
    }
    let fields = brand_fields(&input)?;
    if repository::brand_slug_taken(pool, &caller.center_id, &fields.slug, Some(brand_id)).await? {
        return Err(brand_slug_taken());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_brand(&mut tx, &caller.center_id, brand_id)
        .await?
        .ok_or_else(brand_not_found)?;
    if locked.status == "archived" {
        return Err(brand_invalid_transition(&locked.status));
    }
    let brand = repository::update_brand(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        brand_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.brand.update",
        "brand_profile",
        &brand.id,
        serde_json::json!({ "slug": brand.slug, "status": brand.status }),
    )
    .await?;
    tx.commit().await?;
    Ok(brand)
}

/// Brand lifecycle: draft -> active -> archived,
/// archived -> draft. Archiving the default
/// brand is refused so a center never loses its
/// default by accident.
pub async fn set_brand_status(
    pool: &PgPool,
    caller: &Caller,
    brand_id: &str,
    target: &str,
) -> Result<BrandRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(brand_id) {
        return Err(brand_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_brand(&mut tx, &caller.center_id, brand_id)
        .await?
        .ok_or_else(brand_not_found)?;
    let allowed = matches!(
        (locked.status.as_str(), target),
        ("draft", "active") | ("active", "archived") | ("archived", "draft")
    );
    if !allowed {
        return Err(brand_invalid_transition(&locked.status));
    }
    if target == "archived" && locked.is_default {
        return Err(brand_is_default());
    }
    let brand = repository::set_brand_status(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        brand_id,
        target,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.brand.status",
        "brand_profile",
        &brand.id,
        serde_json::json!({
            "slug": brand.slug,
            "from": locked.status,
            "to": target,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(brand)
}

pub async fn set_default_brand(
    pool: &PgPool,
    caller: &Caller,
    brand_id: &str,
) -> Result<BrandRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(brand_id) {
        return Err(brand_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_brand(&mut tx, &caller.center_id, brand_id)
        .await?
        .ok_or_else(brand_not_found)?;
    if locked.status != "active" {
        return Err(brand_invalid_transition(&locked.status));
    }
    let brand =
        repository::set_default_brand(&mut tx, &caller.center_id, &caller.user_id, brand_id)
            .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.brand.set_default",
        "brand_profile",
        &brand.id,
        serde_json::json!({ "slug": brand.slug }),
    )
    .await?;
    tx.commit().await?;
    Ok(brand)
}

/// Only draft or archived brands can be deleted
/// (soft delete); an active brand archives
/// first, and the default brand never deletes.
pub async fn delete_brand(
    pool: &PgPool,
    caller: &Caller,
    brand_id: &str,
) -> Result<BrandRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(brand_id) {
        return Err(brand_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_brand(&mut tx, &caller.center_id, brand_id)
        .await?
        .ok_or_else(brand_not_found)?;
    if locked.is_default {
        return Err(brand_is_default());
    }
    if locked.status == "active" {
        return Err(brand_invalid_transition(&locked.status));
    }
    let brand = repository::fetch_brand(pool, &caller.center_id, brand_id)
        .await?
        .ok_or_else(brand_not_found)?;
    repository::soft_delete_brand(&mut tx, &caller.center_id, &caller.user_id, brand_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.brand.delete",
        "brand_profile",
        brand_id,
        serde_json::json!({ "slug": locked.slug, "status": locked.status }),
    )
    .await?;
    tx.commit().await?;
    Ok(brand)
}

// ---------------------------------------------------------------------
// Brand hostnames
// ---------------------------------------------------------------------

pub struct DomainInput {
    pub brand_id: String,
    pub hostname: String,
    pub kind: Option<String>,
}

pub struct DomainListQuery<'a> {
    pub status: Option<&'a str>,
    pub brand_id: Option<&'a str>,
}

pub async fn list_domains(
    pool: &PgPool,
    caller: &Caller,
    query: DomainListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<DomainRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = clean_status_filter(
        query.status,
        &DOMAIN_STATUSES,
        "status must be pending_verification, verified, active or disabled.",
    )?;
    let brand_id = match query.brand_id {
        Some(raw) if valid_uuid(raw) => Some(raw.to_string()),
        Some(_) => return Err(brand_not_found()),
        None => None,
    };
    repository::list_domains(
        pool,
        &caller.center_id,
        &DomainFilter {
            status: status.as_deref(),
            brand_id: brand_id.as_deref(),
        },
        limit,
        offset,
    )
    .await
}

pub async fn get_domain(
    pool: &PgPool,
    caller: &Caller,
    domain_id: &str,
) -> Result<DomainRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(domain_id) {
        return Err(domain_not_found());
    }
    repository::fetch_domain(pool, &caller.center_id, domain_id)
        .await?
        .ok_or_else(domain_not_found)
}

pub async fn create_domain(
    pool: &PgPool,
    caller: &Caller,
    input: DomainInput,
) -> Result<DomainRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(&input.brand_id) {
        return Err(brand_not_found());
    }
    let hostname = clean_hostname(&input.hostname)?;
    let kind = match input.kind.as_deref() {
        None => "custom_domain".to_string(),
        Some(raw) => {
            let kind = raw.trim().to_lowercase();
            if DOMAIN_KINDS.contains(&kind.as_str()) {
                kind
            } else {
                return Err(ApiError::validation(
                    "kind must be subdomain or custom_domain.",
                ));
            }
        }
    };
    if repository::hostname_taken(pool, &hostname).await? {
        return Err(hostname_taken());
    }
    let mut tx = pool.begin().await?;
    let brand = repository::lock_brand(&mut tx, &caller.center_id, &input.brand_id)
        .await?
        .ok_or_else(brand_not_found)?;
    if brand.status == "archived" {
        return Err(brand_invalid_transition(&brand.status));
    }
    let domain = repository::insert_domain(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &DomainFields {
            brand_id: input.brand_id.clone(),
            hostname,
            kind,
            verification_code: generate_verification_code(),
        },
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.domain.create",
        "brand_domain",
        &domain.id,
        serde_json::json!({
            "brandSlug": brand.slug,
            "kind": domain.kind,
            "status": domain.status,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(domain)
}

/// Hostname lifecycle: `pending_verification` ->
/// verified -> active; active -> disabled ->
/// verified (re-enable goes through activation
/// again). Activation also requires the brand
/// itself to be active, so a draft or archived
/// brand never resolves publicly.
pub async fn set_domain_status(
    pool: &PgPool,
    caller: &Caller,
    domain_id: &str,
    target: &str,
) -> Result<DomainRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(domain_id) {
        return Err(domain_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_domain(&mut tx, &caller.center_id, domain_id)
        .await?
        .ok_or_else(domain_not_found)?;
    let allowed = matches!(
        (locked.status.as_str(), target),
        ("pending_verification" | "disabled", "verified")
            | ("verified", "active")
            | ("active", "disabled")
    );
    if !allowed {
        return Err(domain_invalid_transition(&locked.status));
    }
    if target == "active" {
        let brand = repository::lock_brand(&mut tx, &caller.center_id, &locked.brand_id)
            .await?
            .ok_or_else(brand_not_found)?;
        if brand.status != "active" {
            return Err(brand_invalid_transition(&brand.status));
        }
    }
    let domain = repository::set_domain_status(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        domain_id,
        target,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.domain.status",
        "brand_domain",
        &domain.id,
        serde_json::json!({
            "kind": locked.kind,
            "from": locked.status,
            "to": target,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(domain)
}

pub async fn set_primary_domain(
    pool: &PgPool,
    caller: &Caller,
    domain_id: &str,
) -> Result<DomainRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(domain_id) {
        return Err(domain_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_domain(&mut tx, &caller.center_id, domain_id)
        .await?
        .ok_or_else(domain_not_found)?;
    if locked.status != "active" {
        return Err(domain_invalid_transition(&locked.status));
    }
    let domain = repository::set_primary_domain(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        domain_id,
        &locked.brand_id,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.domain.set_primary",
        "brand_domain",
        &domain.id,
        serde_json::json!({ "kind": locked.kind }),
    )
    .await?;
    tx.commit().await?;
    Ok(domain)
}

/// An active hostname disables first; every
/// other state can be deleted (soft delete),
/// which frees the hostname platform-wide.
pub async fn delete_domain(
    pool: &PgPool,
    caller: &Caller,
    domain_id: &str,
) -> Result<DomainRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(domain_id) {
        return Err(domain_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_domain(&mut tx, &caller.center_id, domain_id)
        .await?
        .ok_or_else(domain_not_found)?;
    if locked.status == "active" {
        return Err(domain_invalid_transition(&locked.status));
    }
    let domain = repository::fetch_domain(pool, &caller.center_id, domain_id)
        .await?
        .ok_or_else(domain_not_found)?;
    repository::soft_delete_domain(&mut tx, &caller.center_id, &caller.user_id, domain_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.domain.delete",
        "brand_domain",
        domain_id,
        serde_json::json!({ "kind": locked.kind, "status": locked.status }),
    )
    .await?;
    tx.commit().await?;
    Ok(domain)
}

// ---------------------------------------------------------------------
// Brand templates
// ---------------------------------------------------------------------

pub struct TemplateInput {
    pub brand_id: String,
    pub kind: String,
    pub name: String,
    pub subject: Option<String>,
    pub body: String,
}

pub struct TemplateListQuery<'a> {
    pub status: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub brand_id: Option<&'a str>,
}

fn template_fields(input: TemplateInput) -> Result<TemplateFields, ApiError> {
    if !valid_uuid(&input.brand_id) {
        return Err(brand_not_found());
    }
    let kind = input.kind.trim().to_lowercase();
    if !TEMPLATE_KINDS.contains(&kind.as_str()) {
        return Err(ApiError::validation(
            "kind must be email, certificate, invoice or receipt.",
        ));
    }
    let name = clean_text(&input.name, 120, "name must be 1-120 characters.")?;
    let subject = clean_optional_text(
        input.subject.as_deref(),
        240,
        "subject must be at most 240 characters.",
    )?;
    if kind == "email" && subject.is_none() {
        return Err(ApiError::validation(
            "subject is required for email templates.",
        ));
    }
    let body = input.body.trim().to_string();
    if body.is_empty() || body.chars().count() > 20_000 {
        return Err(ApiError::validation("body must be 1-20000 characters."));
    }
    validate_placeholders(subject.as_deref(), &body)?;
    Ok(TemplateFields {
        brand_id: input.brand_id,
        kind,
        name,
        subject,
        body,
    })
}

pub async fn list_templates(
    pool: &PgPool,
    caller: &Caller,
    query: TemplateListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<TemplateRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = clean_status_filter(
        query.status,
        &TEMPLATE_STATUSES,
        "status must be draft, active or archived.",
    )?;
    let kind = clean_status_filter(
        query.kind,
        &TEMPLATE_KINDS,
        "kind must be email, certificate, invoice or receipt.",
    )?;
    let brand_id = match query.brand_id {
        Some(raw) if valid_uuid(raw) => Some(raw.to_string()),
        Some(_) => return Err(brand_not_found()),
        None => None,
    };
    repository::list_templates(
        pool,
        &caller.center_id,
        &TemplateFilter {
            status: status.as_deref(),
            kind: kind.as_deref(),
            brand_id: brand_id.as_deref(),
        },
        limit,
        offset,
    )
    .await
}

pub async fn get_template(
    pool: &PgPool,
    caller: &Caller,
    template_id: &str,
) -> Result<TemplateRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(template_id) {
        return Err(template_not_found());
    }
    repository::fetch_template(pool, &caller.center_id, template_id)
        .await?
        .ok_or_else(template_not_found)
}

pub async fn create_template(
    pool: &PgPool,
    caller: &Caller,
    input: TemplateInput,
) -> Result<TemplateRow, ApiError> {
    require_manager(caller)?;
    let fields = template_fields(input)?;
    let mut tx = pool.begin().await?;
    let brand = repository::lock_brand(&mut tx, &caller.center_id, &fields.brand_id)
        .await?
        .ok_or_else(brand_not_found)?;
    if brand.status == "archived" {
        return Err(brand_invalid_transition(&brand.status));
    }
    let template =
        repository::insert_template(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.template.create",
        "brand_template",
        &template.id,
        serde_json::json!({
            "brandSlug": brand.slug,
            "kind": template.kind,
            "status": template.status,
            "placeholders": template_placeholders(&template.body).len(),
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(template)
}

pub async fn update_template(
    pool: &PgPool,
    caller: &Caller,
    template_id: &str,
    input: TemplateInput,
) -> Result<TemplateRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(template_id) {
        return Err(template_not_found());
    }
    let fields = template_fields(input)?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_template(&mut tx, &caller.center_id, template_id)
        .await?
        .ok_or_else(template_not_found)?;
    if locked.status == "archived" {
        return Err(template_invalid_transition(&locked.status));
    }
    if locked.is_default && (locked.brand_id != fields.brand_id || locked.kind != fields.kind) {
        return Err(template_invalid_transition(&locked.status));
    }
    let brand = repository::lock_brand(&mut tx, &caller.center_id, &fields.brand_id)
        .await?
        .ok_or_else(brand_not_found)?;
    if brand.status == "archived" {
        return Err(brand_invalid_transition(&brand.status));
    }
    let template = repository::update_template(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        template_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.template.update",
        "brand_template",
        &template.id,
        serde_json::json!({
            "kind": template.kind,
            "status": template.status,
            "placeholders": template_placeholders(&template.body).len(),
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(template)
}

/// Template lifecycle: draft -> active ->
/// archived, archived -> draft.
pub async fn set_template_status(
    pool: &PgPool,
    caller: &Caller,
    template_id: &str,
    target: &str,
) -> Result<TemplateRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(template_id) {
        return Err(template_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_template(&mut tx, &caller.center_id, template_id)
        .await?
        .ok_or_else(template_not_found)?;
    let allowed = matches!(
        (locked.status.as_str(), target),
        ("draft", "active") | ("active", "archived") | ("archived", "draft")
    );
    if !allowed {
        return Err(template_invalid_transition(&locked.status));
    }
    let template = repository::set_template_status(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        template_id,
        target,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.template.status",
        "brand_template",
        &template.id,
        serde_json::json!({
            "kind": locked.kind,
            "from": locked.status,
            "to": target,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(template)
}

pub async fn set_default_template(
    pool: &PgPool,
    caller: &Caller,
    template_id: &str,
) -> Result<TemplateRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(template_id) {
        return Err(template_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_template(&mut tx, &caller.center_id, template_id)
        .await?
        .ok_or_else(template_not_found)?;
    if locked.status != "active" {
        return Err(template_invalid_transition(&locked.status));
    }
    let template = repository::set_default_template(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        template_id,
        &locked.brand_id,
        &locked.kind,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.template.set_default",
        "brand_template",
        &template.id,
        serde_json::json!({ "kind": locked.kind }),
    )
    .await?;
    tx.commit().await?;
    Ok(template)
}

/// Only draft or archived templates can be
/// deleted (soft delete); an active template
/// archives first.
pub async fn delete_template(
    pool: &PgPool,
    caller: &Caller,
    template_id: &str,
) -> Result<TemplateRow, ApiError> {
    require_manager(caller)?;
    if !valid_uuid(template_id) {
        return Err(template_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_template(&mut tx, &caller.center_id, template_id)
        .await?
        .ok_or_else(template_not_found)?;
    if locked.status == "active" {
        return Err(template_invalid_transition(&locked.status));
    }
    let template = repository::fetch_template(pool, &caller.center_id, template_id)
        .await?
        .ok_or_else(template_not_found)?;
    repository::soft_delete_template(&mut tx, &caller.center_id, &caller.user_id, template_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "branding.template.delete",
        "brand_template",
        template_id,
        serde_json::json!({ "kind": locked.kind, "status": locked.status }),
    )
    .await?;
    tx.commit().await?;
    Ok(template)
}

// ---------------------------------------------------------------------
// Summary and public resolve
// ---------------------------------------------------------------------

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

/// Public hostname resolve: no caller, no
/// permission. Only an active hostname behind an
/// active brand resolves; everything else
/// answers the same not-resolved error.
pub async fn resolve_brand(pool: &PgPool, hostname: &str) -> Result<ResolvedBrandRow, ApiError> {
    let hostname = clean_hostname(hostname)?;
    repository::resolve_hostname(pool, &hostname)
        .await?
        .ok_or_else(brand_not_resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_url_safe_and_bounded() {
        assert_eq!(clean_slug(" Anh-Duong-Kids ").unwrap(), "anh-duong-kids");
        assert!(clean_slug("ab").is_err());
        assert!(clean_slug("-abc").is_err());
        assert!(clean_slug("abc-").is_err());
        assert!(clean_slug("a--b").is_err());
        assert!(clean_slug("a b").is_err());
        assert_eq!(slug_from_name("Anh Duong Kids"), "anh-duong-kids");
        assert_eq!(slug_from_name("  Trung  tam  A1 "), "trung-tam-a1");
        let fallback = slug_from_name("Ánh Dương");
        assert!(clean_slug(&fallback).is_ok(), "{fallback}");
    }

    #[test]
    fn colors_and_asset_urls_are_bounded() {
        assert_eq!(clean_color("#0F766E", "primaryColor").unwrap(), "#0f766e");
        assert!(clean_color("0f766e", "primaryColor").is_err());
        assert!(clean_color("#0f76", "primaryColor").is_err());
        assert!(clean_color("#zzzzzz", "primaryColor").is_err());
        assert_eq!(
            clean_asset_url(Some("https://cdn.example.com/logo.png"), "logoUrl")
                .unwrap()
                .as_deref(),
            Some("https://cdn.example.com/logo.png")
        );
        assert_eq!(
            clean_asset_url(Some("/brand/logo.png"), "logoUrl")
                .unwrap()
                .as_deref(),
            Some("/brand/logo.png")
        );
        assert!(clean_asset_url(Some("http://cdn.example.com/logo.png"), "logoUrl").is_err());
        assert!(clean_asset_url(
            Some("https://user:pass@cdn.example.com/logo.png"),
            "logoUrl"
        )
        .is_err());
        assert_eq!(clean_asset_url(Some("  "), "logoUrl").unwrap(), None);
    }

    #[test]
    fn hostnames_are_bare_dns_names() {
        assert_eq!(
            clean_hostname(" Hoc.AnhDuong.edu.vn. ").unwrap(),
            "hoc.anhduong.edu.vn"
        );
        assert!(clean_hostname("anhduong").is_err());
        assert!(clean_hostname("https://hoc.anhduong.edu.vn").is_err());
        assert!(clean_hostname("hoc.anhduong.edu.vn:443").is_err());
        assert!(clean_hostname("*.anhduong.edu.vn").is_err());
        assert!(clean_hostname("-hoc.anhduong.edu.vn").is_err());
        assert!(clean_hostname("hoc.anhduong.123").is_err());
        let code = generate_verification_code();
        assert!(code.starts_with("lms-brand-verify="), "{code}");
        assert_eq!(code.len(), "lms-brand-verify=".len() + 32);
    }

    #[test]
    fn template_placeholders_follow_the_allowlist() {
        assert_eq!(
            template_placeholders("Hi {{ student_name }}, {{brand_name}} {{student_name}}"),
            vec!["student_name".to_string(), "brand_name".to_string()]
        );
        assert!(validate_placeholders(
            Some("Welcome to {{brand_name}}"),
            "Hello {{student_name}}, amount {{amount_vnd}} due {{due_date}}."
        )
        .is_ok());
        let unknown = validate_placeholders(None, "Hello {{nickname}}.")
            .expect_err("unknown placeholder is refused");
        assert_eq!(unknown.code, "BRAND_TEMPLATE_UNKNOWN_PLACEHOLDER");
        assert!(validate_placeholders(None, "No placeholders.").is_ok());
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
        let slug = format!("branding-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Branding Test', $1) RETURNING id::text",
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

    fn brand_input(name: &str, slug: &str) -> BrandInput {
        BrandInput {
            name: name.to_string(),
            slug: Some(slug.to_string()),
            display_name: None,
            tagline: None,
            primary_color: None,
            accent_color: None,
            logo_url: None,
            logo_text: None,
            favicon_url: None,
            contact_email: None,
            contact_phone: None,
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn brand_domain_template_lifecycle_and_resolve() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let teacher = caller(&fixture, &fixture.teacher_id, "TEACHER");
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("kids-{}", &suffix[..8]);
        let hostname = format!("hoc-{}.example.edu.vn", &suffix[..8]);

        // A teacher is outside the reader matrix.
        let denied = create_brand(&pool, &teacher, brand_input("Kids", &slug))
            .await
            .expect_err("teacher cannot create a brand");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let brand = create_brand(&pool, &manager, brand_input("Anh Duong Kids", &slug))
            .await
            .expect("create brand");
        assert_eq!(brand.status, "draft");
        assert_eq!(brand.display_name, "Anh Duong Kids");
        let duplicate = create_brand(&pool, &manager, brand_input("Kids Two", &slug))
            .await
            .expect_err("same slug twice");
        assert_eq!(duplicate.code, "BRAND_SLUG_ALREADY_EXISTS");

        // A draft brand cannot be the default and
        // its hostname cannot activate.
        let early_default = set_default_brand(&pool, &manager, &brand.id)
            .await
            .expect_err("draft brand cannot be default");
        assert_eq!(early_default.code, "BRAND_INVALID_TRANSITION");

        let domain = create_domain(
            &pool,
            &manager,
            DomainInput {
                brand_id: brand.id.clone(),
                hostname: hostname.clone(),
                kind: None,
            },
        )
        .await
        .expect("register hostname");
        assert_eq!(domain.status, "pending_verification");
        assert!(domain.verification_code.starts_with("lms-brand-verify="));
        let taken = create_domain(
            &pool,
            &manager,
            DomainInput {
                brand_id: brand.id.clone(),
                hostname: hostname.clone(),
                kind: None,
            },
        )
        .await
        .expect_err("hostname is globally unique");
        assert_eq!(taken.code, "BRAND_HOSTNAME_ALREADY_EXISTS");

        // Nothing resolves before activation.
        let unresolved = resolve_brand(&pool, &hostname)
            .await
            .expect_err("pending hostname does not resolve");
        assert_eq!(unresolved.code, "BRAND_NOT_RESOLVED");

        set_domain_status(&pool, &manager, &domain.id, "verified")
            .await
            .expect("verify hostname");
        let early_active = set_domain_status(&pool, &manager, &domain.id, "active")
            .await
            .expect_err("draft brand hostname cannot activate");
        assert_eq!(early_active.code, "BRAND_INVALID_TRANSITION");

        set_brand_status(&pool, &manager, &brand.id, "active")
            .await
            .expect("activate brand");
        let default = set_default_brand(&pool, &manager, &brand.id)
            .await
            .expect("set default brand");
        assert!(default.is_default);
        let archive_default = set_brand_status(&pool, &manager, &brand.id, "archived")
            .await
            .expect_err("default brand cannot archive");
        assert_eq!(archive_default.code, "BRAND_IS_DEFAULT");

        let active_domain = set_domain_status(&pool, &manager, &domain.id, "active")
            .await
            .expect("activate hostname");
        assert!(active_domain.activated_at.is_some());
        let primary = set_primary_domain(&pool, &manager, &domain.id)
            .await
            .expect("set primary hostname");
        assert!(primary.is_primary);

        let resolved = resolve_brand(&pool, &hostname)
            .await
            .expect("active hostname resolves");
        assert_eq!(resolved.brand_slug, slug);
        assert_eq!(resolved.display_name, "Anh Duong Kids");

        // Templates validate placeholders and keep
        // one default per brand and kind.
        let bad_template = create_template(
            &pool,
            &manager,
            TemplateInput {
                brand_id: brand.id.clone(),
                kind: "email".to_string(),
                name: "Welcome".to_string(),
                subject: Some("Welcome".to_string()),
                body: "Hello {{nickname}}".to_string(),
            },
        )
        .await
        .expect_err("unknown placeholder is refused");
        assert_eq!(bad_template.code, "BRAND_TEMPLATE_UNKNOWN_PLACEHOLDER");

        let template = create_template(
            &pool,
            &manager,
            TemplateInput {
                brand_id: brand.id.clone(),
                kind: "email".to_string(),
                name: "Welcome".to_string(),
                subject: Some("Welcome to {{brand_name}}".to_string()),
                body: "Hello {{student_name}}".to_string(),
            },
        )
        .await
        .expect("create template");
        set_template_status(&pool, &manager, &template.id, "active")
            .await
            .expect("activate template");
        let default_template = set_default_template(&pool, &manager, &template.id)
            .await
            .expect("set default template");
        assert!(default_template.is_default);

        let summary = summary(&pool, &manager).await.expect("summary");
        assert_eq!(summary.brands_active, 1);
        assert!(summary.has_default_brand);
        assert_eq!(summary.domains_active, 1);
        assert_eq!(summary.templates_active, 1);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn foreign_center_and_delete_guards() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let foreign = Caller {
            user_id: other.manager_id.clone(),
            center_id: other.center_id.clone(),
            roles: vec!["ACADEMIC_MANAGER".to_string()],
        };
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("adults-{}", &suffix[..8]);

        let brand = create_brand(&pool, &manager, brand_input("Anh Duong Adults", &slug))
            .await
            .expect("create brand");

        // Another center sees none of it.
        let foreign_brand = get_brand(&pool, &foreign, &brand.id)
            .await
            .expect_err("foreign brand reads as missing");
        assert_eq!(foreign_brand.code, "BRAND_NOT_FOUND");

        // The same slug is free in another center,
        // but the hostname is not.
        create_brand(&pool, &foreign, brand_input("Other Adults", &slug))
            .await
            .expect("slug is per-center");

        set_brand_status(&pool, &manager, &brand.id, "active")
            .await
            .expect("activate brand");
        let delete_active = delete_brand(&pool, &manager, &brand.id)
            .await
            .expect_err("active brand archives before delete");
        assert_eq!(delete_active.code, "BRAND_INVALID_TRANSITION");
        set_brand_status(&pool, &manager, &brand.id, "archived")
            .await
            .expect("archive brand");
        delete_brand(&pool, &manager, &brand.id)
            .await
            .expect("delete archived brand");
        let gone = get_brand(&pool, &manager, &brand.id)
            .await
            .expect_err("deleted brand reads as missing");
        assert_eq!(gone.code, "BRAND_NOT_FOUND");
    }
}
