//! HTTP handlers for device activation and minimum app
//! version enforcement (phase 9, feature 101, issue #173).
//!
//! Every desktop/mobile install registers itself against the
//! signed-in account with a stable client-generated device id
//! (stored only as its SHA-256 hash), its platform, session
//! device category, display name and app version. Registering
//! again is a heartbeat: name/version/last-seen refresh, the
//! row is never duplicated. The account owner lists their
//! devices and revokes an unknown one; revoking also revokes
//! the live session of that device category (mobile 1,
//! tablet 1, pc 1), which is how the unknown device is
//! actually kicked out, and a revoked device that tries to
//! register again answers `DEVICE_REVOKED` instead of
//! silently reactivating — the owner or an admin reactivates
//! it explicitly. `SUPER_ADMIN` additionally lists every
//! device of the center and revokes/reactivates anyone's
//! (`devices:manage`).
//!
//! Minimum app version is a per-center, per-platform policy
//! `SUPER_ADMIN` configures (`app-versions:manage`). Safe
//! defaults: no policy row, or a policy without a minimum
//! version, never blocks anyone, so shipping this slice
//! cannot lock out existing users. A client below the
//! minimum sees `updateRequired` in the registration and
//! version-check answers; when the policy is forced
//! (security patch) those calls answer `426
//! APP_VERSION_TOO_OLD` with the policy in error details so
//! the app can block and link to the update. Registration
//! still records the device before refusing, so admins can
//! see the outdated install. Web is not a registrable
//! platform and web login is untouched: registration is a
//! separate authenticated call native apps make after
//! sign-in.
//!
//! Cross-center or other-account devices answer the same
//! `DEVICE_NOT_FOUND` as missing ones (ADR-0011), and
//! `PLATFORM_ADMIN` receives none of these permissions.

use std::cmp::Ordering;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::teacher::handler::{audit_tx, caller_roles, has_role, require_center};

/// Every tenant role registers and manages its own devices.
const OWN_ROLES: [&str; 8] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "EXAMINER",
    "STUDENT",
    "PARENT",
];
/// Center-wide device and version-policy management stays
/// with the center owner role (issue roles).
const MANAGE_ROLES: [&str; 1] = ["SUPER_ADMIN"];
/// Registrable native platforms. Web is deliberately absent:
/// browsers always run the current build and web login must
/// not depend on device registration.
const PLATFORMS: [&str; 5] = ["windows", "macos", "linux", "android", "ios"];
/// Session device categories (mobile 1, tablet 1, pc 1).
const DEVICE_TYPES: [&str; 3] = ["mobile", "tablet", "pc"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One registered device of an account. The raw client
/// device id and its hash are never exposed.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UserDevice {
    pub id: String,
    pub user_id: String,
    pub user_name: String,
    pub user_email: String,
    /// `windows`, `macos`, `linux`, `android` or `ios`.
    pub platform: String,
    /// Session category: `mobile`, `tablet` or `pc`.
    pub device_type: String,
    pub name: String,
    pub app_version: String,
    pub os_version: Option<String>,
    /// `active` or `revoked`.
    pub status: String,
    pub first_seen_at: String,
    pub last_seen_at: String,
    pub revoked_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Register (or heartbeat) the calling install. `deviceId`
/// is a stable id the app generates once per install and
/// keeps in its own storage; only its SHA-256 hash is kept
/// server-side.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegisterDeviceRequest {
    pub device_id: String,
    pub platform: String,
    pub device_type: String,
    pub name: String,
    pub app_version: String,
    pub os_version: Option<String>,
}

/// The minimum-version policy of one platform. A missing
/// policy row is answered as all-null with `forceUpdate`
/// false: no enforcement until an admin opts in.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AppVersionPolicy {
    pub platform: String,
    pub minimum_version: Option<String>,
    pub latest_version: Option<String>,
    pub force_update: bool,
    pub update_url: Option<String>,
    pub message: Option<String>,
    pub updated_at: Option<String>,
}

/// Upsert one platform policy; null fields clear the stored
/// value, so clearing `minimumVersion` lifts enforcement.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppVersionPolicyRequest {
    pub minimum_version: Option<String>,
    pub latest_version: Option<String>,
    pub force_update: Option<bool>,
    pub update_url: Option<String>,
    pub message: Option<String>,
}

