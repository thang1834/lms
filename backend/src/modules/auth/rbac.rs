//! Dynamic RBAC permission checks (ADR-0002, RBAC matrix section 5).
//!
//! Permissions are read from the database on every request instead of
//! trusting the roles baked into the access token, so revoking a role or
//! permission takes effect on the very next request. A signed-in account
//! whose roles lack the permission gets `403 PERMISSION_DENIED`; records
//! outside the caller's data scope are handled by each handler as
//! `*_NOT_FOUND`, never by this check.

use axum::http::{HeaderMap, StatusCode};

use crate::app::AppState;
use crate::http::ApiError;
use crate::modules::auth::handler::{
    authenticate, ensure_password_changed, load_current_user, UserRow,
};
use crate::modules::auth::token::AccessClaims;

/// An authenticated caller who passed a permission check, with the fresh
/// account row (status and center scope) loaded from the database.
pub struct Authorized {
    pub claims: AccessClaims,
    pub user: UserRow,
}

impl Authorized {
    /// The caller's center scope; `None` is a platform-level account that
    /// is not bound to one center.
    pub fn center_id(&self) -> Option<&str> {
        self.user.1.as_deref()
    }

    pub fn user_id(&self) -> &str {
        &self.user.0
    }
}

/// Authenticates the request and requires `permission` (a
/// `resource:action` code) among the caller's current role grants.
pub async fn require_permission(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<Authorized, ApiError> {
    let claims = authenticate(state, headers)?;
    let user = load_current_user(state, &claims).await?;
    // A temporary admin-set password signs in only to be replaced; it
    // must not reach any permission-gated endpoint.
    ensure_password_changed(&user)?;
    let granted = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS( \
             SELECT 1 FROM user_roles ur \
             JOIN role_permissions rp ON rp.role_id = ur.role_id \
             JOIN permissions p ON p.id = rp.permission_id \
             WHERE ur.user_id = $1::uuid AND p.code = $2)",
    )
    .bind(&user.0)
    .bind(permission)
    .fetch_one(&state.pool)
    .await?;
    if !granted {
        return Err(permission_denied());
    }
    Ok(Authorized { claims, user })
}

/// Platform-operator gate (feature 91): the caller must hold the
/// permission, belong to no center, and hold the system `PLATFORM_ADMIN`
/// role. All three are required so neither a center admin who somehow
/// gains a platform permission nor a platform-level `SUPER_ADMIN` (the
/// website-defaults account) reaches tenant lifecycle endpoints, and a
/// `PLATFORM_ADMIN` role row created inside a center is equally useless.
/// Every failure answers the same `403 PERMISSION_DENIED`.
pub async fn require_platform_permission(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<Authorized, ApiError> {
    let authorized = require_permission(state, headers, permission).await?;
    if authorized.center_id().is_some() {
        return Err(permission_denied());
    }
    let is_platform_admin = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS( \
             SELECT 1 FROM user_roles ur \
             JOIN roles r ON r.id = ur.role_id \
             WHERE ur.user_id = $1::uuid \
               AND r.code = 'PLATFORM_ADMIN' AND r.center_id IS NULL)",
    )
    .bind(authorized.user_id())
    .fetch_one(&state.pool)
    .await?;
    if !is_platform_admin {
        return Err(permission_denied());
    }
    Ok(authorized)
}

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}
