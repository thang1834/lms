//! HTTP handlers for website branding settings: `GET
//! /api/v1/settings/website` (public) and `PUT
//! /api/v1/admin/settings/website` (permission `website-settings:update`,
//! seeded in migration 0003; only `SUPER_ADMIN` holds it).
//!
//! Center scoping mirrors the rest of GĐ1: the update writes the row for
//! the caller's own center scope, so a platform `SUPER_ADMIN` (no center)
//! maintains the platform-default row exactly like `POST /admin/users`
//! creates a platform account, and a center admin can never touch
//! another center's branding — there is no client-supplied center id to
//! abuse. The public read takes an optional `?centerSlug=` like login:
//! an explicit slug picks that center, no slug picks the sole center
//! while the platform runs one, and anything ambiguous or unknown falls
//! back to the platform row and then to built-in defaults instead of
//! guessing a center or revealing which slugs exist. The site therefore
//! renders with sensible branding before any row is saved; the read
//! never answers 404.

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::Json;
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::{rbac, service};

/// Social profile links shown in the footer; every value is an external
/// `https` URL or null. Unknown keys a client sends are outside this
/// allowlist and ignored, never stored.
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct SocialLinks {
    pub facebook: Option<String>,
    pub youtube: Option<String>,
    pub zalo: Option<String>,
    pub tiktok: Option<String>,
}

/// Default SEO metadata for public pages.
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct SeoMeta {
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
    pub og_image_url: Option<String>,
    pub keywords: Vec<String>,
}

/// The full branding record, as stored and as returned. Colors are
/// always normalized lowercase `#rrggbb`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Settings {
    site_title: String,
    site_tagline: Option<String>,
    logo_url: Option<String>,
    logo_dark_url: Option<String>,
    favicon_url: Option<String>,
    header_bg_color: String,
    header_text_color: String,
    footer_bg_color: String,
    footer_text_color: String,
    footer_copyright: Option<String>,
    primary_color: String,
    banner_url: Option<String>,
    contact_email: Option<String>,
    contact_phone: Option<String>,
    hotline: Option<String>,
    address: Option<String>,
    social_links: SocialLinks,
    seo_meta: SeoMeta,
}

impl Settings {
    /// Built-in branding (architecture group 12 defaults, DESIGN.md
    /// primary color) served until an admin saves a row.
    fn defaults() -> Self {
        Self {
            site_title: "LMS Center Platform".to_string(),
            site_tagline: None,
            logo_url: None,
            logo_dark_url: None,
            favicon_url: None,
            header_bg_color: "#0f172a".to_string(),
            header_text_color: "#f8fafc".to_string(),
            footer_bg_color: "#0f172a".to_string(),
            footer_text_color: "#94a3b8".to_string(),
            footer_copyright: None,
            primary_color: "#0284c7".to_string(),
            banner_url: None,
            contact_email: None,
            contact_phone: None,
            hotline: None,
            address: None,
            social_links: SocialLinks::default(),
            seo_meta: SeoMeta::default(),
        }
    }
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebsiteSettingsResponse {
    /// Slug of the center this branding was resolved for, or null for
    /// the platform default. An unknown slug also answers null, so the
    /// public read cannot be used to probe which centers exist.
    pub center_slug: Option<String>,
    pub site_title: String,
    pub site_tagline: Option<String>,
    pub logo_url: Option<String>,
    pub logo_dark_url: Option<String>,
    pub favicon_url: Option<String>,
    pub header_bg_color: String,
    pub header_text_color: String,
    pub footer_bg_color: String,
    pub footer_text_color: String,
    pub footer_copyright: Option<String>,
    pub primary_color: String,
    pub banner_url: Option<String>,
    pub contact_email: Option<String>,
    pub contact_phone: Option<String>,
    pub hotline: Option<String>,
    pub address: Option<String>,
    pub social_links: SocialLinks,
    pub seo_meta: SeoMeta,
    /// Last save time; null while built-in defaults are being served.
    pub updated_at: Option<String>,
}

fn to_response(
    center_slug: Option<String>,
    settings: Settings,
    updated_at: Option<String>,
) -> WebsiteSettingsResponse {
    WebsiteSettingsResponse {
        center_slug,
        site_title: settings.site_title,
        site_tagline: settings.site_tagline,
        logo_url: settings.logo_url,
        logo_dark_url: settings.logo_dark_url,
        favicon_url: settings.favicon_url,
        header_bg_color: settings.header_bg_color,
        header_text_color: settings.header_text_color,
        footer_bg_color: settings.footer_bg_color,
        footer_text_color: settings.footer_text_color,
        footer_copyright: settings.footer_copyright,
        primary_color: settings.primary_color,
        banner_url: settings.banner_url,
        contact_email: settings.contact_email,
        contact_phone: settings.contact_phone,
        hotline: settings.hotline,
        address: settings.address,
        social_links: settings.social_links,
        seo_meta: settings.seo_meta,
        updated_at,
    }
}

/// Deserializes a present field as `Some(value)` where an explicit JSON
/// null stays `Some(None)`. Combined with `#[serde(default)]`, an absent
/// field is `None`, so the update can tell "leave unchanged" apart from
/// "clear this field".
#[expect(
    clippy::option_option,
    reason = "tri-state PATCH field: absent vs explicit null vs value"
)]
fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize, Serialize, Default, ToSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct SocialLinksRequest {
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub facebook: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub youtube: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub zalo: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub tiktok: Option<Option<String>>,
}