/// How one client version stands against the policy.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct VersionEvaluation {
    pub platform: String,
    pub app_version: String,
    pub minimum_version: Option<String>,
    pub latest_version: Option<String>,
    /// Below the minimum: the app must prompt (or, when
    /// forced, block) until it updates.
    pub update_required: bool,
    /// A newer version exists but the minimum is met.
    pub update_available: bool,
    pub force_update: bool,
    pub update_url: Option<String>,
    pub message: Option<String>,
}

/// Registration result: the device plus how its version
/// stands, so one call drives the update prompt.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRegistration {
    pub device: UserDevice,
    pub version: VersionEvaluation,
}

/// Ask how one client version stands without registering.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VersionCheckRequest {
    pub platform: String,
    pub app_version: String,
}

/// Filters of the center-wide admin device list.
#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct AdminDevicesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub user_id: Option<String>,
    pub status: Option<String>,
    pub platform: Option<String>,
}

/// Pagination of the own-device list.
#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct DevicesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

// ---------------------------------------------------------------------
// Validation and version rules
// ---------------------------------------------------------------------

fn device_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "DEVICE_NOT_FOUND",
        "Device not found.",
    )
}

fn device_revoked() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "DEVICE_REVOKED",
        "This device was revoked for the account.",
    )
}

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

/// Parses a dotted numeric version (`1`, `1.2`, `1.2.3`,
/// `1.2.3.4`) into comparable parts. Anything else (a
/// pre-release suffix, empty parts, oversized numbers) is
/// refused so comparisons stay total and predictable.
fn parse_version(raw: &str) -> Option<Vec<u64>> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 32 {
        return None;
    }
    let parts: Vec<&str> = raw.split('.').collect();
    if parts.len() > 4 {
        return None;
    }
    let mut parsed = Vec::with_capacity(parts.len());
    for part in parts {
        if part.is_empty() || part.len() > 6 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        parsed.push(part.parse::<u64>().ok()?);
    }
    Some(parsed)
}

/// Compares two parsed versions, padding the shorter with
/// zeros (`1.2` equals `1.2.0`).
fn compare_versions(left: &[u64], right: &[u64]) -> Ordering {
    for index in 0..left.len().max(right.len()) {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        match a.cmp(&b) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    Ordering::Equal
}

fn valid_platform(raw: &str) -> Option<&'static str> {
    PLATFORMS.iter().copied().find(|platform| *platform == raw)
}

fn valid_device_type(raw: &str) -> Option<&'static str> {
    DEVICE_TYPES.iter().copied().find(|kind| *kind == raw)
}

/// The client device id is an opaque install identifier:
/// bounded length, no whitespace or control characters.
fn valid_device_id(raw: &str) -> bool {
    (8..=200).contains(&raw.len())
        && raw
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b'"' && byte != b'\\')
}

fn device_key_hash(device_id: &str) -> String {
    let digest = Sha256::digest(device_id.as_bytes());
    digest
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// Trims an optional text field: absent/blank becomes
/// `Ok(None)`, an overlong value is `Err(())` for the
/// caller to map to its field-specific validation error.
fn trimmed_text(raw: Option<&str>, max_chars: usize) -> Result<Option<String>, ()> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) if value.chars().count() <= max_chars => Ok(Some(value.to_string())),
        Some(_) => Err(()),
    }
}

/// Evaluates one client version against a policy. No policy
/// or no minimum never requires an update (safe default).
fn evaluate(policy: &AppVersionPolicy, app_version: &str) -> VersionEvaluation {
    let current = parse_version(app_version).unwrap_or_default();
    let below = |bound: &Option<String>| {
        bound
            .as_deref()
            .and_then(parse_version)
            .is_some_and(|bound| compare_versions(&current, &bound) == Ordering::Less)
    };
    let update_required = below(&policy.minimum_version);
    VersionEvaluation {
        platform: policy.platform.clone(),
        app_version: app_version.to_string(),
        minimum_version: policy.minimum_version.clone(),
        latest_version: policy.latest_version.clone(),
        update_required,
        update_available: !update_required && below(&policy.latest_version),
        force_update: policy.force_update && update_required,
        update_url: policy.update_url.clone(),
        message: policy.message.clone(),
    }
}

