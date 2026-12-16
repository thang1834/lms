//! Website branding settings module (API specification, section 2.14,
//! FR-WEB-01): the public read the web client renders from, and the
//! `SUPER_ADMIN` update behind the `website-settings:update` permission.
//! One settings row per center plus one platform-level row
//! (`center_id IS NULL`) as the default branding.
pub mod handler;