#[derive(Deserialize, Serialize, Default, ToSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct SeoMetaRequest {
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub meta_title: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub meta_description: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub og_image_url: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<Vec<String>>)]
    pub keywords: Option<Option<Vec<String>>>,
}

/// Update body: every field is optional. A present field replaces the
/// stored value, an explicit null (or blank string) clears a nullable
/// field, and an absent field keeps its current value, so the admin UI
/// can save one section (colors, contact, SEO) without resending the
/// rest. Fields outside this allowlist — a center id included — are
/// ignored; the scope always comes from the caller's account.
#[derive(Deserialize, Default, ToSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdateWebsiteSettingsRequest {
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub site_title: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub site_tagline: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub logo_url: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub logo_dark_url: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub favicon_url: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub header_bg_color: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub header_text_color: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub footer_bg_color: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub footer_text_color: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub footer_copyright: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub primary_color: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub banner_url: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub contact_email: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub contact_phone: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub hotline: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub address: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<SocialLinksRequest>)]
    pub social_links: Option<Option<SocialLinksRequest>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<SeoMetaRequest>)]
    pub seo_meta: Option<Option<SeoMetaRequest>>,
}

/// Trims a nullable text field; blank means clear. Control characters
/// are rejected (validation rules: short text), except newlines in the
/// multi-line address, which are kept with `\r\n` normalized to `\n`.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "allow_newlines selects the address variant of the same cleaner"
)]
fn clean_text(
    raw: Option<&str>,
    max_chars: usize,
    allow_newlines: bool,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    if raw
        .chars()
        .any(|c| c.is_control() && !(allow_newlines && (c == '\n' || c == '\r')))
    {
        return Err(ApiError::validation(message));
    }
    let cleaned = raw.replace("\r\n", "\n").trim().to_string();
    if cleaned.is_empty() {
        return Ok(None);
    }
    if cleaned.chars().count() > max_chars {
        return Err(ApiError::validation(message));
    }
    Ok(Some(cleaned))
}

/// Accepts `#rgb` or `#rrggbb` in any case and stores lowercase
/// `#rrggbb`, matching the column CHECK and the DESIGN.md tokens.
fn normalize_hex_color(raw: &str, message: &'static str) -> Result<String, ApiError> {
    let hex = raw.trim().strip_prefix('#').unwrap_or_default();
    let valid =
        (hex.len() == 3 || hex.len() == 6) && hex.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !valid {
        return Err(ApiError::validation(message));
    }
    let lower = hex.to_ascii_lowercase();
    if lower.len() == 3 {
        let expanded: String = lower.chars().flat_map(|c| [c, c]).collect();
        Ok(format!("#{expanded}"))
    } else {
        Ok(format!("#{lower}"))
    }
}

/// Validates an `https` URL host part: no credentials, no whitespace,
/// and a dotted host (or localhost for development assets). The server
/// never fetches these URLs, so this is display safety — a stored
/// `javascript:` or credential-bearing URL must never reach the page.
fn is_valid_https_url(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_name = host.split(':').next().unwrap_or_default();
    !host.is_empty()
        && !host.contains('@')
        && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':'))
        && (host_name.contains('.') || host_name == "localhost")
        && !host_name.starts_with('.')
        && !host_name.ends_with('.')
}

/// Branding asset URLs (logo, favicon, banner, OG image) may be an
/// `https` URL or a root-relative path served by the platform itself
/// (`/uploads/logo.png`); protocol-relative and other schemes are
/// rejected. Blank clears the field.
fn normalize_asset_url(
    raw: Option<&str>,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    let Some(value) = clean_text(raw, 2048, false, message)? else {
        return Ok(None);
    };
    let valid = !value.chars().any(char::is_whitespace)
        && !value.contains('\\')
        && (is_valid_https_url(&value) || (value.starts_with('/') && !value.starts_with("//")));
    if !valid {
        return Err(ApiError::validation(message));
    }
    Ok(Some(value))
}

/// Social profile links are external, so only `https` URLs are stored.
fn normalize_external_url(
    raw: Option<&str>,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    let Some(value) = clean_text(raw, 2048, false, message)? else {
        return Ok(None);
    };
    if value.chars().any(char::is_whitespace) || !is_valid_https_url(&value) {
        return Err(ApiError::validation(message));
    }
    Ok(Some(value))
}