/// The forced-update refusal: `426 APP_VERSION_TOO_OLD`
/// (error-code catalogue section 2) with the policy in
/// details so the app can block and link to the update.
fn app_version_too_old(evaluation: &VersionEvaluation, device_id: Option<&str>) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UPGRADE_REQUIRED,
        "APP_VERSION_TOO_OLD",
        "This app version is too old; update to continue.",
    );
    error.details = Some(serde_json::json!({
        "platform": evaluation.platform,
        "appVersion": evaluation.app_version,
        "minimumVersion": evaluation.minimum_version,
        "latestVersion": evaluation.latest_version,
        "forceUpdate": true,
        "updateUrl": evaluation.update_url,
        "message": evaluation.message,
        "deviceId": device_id,
    }));
    error
}

// ---------------------------------------------------------------------
// Shared loading
// ---------------------------------------------------------------------

const DEVICE_COLUMNS: &str = "d.id::text AS id, d.user_id::text AS user_id, \
     u.full_name AS user_name, u.email AS user_email, \
     d.platform, d.device_type, d.name, d.app_version, d.os_version, \
     d.status, d.first_seen_at::text AS first_seen_at, \
     d.last_seen_at::text AS last_seen_at, \
     d.revoked_at::text AS revoked_at, \
     d.created_at::text AS created_at, d.updated_at::text AS updated_at";

fn device_from_row(row: &sqlx::postgres::PgRow) -> Result<UserDevice, ApiError> {
    Ok(UserDevice {
        id: row.try_get("id")?,
        user_id: row.try_get("user_id")?,
        user_name: row.try_get("user_name")?,
        user_email: row.try_get("user_email")?,
        platform: row.try_get("platform")?,
        device_type: row.try_get("device_type")?,
        name: row.try_get("name")?,
        app_version: row.try_get("app_version")?,
        os_version: row.try_get("os_version")?,
        status: row.try_get("status")?,
        first_seen_at: row.try_get("first_seen_at")?,
        last_seen_at: row.try_get("last_seen_at")?,
        revoked_at: row.try_get("revoked_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_device(
    state: &AppState,
    center_id: &str,
    device_id: &str,
) -> Result<UserDevice, ApiError> {
    if uuid::Uuid::parse_str(device_id).is_err() {
        return Err(device_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {DEVICE_COLUMNS} \
         FROM user_devices d JOIN users u ON u.id = d.user_id \
         WHERE d.id = $1::uuid AND d.center_id = $2::uuid \
           AND d.deleted_at IS NULL"
    )))
    .bind(device_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => device_from_row(&row),
        None => Err(device_not_found()),
    }
}

fn empty_policy(platform: &str) -> AppVersionPolicy {
    AppVersionPolicy {
        platform: platform.to_string(),
        minimum_version: None,
        latest_version: None,
        force_update: false,
        update_url: None,
        message: None,
        updated_at: None,
    }
}

async fn load_policy(
    state: &AppState,
    center_id: &str,
    platform: &str,
) -> Result<AppVersionPolicy, ApiError> {
    let row = sqlx::query(
        "SELECT platform, minimum_version, latest_version, force_update, \
                update_url, message, updated_at::text AS updated_at \
         FROM app_version_policies \
         WHERE center_id = $1::uuid AND platform = $2 \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(platform)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => Ok(AppVersionPolicy {
            platform: row.try_get("platform")?,
            minimum_version: row.try_get("minimum_version")?,
            latest_version: row.try_get("latest_version")?,
            force_update: row.try_get("force_update")?,
            update_url: row.try_get("update_url")?,
            message: row.try_get("message")?,
            updated_at: row.try_get("updated_at")?,
        }),
        None => Ok(empty_policy(platform)),
    }
}

/// Requires the given permission, a center scope and one of
/// the matrix roles; the permission alone is not enough, the
/// same precedence as the other slices.
async fn require_devices(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<(Authorized, String, Vec<String>), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_role(&roles, allowed_roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id, roles))
}

// ---------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------