/// Contact email is display data, not a login identity, so a malformed
/// value is a plain validation failure; stored trimmed and lowercased.
fn normalize_contact_email(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    let message = "contactEmail must be a valid email address.";
    let Some(value) = clean_text(raw, 254, false, message)? else {
        return Ok(None);
    };
    let email = value.to_lowercase();
    let valid = email.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty()
            && domain.contains('.')
            && !domain.starts_with('.')
            && !domain.ends_with('.')
            && !email.contains(char::is_whitespace)
    });
    if !valid {
        return Err(ApiError::validation(message));
    }
    Ok(Some(email))
}

/// Display phone for contact/hotline: separators are stripped and `+84`
/// normalizes to the domestic `0` form (validation rules). Unlike a
/// login phone this also accepts landlines (`02x`, 11 digits) and
/// `1900`/`1800` hotlines (8 digits).
fn normalize_contact_phone(
    raw: Option<&str>,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    let Some(value) = clean_text(raw, 32, false, message)? else {
        return Ok(None);
    };
    let compact: String = value
        .chars()
        .filter(|c| !matches!(c, ' ' | '.' | '-' | '(' | ')'))
        .collect();
    let digits = match compact.strip_prefix("+84") {
        Some(rest) => format!("0{rest}"),
        None => compact,
    };
    let valid = digits.bytes().all(|byte| byte.is_ascii_digit())
        && ((digits.len() == 10 && digits.starts_with('0'))
            || (digits.len() == 11 && digits.starts_with("02"))
            || (digits.len() == 8 && (digits.starts_with("1900") || digits.starts_with("1800"))));
    if !valid {
        return Err(ApiError::validation(message));
    }
    Ok(Some(digits))
}

/// SEO keywords: trimmed, blanks dropped, duplicates removed keeping
/// first-seen order, capped so the stored JSON stays small.
fn normalize_keywords(raw: Option<&[String]>) -> Result<Vec<String>, ApiError> {
    let message = "seoMeta.keywords must be at most 20 keywords of 1-100 characters.";
    let mut keywords: Vec<String> = Vec::new();
    for value in raw.unwrap_or_default() {
        let Some(keyword) = clean_text(Some(value), 100, false, message)? else {
            continue;
        };
        if !keywords.contains(&keyword) {
            keywords.push(keyword);
        }
    }
    if keywords.len() > 20 {
        return Err(ApiError::validation(message));
    }
    Ok(keywords)
}

/// Applies one present field, recording its name when the value
/// actually changes so the audit row names what was edited.
fn apply_field<T: PartialEq>(
    slot: &mut T,
    value: T,
    name: &'static str,
    changed: &mut Vec<&'static str>,
) {
    if *slot != value {
        *slot = value;
        changed.push(name);
    }
}

/// Merges a validated update into the current settings and returns the
/// names of the fields that changed. Validation fails fast on the
/// first invalid field with a message naming it.
fn apply_update(
    current: &mut Settings,
    request: &UpdateWebsiteSettingsRequest,
) -> Result<Vec<&'static str>, ApiError> {
    let mut changed: Vec<&'static str> = Vec::new();

    if let Some(site_title) = &request.site_title {
        let message = "siteTitle must be 1-120 characters and contain a letter or digit.";
        let title = clean_text(site_title.as_deref(), 120, false, message)?
            .filter(|title| title.chars().any(char::is_alphanumeric))
            .ok_or_else(|| ApiError::validation(message))?;
        apply_field(&mut current.site_title, title, "siteTitle", &mut changed);
    }
    if let Some(value) = &request.site_tagline {
        let value = clean_text(
            value.as_deref(),
            200,
            false,
            "siteTagline must be at most 200 characters.",
        )?;
        apply_field(
            &mut current.site_tagline,
            value,
            "siteTagline",
            &mut changed,
        );
    }
    if let Some(value) = &request.logo_url {
        let value = normalize_asset_url(
            value.as_deref(),
            "logoUrl must be an https URL or a root-relative path.",
        )?;
        apply_field(&mut current.logo_url, value, "logoUrl", &mut changed);
    }
    if let Some(value) = &request.logo_dark_url {
        let value = normalize_asset_url(
            value.as_deref(),
            "logoDarkUrl must be an https URL or a root-relative path.",
        )?;
        apply_field(
            &mut current.logo_dark_url,
            value,
            "logoDarkUrl",
            &mut changed,
        );
    }
    if let Some(value) = &request.favicon_url {
        let value = normalize_asset_url(
            value.as_deref(),
            "faviconUrl must be an https URL or a root-relative path.",
        )?;
        apply_field(&mut current.favicon_url, value, "faviconUrl", &mut changed);
    }
    if let Some(value) = &request.header_bg_color {
        let message = "headerBgColor must be a hex color like #0f172a.";
        let value = value
            .as_deref()
            .ok_or_else(|| ApiError::validation(message))
            .and_then(|raw| normalize_hex_color(raw, message))?;
        apply_field(
            &mut current.header_bg_color,
            value,
            "headerBgColor",
            &mut changed,
        );
    }
    if let Some(value) = &request.header_text_color {
        let message = "headerTextColor must be a hex color like #f8fafc.";
        let value = value
            .as_deref()
            .ok_or_else(|| ApiError::validation(message))
            .and_then(|raw| normalize_hex_color(raw, message))?;
        apply_field(
            &mut current.header_text_color,
            value,
            "headerTextColor",
            &mut changed,
        );
    }
    if let Some(value) = &request.footer_bg_color {
        let message = "footerBgColor must be a hex color like #0f172a.";
        let value = value
            .as_deref()
            .ok_or_else(|| ApiError::validation(message))
            .and_then(|raw| normalize_hex_color(raw, message))?;
        apply_field(
            &mut current.footer_bg_color,
            value,
            "footerBgColor",
            &mut changed,
        );
    }
    if let Some(value) = &request.footer_text_color {
        let message = "footerTextColor must be a hex color like #94a3b8.";
        let value = value
            .as_deref()
            .ok_or_else(|| ApiError::validation(message))
            .and_then(|raw| normalize_hex_color(raw, message))?;
        apply_field(
            &mut current.footer_text_color,
            value,
            "footerTextColor",
            &mut changed,
        );
    }
    if let Some(value) = &request.footer_copyright {
        let value = clean_text(
            value.as_deref(),
            200,
            false,
            "footerCopyright must be at most 200 characters.",
        )?;
        apply_field(
            &mut current.footer_copyright,
            value,
            "footerCopyright",
            &mut changed,
        );
    }
    if let Some(value) = &request.primary_color {
        let message = "primaryColor must be a hex color like #0284c7.";
        let value = value
            .as_deref()
            .ok_or_else(|| ApiError::validation(message))
            .and_then(|raw| normalize_hex_color(raw, message))?;
        apply_field(
            &mut current.primary_color,
            value,
            "primaryColor",
            &mut changed,
        );
    }
    if let Some(value) = &request.banner_url {
        let value = normalize_asset_url(
            value.as_deref(),
            "bannerUrl must be an https URL or a root-relative path.",
        )?;
        apply_field(&mut current.banner_url, value, "bannerUrl", &mut changed);
    }
    if let Some(value) = &request.contact_email {
        let value = normalize_contact_email(value.as_deref())?;
        apply_field(
            &mut current.contact_email,
            value,
            "contactEmail",
            &mut changed,
        );
    }
    if let Some(value) = &request.contact_phone {
        let value = normalize_contact_phone(
            value.as_deref(),
            "contactPhone must be a valid Vietnamese phone number.",
        )?;
        apply_field(
            &mut current.contact_phone,
            value,
            "contactPhone",
            &mut changed,
        );
    }
    if let Some(value) = &request.hotline {
        let value = normalize_contact_phone(
            value.as_deref(),
            "hotline must be a valid Vietnamese phone number.",
        )?;
        apply_field(&mut current.hotline, value, "hotline", &mut changed);
    }
    if let Some(value) = &request.address {
        let value = clean_text(
            value.as_deref(),
            500,
            true,
            "address must be at most 500 characters.",
        )?;
        apply_field(&mut current.address, value, "address", &mut changed);
    }
    if let Some(social_links) = &request.social_links {
        let mut links = current.social_links.clone();
        match social_links {
            // Explicit null clears every social link.
            None => links = SocialLinks::default(),
            Some(request) => {
                if let Some(value) = &request.facebook {
                    links.facebook = normalize_external_url(
                        value.as_deref(),
                        "socialLinks.facebook must be an https URL.",
                    )?;
                }
                if let Some(value) = &request.youtube {
                    links.youtube = normalize_external_url(
                        value.as_deref(),
                        "socialLinks.youtube must be an https URL.",
                    )?;
                }
                if let Some(value) = &request.zalo {
                    links.zalo = normalize_external_url(
                        value.as_deref(),
                        "socialLinks.zalo must be an https URL.",
                    )?;
                }
                if let Some(value) = &request.tiktok {
                    links.tiktok = normalize_external_url(
                        value.as_deref(),
                        "socialLinks.tiktok must be an https URL.",
                    )?;
                }
            }
        }
        apply_field(
            &mut current.social_links,
            links,
            "socialLinks",
            &mut changed,
        );
    }
    if let Some(seo_meta) = &request.seo_meta {
        let mut meta = current.seo_meta.clone();
        match seo_meta {
            None => meta = SeoMeta::default(),
            Some(request) => {
                if let Some(value) = &request.meta_title {
                    meta.meta_title = clean_text(
                        value.as_deref(),
                        200,
                        false,
                        "seoMeta.metaTitle must be at most 200 characters.",
                    )?;
                }
                if let Some(value) = &request.meta_description {
                    meta.meta_description = clean_text(
                        value.as_deref(),
                        500,
                        false,
                        "seoMeta.metaDescription must be at most 500 characters.",
                    )?;
                }
                if let Some(value) = &request.og_image_url {
                    meta.og_image_url = normalize_asset_url(
                        value.as_deref(),
                        "seoMeta.ogImageUrl must be an https URL or a root-relative path.",
                    )?;
                }
                if let Some(value) = &request.keywords {
                    meta.keywords = normalize_keywords(value.as_deref())?;
                }
            }
        }
        apply_field(&mut current.seo_meta, meta, "seoMeta", &mut changed);
    }

    Ok(changed)
}