#[utoipa::path(
    post,
    path = "/api/v1/devices/register",
    tag = "devices",
    description = "Register (or heartbeat) the calling desktop/mobile install against the signed-in account: stable client deviceId (stored only as SHA-256 hash), platform (windows/macos/linux/android/ios), deviceType (mobile/tablet/pc), name, appVersion and optional osVersion. Re-registering refreshes name/version/last-seen without duplicating. A revoked device answers 403 DEVICE_REVOKED instead of reactivating. The answer carries the version evaluation; below a forced minimum version the device is still recorded, then the call answers 426 APP_VERSION_TOO_OLD with the policy in error details. No policy or no minimum never blocks. Requires permission devices:register (every tenant role, own account).",
    request_body = RegisterDeviceRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Registered device and version evaluation", body = Envelope<DeviceRegistration>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn register_device(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RegisterDeviceRequest>,
) -> Result<Json<Envelope<DeviceRegistration>>, ApiError> {
    let (caller, center_id, _roles) =
        require_devices(&state, &headers, "devices:register", &OWN_ROLES).await?;
    let platform = valid_platform(request.platform.trim()).ok_or_else(|| {
        ApiError::validation("platform must be windows, macos, linux, android or ios.")
    })?;
    let device_type = valid_device_type(request.device_type.trim())
        .ok_or_else(|| ApiError::validation("deviceType must be mobile, tablet or pc."))?;
    if !valid_device_id(request.device_id.trim()) {
        return Err(ApiError::validation(
            "deviceId must be 8-200 printable characters without spaces.",
        ));
    }
    let Ok(Some(name)) = trimmed_text(Some(&request.name), 120) else {
        return Err(ApiError::validation("name must be 1-120 characters."));
    };
    let app_version = request.app_version.trim().to_string();
    if parse_version(&app_version).is_none() {
        return Err(ApiError::validation(
            "appVersion must be a dotted numeric version like 1.2.3.",
        ));
    }
    let os_version = trimmed_text(request.os_version.as_deref(), 120)
        .map_err(|()| ApiError::validation("osVersion must be at most 120 characters."))?;
    let key_hash = device_key_hash(request.device_id.trim());

    let mut tx = state.pool.begin().await?;
    // Insert-or-heartbeat in one statement; a revoked row is
    // returned untouched so the caller can be refused below
    // instead of silently reactivating the device.
    let row = sqlx::query(
        "INSERT INTO user_devices (center_id, user_id, device_key_hash, \
             platform, device_type, name, app_version, os_version, \
             created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $8, \
             $2::uuid, $2::uuid) \
         ON CONFLICT (user_id, device_key_hash) \
             WHERE deleted_at IS NULL \
         DO UPDATE SET platform = EXCLUDED.platform, \
             device_type = EXCLUDED.device_type, \
             name = EXCLUDED.name, \
             app_version = EXCLUDED.app_version, \
             os_version = EXCLUDED.os_version, \
             last_seen_at = now(), updated_at = now(), \
             updated_by = EXCLUDED.updated_by \
         WHERE user_devices.status = 'active' \
         RETURNING id::text AS id, status, \
             (xmax = 0) AS inserted",
    )
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&key_hash)
    .bind(platform)
    .bind(device_type)
    .bind(&name)
    .bind(&app_version)
    .bind(os_version.as_deref())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        // The conflict target exists but is revoked (the
        // DO UPDATE guard skipped it): refuse, and record
        // the attempt for the owner/admin audit trail.
        let revoked_id = sqlx::query_scalar::<_, String>(
            "SELECT id::text FROM user_devices \
                 WHERE user_id = $1::uuid AND device_key_hash = $2 \
                   AND deleted_at IS NULL",
        )
        .bind(caller.user_id())
        .bind(&key_hash)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(revoked_id) = revoked_id {
            audit_tx(
                &mut tx,
                &center_id,
                caller.user_id(),
                "device.register_revoked",
                "user_device",
                &revoked_id,
            )
            .await?;
            tx.commit().await?;
        }
        return Err(device_revoked());
    };
    let device_id = row.try_get::<String, _>("id")?;
    let inserted = row.try_get::<bool, _>("inserted")?;
    if inserted {
        audit_tx(
            &mut tx,
            &center_id,
            caller.user_id(),
            "device.register",
            "user_device",
            &device_id,
        )
        .await?;
    }
    tx.commit().await?;

    let device = load_device(&state, &center_id, &device_id).await?;
    let policy = load_policy(&state, &center_id, platform).await?;
    let evaluation = evaluate(&policy, &app_version);
    if evaluation.force_update {
        // The device stays recorded so admins see the
        // outdated install; the client must update first.
        return Err(app_version_too_old(&evaluation, Some(&device.id)));
    }
    Ok(Envelope::ok(DeviceRegistration {
        device,
        version: evaluation,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/devices",
    tag = "devices",
    description = "List the caller's own registered devices, most recently seen first, paginated page/perPage (default 20, max 100). Requires permission devices:read (every tenant role, own account).",
    params(DevicesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of own devices", body = Envelope<Vec<UserDevice>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_own_devices(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<DevicesQuery>,
) -> Result<Json<Envelope<Vec<UserDevice>>>, ApiError> {
    let (caller, center_id, _roles) =
        require_devices(&state, &headers, "devices:read", &OWN_ROLES).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let offset = (page - 1) * per_page;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {DEVICE_COLUMNS}, count(*) OVER () AS total_count \
         FROM user_devices d JOIN users u ON u.id = d.user_id \
         WHERE d.center_id = $1::uuid AND d.user_id = $2::uuid \
           AND d.deleted_at IS NULL \
         ORDER BY d.last_seen_at DESC, d.id \
         LIMIT $3 OFFSET $4"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(per_page)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;
    let total = rows
        .first()
        .map(|row| row.try_get::<i64, _>("total_count"))
        .transpose()?
        .unwrap_or(0);
    let devices = rows
        .iter()
        .map(device_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(devices, page_meta(page, per_page, total)))
}

/// Shared revoke/reactivate scope: the owner acts on their
/// own device with the own-device permission; `SUPER_ADMIN`
/// acts on anyone's with `devices:manage`. Anyone else sees
/// the same not-found as a missing device.
async fn load_device_in_scope(
    state: &AppState,
    center_id: &str,
    caller: &Authorized,
    device_id: &str,
) -> Result<UserDevice, ApiError> {
    let device = load_device(state, center_id, device_id).await?;
    if device.user_id == caller.user_id() {
        return Ok(device);
    }
    // Not the owner: only a devices:manage holder proceeds,
    // and a failed check must not leak that the device
    // exists, so it answers not-found, not permission-denied.
    let roles = caller_roles(state, caller).await?;
    let granted = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS( \
             SELECT 1 FROM user_roles ur \
             JOIN role_permissions rp ON rp.role_id = ur.role_id \
             JOIN permissions p ON p.id = rp.permission_id \
             WHERE ur.user_id = $1::uuid AND p.code = 'devices:manage')",
    )
    .bind(caller.user_id())
    .fetch_one(&state.pool)
    .await?;
    if granted && has_role(&roles, &MANAGE_ROLES) {
        Ok(device)
    } else {
        Err(device_not_found())
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/devices/{id}/revoke",
    tag = "devices",
    description = "Revoke one device: the owner revokes their own (devices:revoke), SUPER_ADMIN anyone's in the center (devices:manage); anyone else sees DEVICE_NOT_FOUND. Revoking also revokes the account's live session of that device category, and the device cannot register again until reactivated. Idempotent for an already revoked device. Audit-logged.",
    params(("id" = String, Path, description = "Device id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Revoked device", body = Envelope<UserDevice>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn revoke_device(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
) -> Result<Json<Envelope<UserDevice>>, ApiError> {
    let (caller, center_id, _roles) =
        require_devices(&state, &headers, "devices:revoke", &OWN_ROLES).await?;
    let device = load_device_in_scope(&state, &center_id, &caller, &device_id).await?;
    if device.status == "revoked" {
        return Ok(Envelope::ok(device));
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE user_devices \
         SET status = 'revoked', revoked_at = now(), \
             revoked_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'active' AND deleted_at IS NULL",
    )
    .bind(&device.id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    // Kick the live session of this device category: one
    // session per category per account, so this ends the
    // unknown device's access immediately.
    sqlx::query(
        "UPDATE sessions SET revoked_at = now() \
         WHERE user_id = $1::uuid AND device_type = $2 \
           AND revoked_at IS NULL",
    )
    .bind(&device.user_id)
    .bind(&device.device_type)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "device.revoke",
        "user_device",
        &device.id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_device(&state, &center_id, &device.id).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/devices/{id}/activate",
    tag = "devices",
    description = "Reactivate a revoked device so it may register again: the owner for their own device (devices:revoke), SUPER_ADMIN for anyone's in the center (devices:manage); anyone else sees DEVICE_NOT_FOUND. Idempotent for an already active device. Audit-logged.",
    params(("id" = String, Path, description = "Device id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Active device", body = Envelope<UserDevice>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn activate_device(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
) -> Result<Json<Envelope<UserDevice>>, ApiError> {
    let (caller, center_id, _roles) =
        require_devices(&state, &headers, "devices:revoke", &OWN_ROLES).await?;
    let device = load_device_in_scope(&state, &center_id, &caller, &device_id).await?;
    if device.status == "active" {
        return Ok(Envelope::ok(device));
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE user_devices \
         SET status = 'active', revoked_at = NULL, \
             revoked_by = NULL, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'revoked' AND deleted_at IS NULL",
    )
    .bind(&device.id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "device.activate",
        "user_device",
        &device.id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_device(&state, &center_id, &device.id).await?,
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/devices",
    tag = "devices",
    description = "List every registered device of the center, most recently seen first, paginated page/perPage (default 20, max 100), filtered by userId, status (active/revoked) and platform. Requires permission devices:manage (SUPER_ADMIN).",
    params(AdminDevicesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of center devices", body = Envelope<Vec<UserDevice>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_admin_devices(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AdminDevicesQuery>,
) -> Result<Json<Envelope<Vec<UserDevice>>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_devices(&state, &headers, "devices:manage", &MANAGE_ROLES).await?;
    if let Some(status) = query.status.as_deref() {
        if !["active", "revoked"].contains(&status) {
            return Err(ApiError::validation("status must be active or revoked."));
        }
    }
    if let Some(platform) = query.platform.as_deref() {
        if valid_platform(platform).is_none() {
            return Err(ApiError::validation(
                "platform must be windows, macos, linux, android or ios.",
            ));
        }
    }
    let user_id = match query.user_id.as_deref() {
        Some(raw) if uuid::Uuid::parse_str(raw).is_ok() => Some(raw.to_string()),
        Some(_) => {
            let (_, per_page) = normalize_pagination(query.page, query.per_page);
            return Ok(Envelope::paged(Vec::new(), page_meta(1, per_page, 0)));
        }
        None => None,
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let offset = (page - 1) * per_page;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {DEVICE_COLUMNS}, count(*) OVER () AS total_count \
         FROM user_devices d JOIN users u ON u.id = d.user_id \
         WHERE d.center_id = $1::uuid AND d.deleted_at IS NULL \
           AND ($2::uuid IS NULL OR d.user_id = $2::uuid) \
           AND ($3::text IS NULL OR d.status = $3) \
           AND ($4::text IS NULL OR d.platform = $4) \
         ORDER BY d.last_seen_at DESC, d.id \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(user_id.as_deref())
    .bind(query.status.as_deref())
    .bind(query.platform.as_deref())
    .bind(per_page)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;
    let total = rows
        .first()
        .map(|row| row.try_get::<i64, _>("total_count"))
        .transpose()?
        .unwrap_or(0);
    let devices = rows
        .iter()
        .map(device_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(devices, page_meta(page, per_page, total)))
}

#[utoipa::path(
    post,
    path = "/api/v1/devices/version-check",
    tag = "devices",
    description = "Evaluate one client version against the center minimum-version policy of its platform without registering a device. Below the minimum answers updateRequired; below a forced minimum (security patch) answers 426 APP_VERSION_TOO_OLD with the policy in error details. No policy or no minimum never blocks. Requires permission devices:register (every tenant role).",
    request_body = VersionCheckRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Version evaluation", body = Envelope<VersionEvaluation>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn check_app_version(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<VersionCheckRequest>,
) -> Result<Json<Envelope<VersionEvaluation>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_devices(&state, &headers, "devices:register", &OWN_ROLES).await?;
    let platform = valid_platform(request.platform.trim()).ok_or_else(|| {
        ApiError::validation("platform must be windows, macos, linux, android or ios.")
    })?;
    let app_version = request.app_version.trim().to_string();
    if parse_version(&app_version).is_none() {
        return Err(ApiError::validation(
            "appVersion must be a dotted numeric version like 1.2.3.",
        ));
    }
    let policy = load_policy(&state, &center_id, platform).await?;
    let evaluation = evaluate(&policy, &app_version);
    if evaluation.force_update {
        return Err(app_version_too_old(&evaluation, None));
    }
    Ok(Envelope::ok(evaluation))
}

#[utoipa::path(
    get,
    path = "/api/v1/app-version-policies",
    tag = "devices",
    description = "List the minimum-version policy of every platform for the caller's center; platforms without a configured policy answer null versions and forceUpdate false (no enforcement). Requires permission devices:read (every tenant role).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Version policy per platform", body = Envelope<Vec<AppVersionPolicy>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_app_version_policies(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<Vec<AppVersionPolicy>>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_devices(&state, &headers, "devices:read", &OWN_ROLES).await?;
    let mut policies = Vec::with_capacity(PLATFORMS.len());
    for platform in PLATFORMS {
        policies.push(load_policy(&state, &center_id, platform).await?);
    }
    Ok(Envelope::ok(policies))
}

#[utoipa::path(
    put,
    path = "/api/v1/admin/app-version-policies/{platform}",
    tag = "devices",
    description = "Upsert the minimum-version policy of one platform for the center: minimumVersion/latestVersion (dotted numeric, null clears), forceUpdate (security patch: clients below the minimum answer 426 APP_VERSION_TOO_OLD), https updateUrl and a user-facing message. Clearing minimumVersion lifts enforcement. Audit-logged. Requires permission app-versions:manage (SUPER_ADMIN).",
    params(("platform" = String, Path, description = "windows, macos, linux, android or ios")),
    request_body = AppVersionPolicyRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Stored version policy", body = Envelope<AppVersionPolicy>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn upsert_app_version_policy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(platform_raw): Path<String>,
    Json(request): Json<AppVersionPolicyRequest>,
) -> Result<Json<Envelope<AppVersionPolicy>>, ApiError> {
    let (caller, center_id, _roles) =
        require_devices(&state, &headers, "app-versions:manage", &MANAGE_ROLES).await?;
    let platform = valid_platform(platform_raw.trim()).ok_or_else(|| {
        ApiError::validation("platform must be windows, macos, linux, android or ios.")
    })?;
    let version_field = |raw: Option<&str>,
                         field: &'static str|
     -> Result<Option<String>, ApiError> {
        match trimmed_text(raw, 32) {
            Ok(Some(value)) if parse_version(&value).is_some() => Ok(Some(value)),
            Ok(None) => Ok(None),
            _ => Err(ApiError::validation(match field {
                "minimumVersion" => "minimumVersion must be a dotted numeric version like 1.2.3.",
                _ => "latestVersion must be a dotted numeric version like 1.2.3.",
            })),
        }
    };
    let minimum_version = version_field(request.minimum_version.as_deref(), "minimumVersion")?;
    let latest_version = version_field(request.latest_version.as_deref(), "latestVersion")?;
    if let (Some(minimum), Some(latest)) = (&minimum_version, &latest_version) {
        let minimum_parts = parse_version(minimum).unwrap_or_default();
        let latest_parts = parse_version(latest).unwrap_or_default();
        if compare_versions(&minimum_parts, &latest_parts) == Ordering::Greater {
            return Err(ApiError::validation(
                "minimumVersion must not exceed latestVersion.",
            ));
        }
    }
    let force_update = request.force_update.unwrap_or(false);
    if force_update && minimum_version.is_none() {
        return Err(ApiError::validation(
            "forceUpdate requires a minimumVersion to enforce.",
        ));
    }
    let update_url = trimmed_text(request.update_url.as_deref(), 500)
        .map_err(|()| ApiError::validation("updateUrl must be at most 500 characters."))?;
    if let Some(url) = &update_url {
        if !url.starts_with("https://") {
            return Err(ApiError::validation("updateUrl must start with https://."));
        }
    }
    let message = trimmed_text(request.message.as_deref(), 500)
        .map_err(|()| ApiError::validation("message must be at most 500 characters."))?;

    let mut tx = state.pool.begin().await?;
    let policy_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO app_version_policies (center_id, platform, \
             minimum_version, latest_version, force_update, \
             update_url, message, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, \
             $8::uuid, $8::uuid) \
         ON CONFLICT (center_id, platform) \
             WHERE deleted_at IS NULL \
         DO UPDATE SET minimum_version = EXCLUDED.minimum_version, \
             latest_version = EXCLUDED.latest_version, \
             force_update = EXCLUDED.force_update, \
             update_url = EXCLUDED.update_url, \
             message = EXCLUDED.message, \
             updated_at = now(), updated_by = EXCLUDED.updated_by \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(platform)
    .bind(minimum_version.as_deref())
    .bind(latest_version.as_deref())
    .bind(force_update)
    .bind(update_url.as_deref())
    .bind(message.as_deref())
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "app_version_policy.update",
        "app_version_policy",
        &policy_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_policy(&state, &center_id, platform).await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dotted_numeric_versions() {
        assert_eq!(parse_version("1"), Some(vec![1]));
        assert_eq!(parse_version("1.2.3"), Some(vec![1, 2, 3]));
        assert_eq!(parse_version(" 2.0.0.4 "), Some(vec![2, 0, 0, 4]));
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("1.2.3-beta"), None);
        assert_eq!(parse_version("1..2"), None);
        assert_eq!(parse_version("1.2.3.4.5"), None);
        assert_eq!(parse_version("v1.2"), None);
        assert_eq!(parse_version("1.1234567"), None);
    }

    #[test]
    fn compares_versions_with_zero_padding() {
        let v = |raw: &str| parse_version(raw).expect("valid test version");
        assert_eq!(compare_versions(&v("1.2"), &v("1.2.0")), Ordering::Equal);
        assert_eq!(compare_versions(&v("1.2"), &v("1.10")), Ordering::Less);
        assert_eq!(compare_versions(&v("2.0"), &v("1.9.9")), Ordering::Greater);
        assert_eq!(compare_versions(&v("1.0.1"), &v("1.0")), Ordering::Greater);
    }

    #[test]
    fn no_policy_never_requires_update() {
        let evaluation = evaluate(&empty_policy("android"), "0.0.1");
        assert!(!evaluation.update_required);
        assert!(!evaluation.update_available);
        assert!(!evaluation.force_update);
    }

    #[test]
    fn forced_minimum_flags_old_clients_only() {
        let policy = AppVersionPolicy {
            minimum_version: Some("2.0.0".to_string()),
            latest_version: Some("2.1.0".to_string()),
            force_update: true,
            ..empty_policy("windows")
        };
        let old = evaluate(&policy, "1.9.9");
        assert!(old.update_required);
        assert!(old.force_update);
        assert!(!old.update_available);
        let current = evaluate(&policy, "2.0.0");
        assert!(!current.update_required);
        assert!(!current.force_update);
        assert!(current.update_available);
        let latest = evaluate(&policy, "2.1.0");
        assert!(!latest.update_required);
        assert!(!latest.update_available);
    }

    #[test]
    fn unforced_minimum_prompts_without_blocking() {
        let policy = AppVersionPolicy {
            minimum_version: Some("2.0.0".to_string()),
            force_update: false,
            ..empty_policy("ios")
        };
        let evaluation = evaluate(&policy, "1.0.0");
        assert!(evaluation.update_required);
        assert!(!evaluation.force_update);
    }

    #[test]
    fn device_id_shape_is_bounded_and_printable() {
        assert!(valid_device_id("install-0123456789abcdef"));
        assert!(!valid_device_id("short"));
        assert!(!valid_device_id("has a space in it......"));
        assert!(!valid_device_id(&"x".repeat(201)));
    }

    #[test]
    fn device_key_hash_is_stable_sha256_hex() {
        let hash = device_key_hash("install-0123456789abcdef");
        assert_eq!(hash.len(), 64);
        assert!(hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_eq!(hash, device_key_hash("install-0123456789abcdef"));
        assert_ne!(hash, device_key_hash("install-0123456789abcde0"));
    }
}