const SETTINGS_SELECT: &str = "SELECT id::text, site_title, site_tagline, \
    logo_url, logo_dark_url, favicon_url, header_bg_color, \
    header_text_color, footer_bg_color, footer_text_color, \
    footer_copyright, primary_color, banner_url, contact_email, \
    contact_phone, hotline, address, social_links::text, \
    seo_meta::text, updated_at::text FROM website_settings";

/// One stored row: id, settings, `updated_at`. `center_id` of `None`
/// selects the platform-default row.
async fn load_settings<'e, E>(
    executor: E,
    center_id: Option<&str>,
) -> Result<Option<(String, Settings, String)>, ApiError>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SETTINGS_SELECT} WHERE center_id IS NOT DISTINCT FROM $1::uuid"
    )))
    .bind(center_id)
    .fetch_optional(executor)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    // Stored JSON is written only by this handler in the fixed shape;
    // a parse failure means manual database edits, so fall back to
    // empty objects instead of failing the public page render.
    let social_links: SocialLinks =
        serde_json::from_str(&row.try_get::<String, _>("social_links")?).unwrap_or_default();
    let seo_meta: SeoMeta =
        serde_json::from_str(&row.try_get::<String, _>("seo_meta")?).unwrap_or_default();
    let settings = Settings {
        site_title: row.try_get("site_title")?,
        site_tagline: row.try_get("site_tagline")?,
        logo_url: row.try_get("logo_url")?,
        logo_dark_url: row.try_get("logo_dark_url")?,
        favicon_url: row.try_get("favicon_url")?,
        header_bg_color: row.try_get("header_bg_color")?,
        header_text_color: row.try_get("header_text_color")?,
        footer_bg_color: row.try_get("footer_bg_color")?,
        footer_text_color: row.try_get("footer_text_color")?,
        footer_copyright: row.try_get("footer_copyright")?,
        primary_color: row.try_get("primary_color")?,
        banner_url: row.try_get("banner_url")?,
        contact_email: row.try_get("contact_email")?,
        contact_phone: row.try_get("contact_phone")?,
        hotline: row.try_get("hotline")?,
        address: row.try_get("address")?,
        social_links,
        seo_meta,
    };
    Ok(Some((
        row.try_get("id")?,
        settings,
        row.try_get("updated_at")?,
    )))
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct WebsiteSettingsQuery {
    pub center_slug: Option<String>,
}

/// `GET /api/v1/settings/website` — public branding for the web client.
/// Resolution: the `?centerSlug=` center, else the sole center while
/// only one exists; that center's row, else the platform row, else
/// built-in defaults. Unknown slugs and multi-center ambiguity without
/// a slug take the same fallback, so the response never reveals which
/// centers exist and never guesses one center's branding for another.
#[utoipa::path(
    get,
    path = "/api/v1/settings/website",
    tag = "settings",
    description = "Public website branding for a center slug, with platform and built-in fallbacks; never answers 404.",
    params(WebsiteSettingsQuery),
    responses((status = 200, description = "Success envelope", body = Envelope<WebsiteSettingsResponse>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_website_settings(
    State(state): State<AppState>,
    Query(query): Query<WebsiteSettingsQuery>,
) -> Result<Json<Envelope<WebsiteSettingsResponse>>, ApiError> {
    let center_slug = service::normalize_center_slug(query.center_slug.as_deref());
    let center: Option<(String, String)> = if center_slug.is_empty() {
        let centers = sqlx::query_as::<_, (String, String)>(
            "SELECT id::text, slug FROM centers ORDER BY created_at, id LIMIT 2",
        )
        .fetch_all(&state.pool)
        .await?;
        // Exactly one center: unambiguous. Zero or several: platform.
        if centers.len() == 1 {
            centers.into_iter().next()
        } else {
            None
        }
    } else {
        sqlx::query_as::<_, (String, String)>("SELECT id::text, slug FROM centers WHERE slug = $1")
            .bind(&center_slug)
            .fetch_optional(&state.pool)
            .await?
    };

    if let Some((center_id, slug)) = &center {
        if let Some((_, settings, updated_at)) = load_settings(&state.pool, Some(center_id)).await?
        {
            return Ok(Envelope::ok(to_response(
                Some(slug.clone()),
                settings,
                Some(updated_at),
            )));
        }
    }
    let resolved_slug = center.map(|(_, slug)| slug);
    if let Some((_, settings, updated_at)) = load_settings(&state.pool, None).await? {
        return Ok(Envelope::ok(to_response(
            resolved_slug,
            settings,
            Some(updated_at),
        )));
    }
    Ok(Envelope::ok(to_response(
        resolved_slug,
        Settings::defaults(),
        None,
    )))
}

/// `PUT /api/v1/admin/settings/website` — saves branding for the
/// caller's center scope (platform row for a platform `SUPER_ADMIN`),
/// creating the row on first save. The audit row
/// (`admin.website_settings_updated`, changed field names only) is
/// written in the same transaction; a save that changes nothing on an
/// existing row writes neither the row nor an audit entry.
#[utoipa::path(
    put,
    path = "/api/v1/admin/settings/website",
    tag = "settings",
    description = "Save website branding for the caller center scope; absent fields stay unchanged, explicit null clears. Requires permission website-settings:update.",
    request_body = UpdateWebsiteSettingsRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<WebsiteSettingsResponse>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_website_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpdateWebsiteSettingsRequest>,
) -> Result<Json<Envelope<WebsiteSettingsResponse>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "website-settings:update").await?;
    let center_id = caller.center_id().map(str::to_string);
    let center_slug: Option<String> = match &center_id {
        Some(center_id) => {
            sqlx::query_scalar("SELECT slug FROM centers WHERE id = $1::uuid")
                .bind(center_id)
                .fetch_optional(&state.pool)
                .await?
        }
        None => None,
    };

    let mut tx = state.pool.begin().await?;
    // Serialize concurrent first saves for this scope so the
    // select-then-insert below cannot race the unique indexes.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(center_id.as_deref().unwrap_or("platform"))
        .execute(&mut *tx)
        .await?;
    let existing = load_settings(&mut *tx, center_id.as_deref()).await?;
    let (existing_id, mut settings, existing_updated_at) = match existing {
        Some((id, settings, updated_at)) => (Some(id), settings, Some(updated_at)),
        None => (None, Settings::defaults(), None),
    };
    let changed = apply_update(&mut settings, &request)?;

    if existing_id.is_some() && changed.is_empty() {
        return Ok(Envelope::ok(to_response(
            center_slug,
            settings,
            existing_updated_at,
        )));
    }

    let social_links =
        serde_json::to_string(&settings.social_links).map_err(|_| ApiError::internal())?;
    let seo_meta = serde_json::to_string(&settings.seo_meta).map_err(|_| ApiError::internal())?;
    let (settings_id, updated_at) = match &existing_id {
        Some(id) => {
            let updated_at = sqlx::query_scalar::<_, String>(
                "UPDATE website_settings SET site_title = $2, \
                     site_tagline = $3, logo_url = $4, logo_dark_url = $5, \
                     favicon_url = $6, header_bg_color = $7, \
                     header_text_color = $8, footer_bg_color = $9, \
                     footer_text_color = $10, footer_copyright = $11, \
                     primary_color = $12, banner_url = $13, \
                     contact_email = $14, contact_phone = $15, \
                     hotline = $16, address = $17, \
                     social_links = $18::jsonb, seo_meta = $19::jsonb, \
                     updated_by = $20::uuid, updated_at = now() \
                 WHERE id = $1::uuid RETURNING updated_at::text",
            )
            .bind(id)
            .bind(&settings.site_title)
            .bind(&settings.site_tagline)
            .bind(&settings.logo_url)
            .bind(&settings.logo_dark_url)
            .bind(&settings.favicon_url)
            .bind(&settings.header_bg_color)
            .bind(&settings.header_text_color)
            .bind(&settings.footer_bg_color)
            .bind(&settings.footer_text_color)
            .bind(&settings.footer_copyright)
            .bind(&settings.primary_color)
            .bind(&settings.banner_url)
            .bind(&settings.contact_email)
            .bind(&settings.contact_phone)
            .bind(&settings.hotline)
            .bind(&settings.address)
            .bind(&social_links)
            .bind(&seo_meta)
            .bind(caller.user_id())
            .fetch_one(&mut *tx)
            .await?;
            (id.clone(), updated_at)
        }
        None => {
            sqlx::query_as::<_, (String, String)>(
                "INSERT INTO website_settings (center_id, site_title, \
                     site_tagline, logo_url, logo_dark_url, favicon_url, \
                     header_bg_color, header_text_color, footer_bg_color, \
                     footer_text_color, footer_copyright, primary_color, \
                     banner_url, contact_email, contact_phone, hotline, \
                     address, social_links, seo_meta, created_by, updated_by) \
                 VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, $9, $10, \
                     $11, $12, $13, $14, $15, $16, $17, $18::jsonb, \
                     $19::jsonb, $20::uuid, $20::uuid) \
                 RETURNING id::text, updated_at::text",
            )
            .bind(center_id.as_deref())
            .bind(&settings.site_title)
            .bind(&settings.site_tagline)
            .bind(&settings.logo_url)
            .bind(&settings.logo_dark_url)
            .bind(&settings.favicon_url)
            .bind(&settings.header_bg_color)
            .bind(&settings.header_text_color)
            .bind(&settings.footer_bg_color)
            .bind(&settings.footer_text_color)
            .bind(&settings.footer_copyright)
            .bind(&settings.primary_color)
            .bind(&settings.banner_url)
            .bind(&settings.contact_email)
            .bind(&settings.contact_phone)
            .bind(&settings.hotline)
            .bind(&settings.address)
            .bind(&social_links)
            .bind(&seo_meta)
            .bind(caller.user_id())
            .fetch_one(&mut *tx)
            .await?
        }
    };

    let metadata = serde_json::json!({ "changedFields": changed }).to_string();
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, 'admin.website_settings_updated', \
                 'website_settings', $3, $4::jsonb)",
    )
    .bind(center_id.as_deref())
    .bind(caller.user_id())
    .bind(&settings_id)
    .bind(&metadata)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(Envelope::ok(to_response(
        center_slug,
        settings,
        Some(updated_at),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(value: serde_json::Value) -> UpdateWebsiteSettingsRequest {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn defaults_match_architecture_and_design_tokens() {
        let defaults = Settings::defaults();
        assert_eq!(defaults.site_title, "LMS Center Platform");
        assert_eq!(defaults.header_bg_color, "#0f172a");
        assert_eq!(defaults.header_text_color, "#f8fafc");
        assert_eq!(defaults.footer_bg_color, "#0f172a");
        assert_eq!(defaults.footer_text_color, "#94a3b8");
        assert_eq!(defaults.primary_color, "#0284c7");
        assert!(defaults.logo_url.is_none());
        let value = serde_json::to_value(to_response(None, defaults, None)).unwrap();
        assert!(value["centerSlug"].is_null());
        assert!(value["updatedAt"].is_null());
        assert!(value["socialLinks"]["facebook"].is_null());
        assert_eq!(value["seoMeta"]["keywords"], serde_json::json!([]));
    }

    #[test]
    fn hex_colors_normalize_and_reject_other_shapes() {
        assert_eq!(normalize_hex_color(" #0F172A ", "m").unwrap(), "#0f172a");
        assert_eq!(normalize_hex_color("#abc", "m").unwrap(), "#aabbcc");
        for invalid in ["0f172a", "#0f17", "#0f172aa", "#gggggg", "red", ""] {
            assert!(normalize_hex_color(invalid, "m").is_err(), "{invalid}");
        }
    }

    #[test]
    fn asset_urls_allow_https_and_root_relative_only() {
        for valid in [
            "https://cdn.example.com/logo.png",
            "https://example.com:8443/logo.png?v=2",
            "/uploads/logo.png",
        ] {
            assert_eq!(
                normalize_asset_url(Some(valid), "m").unwrap().as_deref(),
                Some(valid)
            );
        }
        for invalid in [
            "http://example.com/logo.png",
            "//evil.example.com/logo.png",
            "javascript:alert(1)",
            "data:image/png;base64,AAAA",
            "https://user:pass@example.com/logo.png",
            "https://nodot/logo.png",
            "logo.png",
            "https://example.com/a b.png",
        ] {
            assert!(
                normalize_asset_url(Some(invalid), "m").is_err(),
                "{invalid}"
            );
        }
        assert_eq!(normalize_asset_url(Some("  "), "m").unwrap(), None);
        assert_eq!(normalize_asset_url(None, "m").unwrap(), None);
    }

    #[test]
    fn social_links_require_https() {
        assert!(normalize_external_url(Some("https://facebook.com/center"), "m").is_ok());
        assert!(normalize_external_url(Some("/facebook"), "m").is_err());
        assert!(normalize_external_url(Some("http://facebook.com/center"), "m").is_err());
    }

    #[test]
    fn contact_phones_normalize_vietnamese_forms() {
        assert_eq!(
            normalize_contact_phone(Some("+84 901 234 567"), "m")
                .unwrap()
                .as_deref(),
            Some("0901234567")
        );
        assert_eq!(
            normalize_contact_phone(Some("024.3826.0000"), "m")
                .unwrap()
                .as_deref(),
            Some("02438260000")
        );
        assert_eq!(
            normalize_contact_phone(Some("1900 1234"), "m")
                .unwrap()
                .as_deref(),
            Some("19001234")
        );
        for invalid in ["12345", "+1 555 0100", "0901-abc-567", "12345678"] {
            assert!(
                normalize_contact_phone(Some(invalid), "m").is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn absent_fields_keep_values_and_null_clears_them() {
        let mut settings = Settings::defaults();
        settings.logo_url = Some("/uploads/logo.png".to_string());
        settings.site_tagline = Some("Learn by doing".to_string());

        // Absent logoUrl/tagline survive a colors-only save (TC-ADMIN-WEB-01
        // shape: header color + logo in one call).
        let changed = apply_update(
            &mut settings,
            &request(serde_json::json!({ "headerBgColor": "#123456" })),
        )
        .unwrap();
        assert_eq!(changed, vec!["headerBgColor"]);
        assert_eq!(settings.logo_url.as_deref(), Some("/uploads/logo.png"));
        assert_eq!(settings.site_tagline.as_deref(), Some("Learn by doing"));

        // Explicit null clears; blank string clears too.
        let changed = apply_update(
            &mut settings,
            &request(serde_json::json!({ "logoUrl": null, "siteTagline": "  " })),
        )
        .unwrap();
        assert_eq!(changed, vec!["siteTagline", "logoUrl"]);
        assert!(settings.logo_url.is_none());
        assert!(settings.site_tagline.is_none());

        // Re-saving the same value is not a change.
        let changed = apply_update(
            &mut settings,
            &request(serde_json::json!({ "headerBgColor": "#123456" })),
        )
        .unwrap();
        assert_eq!(changed, Vec::<&str>::new());
    }

    #[test]
    fn required_fields_cannot_be_cleared() {
        let mut settings = Settings::defaults();
        for body in [
            serde_json::json!({ "siteTitle": null }),
            serde_json::json!({ "siteTitle": "   " }),
            serde_json::json!({ "primaryColor": null }),
            serde_json::json!({ "primaryColor": "blue" }),
        ] {
            assert!(apply_update(&mut settings, &request(body)).is_err());
        }
        assert_eq!(settings, Settings::defaults());
    }

    #[test]
    fn update_ignores_fields_outside_the_allowlist() {
        // A client-supplied center id or id must never reach the handler:
        // scope comes from the caller's account only.
        let mut settings = Settings::defaults();
        let changed = apply_update(
            &mut settings,
            &request(serde_json::json!({
                "centerId": "11111111-1111-4111-8111-111111111111",
                "id": "22222222-2222-4222-8222-222222222222",
                "siteTitle": "Anh Duong Center",
            })),
        )
        .unwrap();
        assert_eq!(changed, vec!["siteTitle"]);
        assert_eq!(settings.site_title, "Anh Duong Center");
    }

    #[test]
    fn social_and_seo_merge_per_key_and_clear_as_a_whole() {
        let mut settings = Settings::defaults();
        apply_update(
            &mut settings,
            &request(serde_json::json!({
                "socialLinks": { "facebook": "https://facebook.com/center", "myspace": "https://myspace.com/x" },
                "seoMeta": { "metaTitle": "Center", "keywords": [" tieng anh ", "tieng anh", "", "ielts"] },
            })),
        )
        .unwrap();
        assert_eq!(
            settings.social_links.facebook.as_deref(),
            Some("https://facebook.com/center")
        );
        assert_eq!(settings.seo_meta.keywords, vec!["tieng anh", "ielts"]);

        // A later partial save keeps the other keys.
        apply_update(
            &mut settings,
            &request(serde_json::json!({
                "socialLinks": { "zalo": "https://zalo.me/0901234567" },
            })),
        )
        .unwrap();
        assert!(settings.social_links.facebook.is_some());
        assert!(settings.social_links.zalo.is_some());

        let changed = apply_update(
            &mut settings,
            &request(serde_json::json!({ "socialLinks": null, "seoMeta": null })),
        )
        .unwrap();
        assert_eq!(changed, vec!["socialLinks", "seoMeta"]);
        assert_eq!(settings.social_links, SocialLinks::default());
        assert_eq!(settings.seo_meta, SeoMeta::default());
    }

    #[test]
    fn invalid_nested_values_are_rejected() {
        let mut settings = Settings::defaults();
        for body in [
            serde_json::json!({ "socialLinks": { "facebook": "http://facebook.com/x" } }),
            serde_json::json!({ "seoMeta": { "ogImageUrl": "//evil.example.com/x.png" } }),
            serde_json::json!({ "contactEmail": "not-an-email" }),
            serde_json::json!({ "hotline": "123" }),
        ] {
            assert!(apply_update(&mut settings, &request(body)).is_err());
        }
        let too_many: Vec<String> = (0..21).map(|i| format!("keyword{i}")).collect();
        assert!(apply_update(
            &mut settings,
            &request(serde_json::json!({ "seoMeta": { "keywords": too_many } })),
        )
        .is_err());
    }
}
