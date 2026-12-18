//! HTTP handlers for admin user management: list, create, role assignment
//! and lock/unlock (API specification, section 2.14). Every handler first
//! requires its RBAC permission; conditional grants for non-SUPER_ADMIN
//! roles land with campus/class scope enforcement, so for now only
//! `SUPER_ADMIN` passes these checks in practice.

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::handler::{audit, normalize_email, validate_full_name};
use crate::modules::auth::{password, rbac, token};
use crate::modules::platform::handler::ensure_student_capacity;

/// Account statuses an admin may set. Locking also revokes every session
/// (RBAC matrix: `users:update-status`); unlocking never resurrects old
/// sessions, the user signs in again.
const SETTABLE_STATUSES: [&str; 2] = ["active", "locked"];

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListUsersQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub search: Option<String>,
    pub status: Option<String>,
    pub role: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateUserRequest {
    pub email: String,
    pub full_name: String,
    pub password: String,
    #[serde(default)]
    pub roles: Vec<String>,
}

/// Student creation takes no password and no roles: the account always
/// gets exactly the STUDENT role and the owner sets the first password
/// through the activation code. Extra fields a client sends (a password,
/// roles, a center id) are outside this DTO allowlist and ignored, never
/// mass-assigned (RBAC matrix, section 5).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateStudentRequest {
    pub email: String,
    pub full_name: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRolesRequest {
    pub roles: Vec<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatusRequest {
    pub status: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResetPasswordRequest {
    pub new_password: String,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminUser {
    pub id: String,
    pub email: String,
    pub full_name: String,
    pub center_id: Option<String>,
    pub status: String,
    pub roles: Vec<String>,
    /// True while the account owner has yet to choose their own password:
    /// an admin-set temporary password awaits replacement at the next
    /// sign-in, or a student account awaits activation.
    pub must_change_password: bool,
    pub created_at: String,
}

/// id, email, `full_name`, `center_id`, status, `created_at`, roles (comma
/// list), `must_change_password`
type AdminUserRow = (
    String,
    String,
    String,
    Option<String>,
    String,
    String,
    String,
    bool,
);

const ADMIN_USER_SELECT: &str = "SELECT u.id::text, u.email, u.full_name, \
    u.center_id::text, u.status, u.created_at::text, \
    COALESCE((SELECT string_agg(r.code, ',' ORDER BY r.code) \
              FROM roles r JOIN user_roles ur ON ur.role_id = r.id \
              WHERE ur.user_id = u.id), ''), \
    u.must_change_password \
    FROM users u";

fn to_admin_user(row: AdminUserRow) -> AdminUser {
    AdminUser {
        id: row.0,
        email: row.1,
        full_name: row.2,
        center_id: row.3,
        status: row.4,
        roles: if row.6.is_empty() {
            Vec::new()
        } else {
            row.6.split(',').map(str::to_string).collect()
        },
        must_change_password: row.7,
        created_at: row.5,
    }
}

/// `PLATFORM_ADMIN` is the platform operator role (feature 91): it is
/// provisioned outside center administration and can never be assigned
/// through these endpoints, so a center admin cannot escalate into
/// tenant lifecycle control.
fn ensure_assignable_roles(role_codes: &[String]) -> Result<(), ApiError> {
    if role_codes.iter().any(|code| code == "PLATFORM_ADMIN") {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "PERMISSION_DENIED",
            "You do not have permission to perform this action.",
        ));
    }
    Ok(())
}

fn user_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "USER_NOT_FOUND",
        "User was not found.",
    )
}

/// Trims an optional filter value; blank means "no filter".
fn clean_filter(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Trims, upper-cases and de-duplicates requested role codes, preserving
/// first-seen order so error reporting stays predictable.
fn normalize_role_codes(raw: &[String]) -> Vec<String> {
    let mut codes: Vec<String> = Vec::new();
    for value in raw {
        let code = value.trim().to_uppercase();
        if !code.is_empty() && !codes.contains(&code) {
            codes.push(code);
        }
    }
    codes
}

/// Resolves role codes to role ids visible in the caller's scope: system
/// roles plus the caller's own center roles, preferring a center role when
/// both carry the same code. Unknown codes answer `ROLE_NOT_FOUND`.
pub(crate) async fn resolve_role_ids(
    pool: &sqlx::PgPool,
    center_id: Option<&str>,
    codes: &[String],
) -> Result<Vec<String>, ApiError> {
    if codes.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query_as::<_, (String, String)>(
        "SELECT id::text, code FROM roles \
         WHERE code = ANY($1) \
           AND (center_id IS NULL OR center_id = $2::uuid) \
         ORDER BY code, center_id NULLS LAST",
    )
    .bind(codes)
    .bind(center_id)
    .fetch_all(pool)
    .await?;
    let mut ids: Vec<String> = Vec::new();
    for code in codes {
        match rows.iter().find(|(_, row_code)| row_code == code) {
            Some((id, _)) => ids.push(id.clone()),
            None => {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "ROLE_NOT_FOUND",
                    "Role was not found.",
                ))
            }
        }
    }
    Ok(ids)
}

/// Loads one user inside the caller's center scope; a user from another
/// center answers exactly like a missing one.
async fn load_scoped_user(
    pool: &sqlx::PgPool,
    center_id: Option<&str>,
    user_id: &str,
) -> Result<AdminUser, ApiError> {
    if uuid::Uuid::parse_str(user_id).is_err() {
        return Err(user_not_found());
    }
    // Composed only from static fragments; values stay bind parameters.
    let row = sqlx::query_as::<_, AdminUserRow>(sqlx::AssertSqlSafe(format!(
        "{ADMIN_USER_SELECT} \
         WHERE u.id = $1::uuid AND ($2::uuid IS NULL OR u.center_id = $2::uuid)"
    )))
    .bind(user_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.map(to_admin_user).ok_or_else(user_not_found)
}

/// `GET /api/v1/admin/users` — paginated, newest first, filterable by
/// search text (email/name), status and role code. Scope filtering happens
/// before counting, so `total` never leaks other centers' accounts.
#[utoipa::path(
    get,
    path = "/api/v1/admin/users",
    tag = "admin",
    description = "List accounts in the caller center scope. Requires permission users:read.",
    params(ListUsersQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of users with meta", body = Envelope<Vec<AdminUser>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListUsersQuery>,
) -> Result<Json<Envelope<Vec<AdminUser>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "users:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let search = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("%{}%", value.replace('%', "\\%").replace('_', "\\_")));
    let status = query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let role = query
        .role
        .as_deref()
        .map(|value| value.trim().to_uppercase())
        .filter(|value| !value.is_empty());

    let filter = "WHERE ($1::uuid IS NULL OR u.center_id = $1::uuid) \
         AND ($2::text IS NULL OR u.email ILIKE $2 OR u.full_name ILIKE $2) \
         AND ($3::text IS NULL OR u.status = $3) \
         AND ($4::text IS NULL OR EXISTS( \
             SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
             WHERE ur.user_id = u.id AND r.code = $4))";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM users u {filter}"
    )))
    .bind(caller.center_id())
    .bind(search.as_deref())
    .bind(status)
    .bind(role.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query_as::<_, AdminUserRow>(sqlx::AssertSqlSafe(format!(
        "{ADMIN_USER_SELECT} {filter} \
         ORDER BY u.created_at DESC, u.id DESC LIMIT $5 OFFSET $6"
    )))
    .bind(caller.center_id())
    .bind(search.as_deref())
    .bind(status)
    .bind(role.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;

    Ok(Envelope::paged(
        rows.into_iter().map(to_admin_user).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/admin/users` — creates a staff account in the caller's
/// center with an initial password (same policy as self-service changes)
/// and optional roles. Duplicate email in the center answers
/// `EMAIL_ALREADY_EXISTS` (allowed here: the caller is an admin).
#[utoipa::path(
    post,
    path = "/api/v1/admin/users",
    tag = "admin",
    description = "Create an account with roles in the caller center scope. Requires permission users:create.",
    request_body = CreateUserRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created", body = Envelope<AdminUser>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateUserRequest>,
) -> Result<(StatusCode, Json<Envelope<AdminUser>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "users:create").await?;
    let email = normalize_email(&request.email)?;
    let full_name = validate_full_name(&request.full_name)?;
    password::validate_new_password(&request.password, &email, &full_name).map_err(|reason| {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "PASSWORD_TOO_WEAK",
            reason,
        )
    })?;
    let role_codes = normalize_role_codes(&request.roles);
    ensure_assignable_roles(&role_codes)?;
    let role_ids = resolve_role_ids(&state.pool, caller.center_id(), &role_codes).await?;

    let duplicate = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM users \
         WHERE lower(email) = $1 \
           AND center_id IS NOT DISTINCT FROM $2::uuid)",
    )
    .bind(&email)
    .bind(caller.center_id())
    .fetch_one(&state.pool)
    .await?;
    if duplicate {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "EMAIL_ALREADY_EXISTS",
            "Email is already in use.",
        ));
    }

    let plain_password = request.password.clone();
    let password_hash =
        tokio::task::spawn_blocking(move || password::hash_password(&plain_password))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(|error| {
                tracing::error!(%error, "cannot hash new user password");
                ApiError::internal()
            })?;

    let mut tx = state.pool.begin().await?;
    let user_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO users (center_id, email, password_hash, full_name) \
         VALUES ($1::uuid, $2, $3, $4) RETURNING id::text",
    )
    .bind(caller.center_id())
    .bind(&email)
    .bind(&password_hash)
    .bind(&full_name)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        // Lost a race against the (center_id, email) unique constraint.
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "EMAIL_ALREADY_EXISTS",
            "Email is already in use.",
        ),
        _ => ApiError::from(error),
    })?;
    for role_id in &role_ids {
        sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1::uuid, $2::uuid)")
            .bind(&user_id)
            .bind(role_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    audit(
        &state.pool,
        caller.center_id(),
        caller.user_id(),
        "admin.user_created",
        "user",
        &user_id,
    )
    .await?;
    let created = load_scoped_user(&state.pool, caller.center_id(), &user_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `PUT /api/v1/admin/users/{id}/roles` — replaces the account's role set.
/// An admin cannot change their own roles here (no self-escalation outside
/// an approval flow, RBAC matrix section 3.1); another admin must do it.
#[utoipa::path(
    put,
    path = "/api/v1/admin/users/{id}/roles",
    tag = "admin",
    description = "Replace the role set of an account in scope. Requires permission roles:assign.",
    request_body = UpdateRolesRequest,
    params(("id" = String, Path, description = "Resource id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<AdminUser>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_user_roles(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<String>,
    Json(request): Json<UpdateRolesRequest>,
) -> Result<Json<Envelope<AdminUser>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "roles:assign").await?;
    load_scoped_user(&state.pool, caller.center_id(), &user_id).await?;
    if user_id == caller.user_id() {
        return Err(ApiError::validation("You cannot change your own roles."));
    }
    let role_codes = normalize_role_codes(&request.roles);
    ensure_assignable_roles(&role_codes)?;
    let role_ids = resolve_role_ids(&state.pool, caller.center_id(), &role_codes).await?;

    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM user_roles WHERE user_id = $1::uuid")
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
    for role_id in &role_ids {
        sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1::uuid, $2::uuid)")
            .bind(&user_id)
            .bind(role_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    audit(
        &state.pool,
        caller.center_id(),
        caller.user_id(),
        "admin.user_roles_updated",
        "user",
        &user_id,
    )
    .await?;
    let updated = load_scoped_user(&state.pool, caller.center_id(), &user_id).await?;
    Ok(Envelope::ok(updated))
}

/// `PUT /api/v1/admin/users/{id}/status` — locks or unlocks the account.
/// Locking revokes every session immediately; an admin cannot lock their
/// own account (that would also strand the center without an admin path).
#[utoipa::path(
    put,
    path = "/api/v1/admin/users/{id}/status",
    tag = "admin",
    description = "Lock or unlock an account in scope; locking revokes sessions. Requires permission users:update-status.",
    request_body = UpdateStatusRequest,
    params(("id" = String, Path, description = "Resource id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<AdminUser>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_user_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<String>,
    Json(request): Json<UpdateStatusRequest>,
) -> Result<Json<Envelope<AdminUser>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "users:update-status").await?;
    load_scoped_user(&state.pool, caller.center_id(), &user_id).await?;
    let status = request.status.trim().to_lowercase();
    if !SETTABLE_STATUSES.contains(&status.as_str()) {
        return Err(ApiError::validation("status must be active or locked."));
    }
    if status == "locked" && user_id == caller.user_id() {
        return Err(ApiError::validation("You cannot lock your own account."));
    }

    let mut tx = state.pool.begin().await?;
    sqlx::query("UPDATE users SET status = $2 WHERE id = $1::uuid")
        .bind(&user_id)
        .bind(&status)
        .execute(&mut *tx)
        .await?;
    if status == "locked" {
        sqlx::query(
            "UPDATE sessions SET revoked_at = now() \
             WHERE user_id = $1::uuid AND revoked_at IS NULL",
        )
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    audit(
        &state.pool,
        caller.center_id(),
        caller.user_id(),
        if status == "locked" {
            "admin.user_locked"
        } else {
            "admin.user_unlocked"
        },
        "user",
        &user_id,
    )
    .await?;
    let updated = load_scoped_user(&state.pool, caller.center_id(), &user_id).await?;
    Ok(Envelope::ok(updated))
}

/// An admin resetting their own password here would bypass the
/// current-password proof, so self-service stays on change-password.
fn ensure_not_self_reset(caller_id: &str, target_id: &str) -> Result<(), ApiError> {
    if caller_id == target_id {
        return Err(ApiError::validation(
            "Use change-password to change your own password.",
        ));
    }
    Ok(())
}

/// `POST /api/v1/admin/users/{id}/reset-password` — sets a temporary
/// password the owner must replace at the next sign-in
/// (`must_change_password`), revokes every session immediately and clears
/// the login-failure counter for the account so the temporary password is
/// not blocked by an earlier lockout. The temporary password follows the
/// shared policy and must differ from the current one; it is never
/// returned or audit-logged, only the reset event is.
#[utoipa::path(
    post,
    path = "/api/v1/admin/users/{id}/reset-password",
    tag = "admin",
    description = "Set a temporary password that must be changed at next sign-in. Requires permission users:reset-password.",
    request_body = ResetPasswordRequest,
    params(("id" = String, Path, description = "Resource id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<AdminUser>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reset_user_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<String>,
    Json(request): Json<ResetPasswordRequest>,
) -> Result<Json<Envelope<AdminUser>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "users:reset-password").await?;
    let target = load_scoped_user(&state.pool, caller.center_id(), &user_id).await?;
    ensure_not_self_reset(caller.user_id(), &user_id)?;
    password::validate_new_password(&request.new_password, &target.email, &target.full_name)
        .map_err(|reason| {
            ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "PASSWORD_TOO_WEAK",
                reason,
            )
        })?;

    let current_hash =
        sqlx::query_scalar::<_, String>("SELECT password_hash FROM users WHERE id = $1::uuid")
            .bind(&user_id)
            .fetch_one(&state.pool)
            .await?;
    let candidate = request.new_password.clone();
    let same_as_current =
        tokio::task::spawn_blocking(move || password::verify_password(&candidate, &current_hash))
            .await
            .unwrap_or(false);
    if same_as_current {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "PASSWORD_TOO_WEAK",
            "New password must differ from the current password.",
        ));
    }

    let plain_password = request.new_password.clone();
    let password_hash =
        tokio::task::spawn_blocking(move || password::hash_password(&plain_password))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(|error| {
                tracing::error!(%error, "cannot hash reset password");
                ApiError::internal()
            })?;

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE users SET password_hash = $2, must_change_password = true \
         WHERE id = $1::uuid",
    )
    .bind(&user_id)
    .bind(&password_hash)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE sessions SET revoked_at = now() \
         WHERE user_id = $1::uuid AND revoked_at IS NULL",
    )
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;
    // Clear only this account's throttle rows (no slug, or its own center
    // slug), never another center's counter for the same email.
    sqlx::query(
        "DELETE FROM login_throttles \
         WHERE email = lower($1) \
           AND (center_slug = '' \
                OR center_slug = COALESCE( \
                    (SELECT c.slug FROM centers c \
                     JOIN users u ON u.center_id = c.id \
                     WHERE u.id = $2::uuid), ''))",
    )
    .bind(&target.email)
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    audit(
        &state.pool,
        caller.center_id(),
        caller.user_id(),
        "admin.user_password_reset",
        "user",
        &user_id,
    )
    .await?;
    let updated = load_scoped_user(&state.pool, caller.center_id(), &user_id).await?;
    Ok(Envelope::ok(updated))
}

/// Activation codes stay valid for 48 hours: long enough to hand over in
/// person or by phone, short enough that a leaked code ages out quickly
/// (security rules: one-time codes expire fast and are single-use).
const INVITE_TTL_HOURS: i32 = 48;

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InviteResponse {
    pub user_id: String,
    /// Plain activation code, returned exactly once. Until the email/Zalo
    /// delivery channel lands the inviting admin hands it to the account
    /// owner; only its peppered hash is stored and it is never logged or
    /// audit-logged.
    pub activation_code: String,
    pub expires_at: String,
}

/// `POST /api/v1/admin/users/{id}/invite` — issues (or re-issues) a
/// one-time activation code so the owner sets their own first password
/// via `POST /api/v1/auth/activate`. Re-inviting revokes every still
/// unused code for the account first, so at most one code is ever live.
/// Locked accounts cannot be invited: unlocking stays an explicit admin
/// decision, never a side effect of activation.
#[utoipa::path(
    post,
    path = "/api/v1/admin/users/{id}/invite",
    tag = "admin",
    description = "Issue a one-time activation code, returned exactly once. Requires permission users:invite.",
    params(("id" = String, Path, description = "Resource id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<InviteResponse>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn invite_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<String>,
) -> Result<Json<Envelope<InviteResponse>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "users:invite").await?;
    let target = load_scoped_user(&state.pool, caller.center_id(), &user_id).await?;
    if target.status != "active" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "ACCOUNT_INACTIVE",
            "Account is not active.",
        ));
    }

    let code = token::generate_one_time_code();
    let code_hash = token::hash_one_time_code(&state.config.refresh_token_pepper, "invite", &code);
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE account_invites SET revoked_at = now() \
         WHERE user_id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;
    let expires_at = sqlx::query_scalar::<_, String>(
        "INSERT INTO account_invites (user_id, code_hash, expires_at, created_by) \
         VALUES ($1::uuid, $2, now() + make_interval(hours => $3), $4::uuid) \
         RETURNING expires_at::text",
    )
    .bind(&user_id)
    .bind(&code_hash)
    .bind(INVITE_TTL_HOURS)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    audit(
        &state.pool,
        caller.center_id(),
        caller.user_id(),
        "admin.user_invited",
        "user",
        &user_id,
    )
    .await?;
    Ok(Envelope::ok(InviteResponse {
        user_id,
        activation_code: code,
        expires_at,
    }))
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateStudentResponse {
    #[serde(flatten)]
    pub user: AdminUser,
    /// Plain activation code, returned exactly once (same contract as the
    /// invite endpoint); only its peppered hash is stored and it is never
    /// logged or audit-logged.
    pub activation_code: String,
    pub expires_at: String,
}

/// Creates one student account with its activation invite and audit row
/// in a single transaction, shared by single creation, bulk import and
/// bulk class enrollment so all three enforce identical rules. When
/// `enrollment_class_id` is set, the enrollment row (with its seat,
/// duplicate and class-status checks under the per-class advisory lock)
/// joins the same transaction: a full or closed class rolls the whole
/// account creation back, so no orphan account or lost activation code
/// is left behind. Returns (user id, plain activation code, code
/// expiry, enrollment id); the plain code exists only in this return
/// value.
pub(crate) async fn create_student_account(
    state: &AppState,
    center_id: Option<&str>,
    actor_user_id: &str,
    email: &str,
    full_name: &str,
    role_ids: &[String],
    enrollment_class_id: Option<&str>,
) -> Result<(String, String, String, Option<String>), ApiError> {
    // Service-plan cap (feature 91): checked here so single creation
    // and bulk import enforce the same active-student limit.
    ensure_student_capacity(&state.pool, center_id).await?;
    let duplicate = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM users \
         WHERE lower(email) = $1 \
           AND center_id IS NOT DISTINCT FROM $2::uuid)",
    )
    .bind(email)
    .bind(center_id)
    .fetch_one(&state.pool)
    .await?;
    if duplicate {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "EMAIL_ALREADY_EXISTS",
            "Email is already in use.",
        ));
    }

    // Nobody knows this password: it only fills the NOT NULL hash column
    // until activation replaces it, so the account cannot be signed into
    // before the owner sets their own password.
    let unusable_password = token::generate_one_time_code();
    let password_hash =
        tokio::task::spawn_blocking(move || password::hash_password(&unusable_password))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(|error| {
                tracing::error!(%error, "cannot hash placeholder student password");
                ApiError::internal()
            })?;

    let code = token::generate_one_time_code();
    let code_hash = token::hash_one_time_code(&state.config.refresh_token_pepper, "invite", &code);

    let mut tx = state.pool.begin().await?;
    let user_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO users (center_id, email, password_hash, full_name, must_change_password) \
         VALUES ($1::uuid, $2, $3, $4, true) RETURNING id::text",
    )
    .bind(center_id)
    .bind(email)
    .bind(&password_hash)
    .bind(full_name)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        // Lost a race against the (center_id, email) unique constraint.
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "EMAIL_ALREADY_EXISTS",
            "Email is already in use.",
        ),
        _ => ApiError::from(error),
    })?;
    for role_id in role_ids {
        sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1::uuid, $2::uuid)")
            .bind(&user_id)
            .bind(role_id)
            .execute(&mut *tx)
            .await?;
    }
    let expires_at = sqlx::query_scalar::<_, String>(
        "INSERT INTO account_invites (user_id, code_hash, expires_at, created_by) \
         VALUES ($1::uuid, $2, now() + make_interval(hours => $3), $4::uuid) \
         RETURNING expires_at::text",
    )
    .bind(&user_id)
    .bind(&code_hash)
    .bind(INVITE_TTL_HOURS)
    .bind(actor_user_id)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, 'admin.student_created', 'user', $3)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;
    let enrollment_id = match (enrollment_class_id, center_id) {
        (Some(class_id), Some(center_id)) => Some(
            crate::modules::scheduling::handler::insert_enrollment_tx(
                &mut tx,
                center_id,
                actor_user_id,
                class_id,
                &user_id,
            )
            .await?,
        ),
        _ => None,
    };
    tx.commit().await?;

    Ok((user_id, code, expires_at, enrollment_id))
}

/// `POST /api/v1/admin/students` — creates a student account in the
/// caller's center and issues its activation invite code in one
/// transaction. The RBAC matrix covers student creation with
/// `users:create` (`ACADEMIC_MANAGER/CLASS_COORDINATOR` conditional grants
/// for students/parents only land with campus/class scope enforcement,
/// so `SUPER_ADMIN` is the only holder in practice). The account always
/// receives exactly the STUDENT role; the admin never chooses its
/// password — an unusable random one is hashed in and
/// `must_change_password` stays set until the owner activates with the
/// one-time code (48 hours, same invite infrastructure as
/// `POST /admin/users/{id}/invite`) and sets their own first password.
/// Duplicate email in the center answers `EMAIL_ALREADY_EXISTS`, like
/// staff creation.
#[utoipa::path(
    post,
    path = "/api/v1/admin/students",
    tag = "admin",
    description = "Create a student account plus one-time activation code. Requires permission users:create.",
    request_body = CreateStudentRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created", body = Envelope<CreateStudentResponse>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_student(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateStudentRequest>,
) -> Result<(StatusCode, Json<Envelope<CreateStudentResponse>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "users:create").await?;
    let email = normalize_email(&request.email)?;
    let full_name = validate_full_name(&request.full_name)?;
    let role_ids =
        resolve_role_ids(&state.pool, caller.center_id(), &["STUDENT".to_string()]).await?;

    let (user_id, code, expires_at, _) = create_student_account(
        &state,
        caller.center_id(),
        caller.user_id(),
        &email,
        &full_name,
        &role_ids,
        None,
    )
    .await?;
    let created = load_scoped_user(&state.pool, caller.center_id(), &user_id).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(CreateStudentResponse {
            user: created,
            activation_code: code,
            expires_at,
        }),
    ))
}

/// One bulk-import request creates at most this many student accounts, so
/// a single call stays bounded (each row hashes a placeholder password);
/// larger sheets are split by the client into several requests.
const MAX_STUDENTS_PER_BULK_IMPORT: usize = 50;

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BulkImportStudentsRequest {
    /// Rows already parsed from the uploaded sheet by the client; the
    /// server re-validates every row and never trusts client-side checks.
    /// Each row keeps the single-create allowlist (email + fullName).
    pub students: Vec<CreateStudentRequest>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BulkImportRowResult {
    /// 1-based row position in the request, matching the sheet order the
    /// admin uploaded so the error table points at the right line.
    pub row: usize,
    pub email: String,
    /// `created` or `failed`.
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    /// Plain activation code for a created row, returned exactly once
    /// (same contract as single creation); never logged or audit-logged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activation_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// Stable error code for a failed row (`INVALID_EMAIL_FORMAT`,
    /// `VALIDATION_FAILED` or `EMAIL_ALREADY_EXISTS`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<&'static str>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BulkImportStudentsResponse {
    pub created_count: usize,
    pub failed_count: usize,
    pub results: Vec<BulkImportRowResult>,
}

/// A bulk-import row after local validation, before any database work.
pub(crate) enum BulkImportRowPlan {
    Valid {
        email: String,
        full_name: String,
    },
    Failed {
        email: String,
        error_code: &'static str,
    },
}

/// Validates every row up front and flags duplicates inside the batch
/// itself (same normalized email twice: the first row wins, later rows
/// fail with `EMAIL_ALREADY_EXISTS`), so per-row errors are reported
/// without touching the database. Empty or over-cap batches fail the
/// whole request with `VALIDATION_FAILED`.
pub(crate) fn plan_bulk_import(
    students: &[CreateStudentRequest],
) -> Result<Vec<BulkImportRowPlan>, ApiError> {
    if students.is_empty() {
        return Err(ApiError::validation(
            "At least one student row is required.",
        ));
    }
    if students.len() > MAX_STUDENTS_PER_BULK_IMPORT {
        return Err(ApiError::validation(
            "Too many student rows in one request.",
        ));
    }
    let mut seen_emails: Vec<String> = Vec::new();
    let mut plans = Vec::with_capacity(students.len());
    for student in students {
        let email = match normalize_email(&student.email) {
            Ok(email) => email,
            Err(error) => {
                plans.push(BulkImportRowPlan::Failed {
                    email: student.email.trim().to_lowercase(),
                    error_code: error.code,
                });
                continue;
            }
        };
        if seen_emails.contains(&email) {
            plans.push(BulkImportRowPlan::Failed {
                email,
                error_code: "EMAIL_ALREADY_EXISTS",
            });
            continue;
        }
        match validate_full_name(&student.full_name) {
            Ok(full_name) => {
                seen_emails.push(email.clone());
                plans.push(BulkImportRowPlan::Valid { email, full_name });
            }
            Err(error) => plans.push(BulkImportRowPlan::Failed {
                email,
                error_code: error.code,
            }),
        }
    }
    Ok(plans)
}

/// `POST /api/v1/admin/students/bulk-import` — creates many student
/// accounts from parsed sheet rows (feature 90; the client parses the
/// Excel file, the server re-validates every row). Same permission,
/// center scope and per-account rules as `POST /admin/students`, applied
/// row by row: a bad or duplicate row never blocks the valid rows, and
/// each created account gets its own 48-hour activation code returned
/// exactly once. When every row succeeds the answer is `201` with the
/// per-row results; when any row fails it is `422`
/// `BULK_IMPORT_PARTIAL_FAILURE` whose `error.details` carries the same
/// results (created rows included, so their activation codes are not
/// lost and must not be re-imported).
#[utoipa::path(
    post,
    path = "/api/v1/admin/students/bulk-import",
    tag = "admin",
    description = "Create up to 50 student accounts; per-row results report created rows and row errors. Requires permission users:create.",
    request_body = BulkImportStudentsRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "All rows created", body = Envelope<BulkImportStudentsResponse>), (status = 422, description = "BULK_IMPORT_PARTIAL_FAILURE; error details carry per-row results including activation codes of created rows", body = ErrorEnvelope), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn bulk_import_students(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<BulkImportStudentsRequest>,
) -> Result<(StatusCode, Json<Envelope<BulkImportStudentsResponse>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "users:create").await?;
    let plans = plan_bulk_import(&request.students)?;
    let role_ids =
        resolve_role_ids(&state.pool, caller.center_id(), &["STUDENT".to_string()]).await?;

    let mut results = Vec::with_capacity(plans.len());
    for (index, plan) in plans.into_iter().enumerate() {
        let row = index + 1;
        let result = match plan {
            BulkImportRowPlan::Failed { email, error_code } => BulkImportRowResult {
                row,
                email,
                status: "failed",
                user_id: None,
                activation_code: None,
                expires_at: None,
                error_code: Some(error_code),
            },
            BulkImportRowPlan::Valid { email, full_name } => {
                match create_student_account(
                    &state,
                    caller.center_id(),
                    caller.user_id(),
                    &email,
                    &full_name,
                    &role_ids,
                    None,
                )
                .await
                {
                    Ok((user_id, code, expires_at, _)) => BulkImportRowResult {
                        row,
                        email,
                        status: "created",
                        user_id: Some(user_id),
                        activation_code: Some(code),
                        expires_at: Some(expires_at),
                        error_code: None,
                    },
                    // A duplicate that raced past the pre-check is a row
                    // error, not a request failure; anything else (a real
                    // database failure) aborts so the admin can retry the
                    // unprocessed remainder instead of guessing.
                    Err(error)
                        if error.code == "EMAIL_ALREADY_EXISTS"
                            || error.code == "PLAN_LIMIT_EXCEEDED" =>
                    {
                        BulkImportRowResult {
                            row,
                            email,
                            status: "failed",
                            user_id: None,
                            activation_code: None,
                            expires_at: None,
                            error_code: Some(error.code),
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        results.push(result);
    }

    let created_count = results.iter().filter(|r| r.status == "created").count();
    let failed_count = results.len() - created_count;
    let response = BulkImportStudentsResponse {
        created_count,
        failed_count,
        results,
    };
    if failed_count == 0 {
        return Ok((StatusCode::CREATED, Envelope::ok(response)));
    }
    Err(ApiError {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        code: "BULK_IMPORT_PARTIAL_FAILURE",
        message: "Some rows could not be imported.",
        details: Some(serde_json::to_value(&response).map_err(|_| ApiError::internal())?),
        retry_after_seconds: None,
    })
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListAuditLogsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub action: Option<String>,
    pub entity: Option<String>,
    pub actor_user_id: Option<String>,
    /// Inclusive `YYYY-MM-DD` day in `Asia/Ho_Chi_Minh`.
    pub from: Option<String>,
    /// Inclusive `YYYY-MM-DD` day in `Asia/Ho_Chi_Minh`.
    pub to: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ExportAuditLogsQuery {
    pub action: Option<String>,
    pub entity: Option<String>,
    pub actor_user_id: Option<String>,
    /// Inclusive `YYYY-MM-DD` day in `Asia/Ho_Chi_Minh`.
    pub from: Option<String>,
    /// Inclusive `YYYY-MM-DD` day in `Asia/Ho_Chi_Minh`.
    pub to: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogEntry {
    pub id: i64,
    pub center_id: Option<String>,
    pub actor_user_id: Option<String>,
    pub actor_email: Option<String>,
    pub actor_full_name: Option<String>,
    pub action: String,
    pub entity: String,
    pub entity_id: Option<String>,
    pub metadata: serde_json::Value,
    pub created_at: String,
}

/// id, `center_id`, `actor_user_id`, actor email, actor name, action, entity,
/// `entity_id`, metadata, `created_at`
type AuditLogRow = (
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    String,
    Option<String>,
    String,
    String,
);

/// Hard cap on one synchronous CSV export. The export endpoint fetches
/// one row past the cap so truncation is reported in a response header
/// instead of silently dropping history; narrower date filters are the
/// way to export older slices (no stored export file yet -- object
/// storage is an owner decision, so the download is synchronous).
const AUDIT_LOG_EXPORT_MAX_ROWS: i64 = 10_000;

/// Scope + filter predicate shared by the list and the CSV export, so an
/// export can never widen beyond what the same caller could list
/// (RBAC matrix: exports apply the same scope as listing). Binds:
/// $1 caller center, $2 action, $3 entity, $4 actor, $5 from day,
/// $6 to day. Days are `Asia/Ho_Chi_Minh` calendar days, both inclusive.
const AUDIT_LOG_FILTER: &str = "WHERE ($1::uuid IS NULL OR a.center_id = $1::uuid) \
     AND ($2::text IS NULL OR a.action = $2) \
     AND ($3::text IS NULL OR a.entity = $3) \
     AND ($4::uuid IS NULL OR a.actor_user_id = $4::uuid) \
     AND ($5::date IS NULL OR a.created_at >= ($5::date)::timestamp AT TIME ZONE 'Asia/Ho_Chi_Minh') \
     AND ($6::date IS NULL OR a.created_at < (($6::date) + 1)::timestamp AT TIME ZONE 'Asia/Ho_Chi_Minh')";

const AUDIT_LOG_COLUMNS: &str = "a.id, a.center_id::text, a.actor_user_id::text, \
        u.email, u.full_name, a.action, a.entity, a.entity_id, \
        a.metadata::text, a.created_at::text";

/// Cleaned audit-log filters borrowed from the query DTOs.
struct AuditLogFilters<'a> {
    action: Option<&'a str>,
    entity: Option<&'a str>,
    actor_user_id: Option<&'a str>,
    from: Option<&'a str>,
    to: Option<&'a str>,
}

/// True for a real `YYYY-MM-DD` calendar day (leap years included), so a
/// malformed range is a validation error instead of a database cast
/// failure. ISO days compare correctly as plain strings.
fn is_valid_audit_day(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<u32> {
        value
            .get(range)?
            .chars()
            .try_fold(0_u32, |acc, ch| ch.to_digit(10).map(|d| acc * 10 + d))
    };
    let (Some(year), Some(month), Some(day)) = (digits(0..4), digits(5..7), digits(8..10)) else {
        return false;
    };
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let month_days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    day <= month_days
}

/// Cleans and validates the shared filters. `Ok(None)` means a malformed
/// actor id, which matches nothing instead of erroring, mirroring how an
/// unknown filter value behaves; a malformed or reversed day range is a
/// validation error because silently ignoring it would export more
/// history than the caller asked for.
fn parse_audit_log_filters<'a>(
    action: Option<&'a str>,
    entity: Option<&'a str>,
    actor_user_id: Option<&'a str>,
    from: Option<&'a str>,
    to: Option<&'a str>,
) -> Result<Option<AuditLogFilters<'a>>, ApiError> {
    let from = clean_filter(from);
    let to = clean_filter(to);
    for day in [from, to].into_iter().flatten() {
        if !is_valid_audit_day(day) {
            return Err(ApiError::validation(
                "from and to must be YYYY-MM-DD calendar days.",
            ));
        }
    }
    if let (Some(from), Some(to)) = (from, to) {
        if from > to {
            return Err(ApiError::validation("from must not be after to."));
        }
    }
    let actor_user_id = clean_filter(actor_user_id);
    if actor_user_id.is_some_and(|value| uuid::Uuid::parse_str(value).is_err()) {
        return Ok(None);
    }
    Ok(Some(AuditLogFilters {
        action: clean_filter(action),
        entity: clean_filter(entity),
        actor_user_id,
        from,
        to,
    }))
}

/// One CSV cell (RFC 4180 quoting) with spreadsheet formula injection
/// neutralized: a cell whose first meaningful character is `=`, `+`,
/// `-`, `@`, tab or carriage return gets a leading apostrophe so Excel /
/// Sheets show it as text instead of evaluating audit metadata or a
/// crafted actor name as a formula.
fn audit_csv_cell(value: &str) -> String {
    let meaningful = value.trim_start_matches([' ', '\t']);
    let guarded = if meaningful.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

/// Renders audit rows as a UTF-8 CSV document with a BOM (so Excel reads
/// Vietnamese headers/names correctly) and CRLF line endings.
fn render_audit_log_csv(rows: &[AuditLogRow]) -> String {
    let mut csv = String::from(
        "\u{feff}ID,Thời gian,Trung tâm ID,Người thực hiện ID,Email người thực hiện,\
         Họ tên người thực hiện,Hành động,Đối tượng,ID đối tượng,Siêu dữ liệu (JSON)\r\n",
    );
    for row in rows {
        let cells = [
            row.0.to_string(),
            row.9.clone(),
            row.1.clone().unwrap_or_default(),
            row.2.clone().unwrap_or_default(),
            row.3.clone().unwrap_or_default(),
            row.4.clone().unwrap_or_default(),
            row.5.clone(),
            row.6.clone(),
            row.7.clone().unwrap_or_default(),
            row.8.clone(),
        ];
        let line = cells
            .iter()
            .map(|cell| audit_csv_cell(cell))
            .collect::<Vec<_>>()
            .join(",");
        csv.push_str(&line);
        csv.push_str("\r\n");
    }
    csv
}

/// `GET /api/v1/admin/audit-logs` — newest first, paginated, filterable by
/// action, entity, actor and an inclusive `Asia/Ho_Chi_Minh` day range
/// (`from`/`to`). Scope filtering happens before counting, so `total`
/// never leaks another center's activity; platform-level rows
/// (`center_id` NULL) are visible only to a caller without a center. The
/// `ACADEMIC_MANAGER` conditional grant (◐, training logs in scope) lands
/// with campus/class scope enforcement; until then only `SUPER_ADMIN` holds
/// `audit-logs:read` in practice.
#[utoipa::path(
    get,
    path = "/api/v1/admin/audit-logs",
    tag = "admin",
    description = "Audit log entries in scope, newest first. Requires permission audit-logs:read.",
    params(ListAuditLogsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of audit entries with meta", body = Envelope<Vec<AuditLogEntry>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_audit_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListAuditLogsQuery>,
) -> Result<Json<Envelope<Vec<AuditLogEntry>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "audit-logs:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let Some(filters) = parse_audit_log_filters(
        query.action.as_deref(),
        query.entity.as_deref(),
        query.actor_user_id.as_deref(),
        query.from.as_deref(),
        query.to.as_deref(),
    )?
    else {
        return Ok(Envelope::paged(Vec::new(), page_meta(page, per_page, 0)));
    };

    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM audit_logs a {AUDIT_LOG_FILTER}"
    )))
    .bind(caller.center_id())
    .bind(filters.action)
    .bind(filters.entity)
    .bind(filters.actor_user_id)
    .bind(filters.from)
    .bind(filters.to)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query_as::<_, AuditLogRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {AUDIT_LOG_COLUMNS} \
         FROM audit_logs a LEFT JOIN users u ON u.id = a.actor_user_id \
         {AUDIT_LOG_FILTER} ORDER BY a.created_at DESC, a.id DESC LIMIT $7 OFFSET $8"
    )))
    .bind(caller.center_id())
    .bind(filters.action)
    .bind(filters.entity)
    .bind(filters.actor_user_id)
    .bind(filters.from)
    .bind(filters.to)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;

    Ok(Envelope::paged(
        rows.into_iter()
            .map(|row| AuditLogEntry {
                id: row.0,
                center_id: row.1,
                actor_user_id: row.2,
                actor_email: row.3,
                actor_full_name: row.4,
                action: row.5,
                entity: row.6,
                entity_id: row.7,
                metadata: serde_json::from_str(&row.8).unwrap_or_else(|_| serde_json::json!({})),
                created_at: row.9,
            })
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/admin/audit-logs/export` — the same scope and filters as
/// the list, as a synchronous CSV download (newest first, capped at
/// `AUDIT_LOG_EXPORT_MAX_ROWS` rows; `x-audit-export-truncated` reports
/// whether older rows were left out). Exporting is itself audited
/// (`admin.audit_logs_exported` with row count, truncation flag and the
/// filters used) and the export event is written after the rows are
/// read, so it never appears inside its own file; if the audit write
/// fails the download fails closed instead of leaving an untracked copy
/// of the log.
#[utoipa::path(
    get,
    path = "/api/v1/admin/audit-logs/export",
    tag = "admin",
    description = "Audit log entries in scope as a CSV download, newest first, capped at 10000 rows. Requires permission audit-logs:read; the export itself is audit-logged.",
    params(ExportAuditLogsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "CSV document (UTF-8 with BOM); x-audit-export-rows and x-audit-export-truncated headers report the row count and truncation", content_type = "text/csv", body = String), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn export_audit_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ExportAuditLogsQuery>,
) -> Result<Response, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "audit-logs:read").await?;
    let filters = parse_audit_log_filters(
        query.action.as_deref(),
        query.entity.as_deref(),
        query.actor_user_id.as_deref(),
        query.from.as_deref(),
        query.to.as_deref(),
    )?;

    // A malformed actor id matches nothing, exactly like the list.
    let mut rows = match &filters {
        Some(filters) => {
            sqlx::query_as::<_, AuditLogRow>(sqlx::AssertSqlSafe(format!(
                "SELECT {AUDIT_LOG_COLUMNS} \
                 FROM audit_logs a LEFT JOIN users u ON u.id = a.actor_user_id \
                 {AUDIT_LOG_FILTER} ORDER BY a.created_at DESC, a.id DESC LIMIT $7"
            )))
            .bind(caller.center_id())
            .bind(filters.action)
            .bind(filters.entity)
            .bind(filters.actor_user_id)
            .bind(filters.from)
            .bind(filters.to)
            .bind(AUDIT_LOG_EXPORT_MAX_ROWS + 1)
            .fetch_all(&state.pool)
            .await?
        }
        None => Vec::new(),
    };
    let truncated = i64::try_from(rows.len()).unwrap_or(i64::MAX) > AUDIT_LOG_EXPORT_MAX_ROWS;
    if truncated {
        rows.truncate(usize::try_from(AUDIT_LOG_EXPORT_MAX_ROWS).unwrap_or(usize::MAX));
    }
    let exported_rows = rows.len();

    let metadata = serde_json::json!({
        "rows": exported_rows,
        "truncated": truncated,
        "action": filters.as_ref().and_then(|f| f.action),
        "entity": filters.as_ref().and_then(|f| f.entity),
        "actorUserId": filters.as_ref().and_then(|f| f.actor_user_id),
        "from": filters.as_ref().and_then(|f| f.from),
        "to": filters.as_ref().and_then(|f| f.to),
    });
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, 'admin.audit_logs_exported', 'audit_log', NULL, $3::jsonb)",
    )
    .bind(caller.center_id())
    .bind(caller.user_id())
    .bind(metadata.to_string())
    .execute(&state.pool)
    .await?;

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/csv; charset=utf-8")
        .header(
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"audit-logs.csv\"",
        )
        .header("x-audit-export-rows", exported_rows.to_string())
        .header(
            "x-audit-export-truncated",
            if truncated { "true" } else { "false" },
        )
        .body(axum::body::Body::from(render_audit_log_csv(&rows)))
        .map_err(|_| ApiError::internal())
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListUserSessionsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminUserSession {
    pub id: String,
    pub device_type: String,
    /// `active`, `expired` or `revoked`, derived server-side so clients
    /// never compare timestamps themselves.
    pub status: &'static str,
    pub created_at: String,
    pub expires_at: String,
    pub revoked_at: Option<String>,
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "revoked/expired flags come straight from the session row; revoked wins"
)]
fn session_status(revoked: bool, expired: bool) -> &'static str {
    if revoked {
        "revoked"
    } else if expired {
        "expired"
    } else {
        "active"
    }
}

/// `GET /api/v1/admin/users/{id}/sessions` — the account's device sessions,
/// newest first. Refresh-token hashes never leave the server. A user from
/// another center answers `USER_NOT_FOUND` like a missing one.
#[utoipa::path(
    get,
    path = "/api/v1/admin/users/{id}/sessions",
    tag = "admin",
    description = "Device sessions of an account in scope. Requires permission users:read.",
    params(("id" = String, Path, description = "Resource id (UUID)"), ListUserSessionsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of sessions with meta", body = Envelope<Vec<AdminUserSession>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_user_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<String>,
    Query(query): Query<ListUserSessionsQuery>,
) -> Result<Json<Envelope<Vec<AdminUserSession>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "users:read").await?;
    load_scoped_user(&state.pool, caller.center_id(), &user_id).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total =
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sessions WHERE user_id = $1::uuid")
            .bind(&user_id)
            .fetch_one(&state.pool)
            .await?;
    // id, device_type, revoked, expired, created_at, expires_at, revoked_at
    let rows = sqlx::query_as::<_, (String, String, bool, bool, String, String, Option<String>)>(
        "SELECT id::text, device_type, revoked_at IS NOT NULL, \
                expires_at <= now(), created_at::text, expires_at::text, \
                revoked_at::text \
         FROM sessions WHERE user_id = $1::uuid \
         ORDER BY created_at DESC, id DESC LIMIT $2 OFFSET $3",
    )
    .bind(&user_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;

    Ok(Envelope::paged(
        rows.into_iter()
            .map(|row| AdminUserSession {
                id: row.0,
                device_type: row.1,
                status: session_status(row.2, row.3),
                created_at: row.4,
                expires_at: row.5,
                revoked_at: row.6,
            })
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// Relationships a parent-student link may record (architecture,
/// `parent_students`): father, mother, guardian, or another verified
/// relationship. Stored as stable English codes; clients localize them.
const LINK_RELATIONSHIPS: [&str; 4] = ["father", "mother", "guardian", "other"];

/// One request links one parent to a bounded batch of students (siblings),
/// so a single call can never fan out into an unbounded write.
const MAX_STUDENTS_PER_LINK_REQUEST: usize = 20;

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LinkStudentRequest {
    pub parent_user_id: String,
    pub student_user_ids: Vec<String>,
    pub relationship: String,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParentStudentLink {
    pub id: String,
    pub student_user_id: String,
    pub relationship: String,
    /// False when the active link already existed: re-linking the same
    /// pair is idempotent and returns the existing row unchanged.
    pub created: bool,
    pub created_at: String,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LinkStudentResponse {
    pub parent_user_id: String,
    pub links: Vec<ParentStudentLink>,
}

/// Validates and normalizes a link request before any database work:
/// well-formed ids (malformed answers `USER_NOT_FOUND`, like an unknown
/// or out-of-scope account), a non-empty de-duplicated student batch
/// within the cap, the parent never among the students, and a known
/// relationship code.
fn normalize_link_request(
    request: &LinkStudentRequest,
) -> Result<(String, Vec<String>, &'static str), ApiError> {
    let parent_user_id = request.parent_user_id.trim().to_string();
    if uuid::Uuid::parse_str(&parent_user_id).is_err() {
        return Err(user_not_found());
    }
    let relationship = LINK_RELATIONSHIPS
        .iter()
        .find(|code| **code == request.relationship.trim().to_lowercase())
        .copied()
        .ok_or_else(|| {
            ApiError::validation("Relationship must be one of father, mother, guardian or other.")
        })?;
    let mut student_user_ids: Vec<String> = Vec::new();
    for value in &request.student_user_ids {
        let student_user_id = value.trim().to_string();
        if uuid::Uuid::parse_str(&student_user_id).is_err() {
            return Err(user_not_found());
        }
        if !student_user_ids.contains(&student_user_id) {
            student_user_ids.push(student_user_id);
        }
    }
    if student_user_ids.is_empty() {
        return Err(ApiError::validation(
            "At least one student account is required.",
        ));
    }
    if student_user_ids.len() > MAX_STUDENTS_PER_LINK_REQUEST {
        return Err(ApiError::validation(
            "Too many student accounts in one request.",
        ));
    }
    if student_user_ids.contains(&parent_user_id) {
        return Err(ApiError::validation(
            "A parent account cannot be linked to itself.",
        ));
    }
    Ok((parent_user_id, student_user_ids, relationship))
}

/// `POST /api/v1/admin/parents/link-student` — staff link one PARENT
/// account to one or more STUDENT accounts after verifying the
/// relationship (security rules: staff confirmation is one approved
/// verification path). Parent and students must belong to the caller's
/// center scope and to the same center as each other; accounts outside
/// the scope answer `USER_NOT_FOUND`. Linking an already-linked pair is
/// idempotent (`created: false`, existing row returned, relationship
/// unchanged). New links and their audit rows commit in one transaction.
#[utoipa::path(
    post,
    path = "/api/v1/admin/parents/link-student",
    tag = "admin",
    description = "Link one parent account to up to 20 student accounts, idempotently. Requires permission parents:link-student.",
    request_body = LinkStudentRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<LinkStudentResponse>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn link_parent_student(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<LinkStudentRequest>,
) -> Result<Json<Envelope<LinkStudentResponse>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "parents:link-student").await?;
    let (parent_user_id, student_user_ids, relationship) = normalize_link_request(&request)?;

    let parent = load_scoped_user(&state.pool, caller.center_id(), &parent_user_id).await?;
    if !parent.roles.iter().any(|role| role == "PARENT") {
        return Err(ApiError::validation(
            "The parent account must hold the PARENT role.",
        ));
    }
    let mut students = Vec::with_capacity(student_user_ids.len());
    for student_user_id in &student_user_ids {
        let student = load_scoped_user(&state.pool, caller.center_id(), student_user_id).await?;
        // A platform-level caller (no center) still may not link accounts
        // across centers: the link is center-scoped data.
        if student.center_id != parent.center_id {
            return Err(user_not_found());
        }
        if !student.roles.iter().any(|role| role == "STUDENT") {
            return Err(ApiError::validation(
                "Each linked account must hold the STUDENT role.",
            ));
        }
        students.push(student);
    }

    let mut tx = state.pool.begin().await?;
    let mut links = Vec::with_capacity(students.len());
    for student in &students {
        let inserted = sqlx::query_as::<_, (String, String)>(
            "INSERT INTO parent_student_links \
                 (center_id, parent_user_id, student_user_id, relationship, created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid, $5::uuid) \
             ON CONFLICT (parent_user_id, student_user_id) WHERE deleted_at IS NULL \
             DO NOTHING \
             RETURNING id::text, created_at::text",
        )
        .bind(parent.center_id.as_deref())
        .bind(&parent_user_id)
        .bind(&student.id)
        .bind(relationship)
        .bind(caller.user_id())
        .fetch_optional(&mut *tx)
        .await?;
        let (id, created_at, created) = if let Some((id, created_at)) = inserted {
            (id, created_at, true)
        } else {
            let (id, existing_relationship, created_at) =
                sqlx::query_as::<_, (String, String, String)>(
                    "SELECT id::text, relationship, created_at::text \
                     FROM parent_student_links \
                     WHERE parent_user_id = $1::uuid \
                       AND student_user_id = $2::uuid AND deleted_at IS NULL",
                )
                .bind(&parent_user_id)
                .bind(&student.id)
                .fetch_one(&mut *tx)
                .await?;
            links.push(ParentStudentLink {
                id,
                student_user_id: student.id.clone(),
                relationship: existing_relationship,
                created: false,
                created_at,
            });
            continue;
        };
        let metadata = serde_json::json!({
            "parentUserId": parent_user_id,
            "studentUserId": student.id,
            "relationship": relationship,
        })
        .to_string();
        sqlx::query(
            "INSERT INTO audit_logs \
                 (center_id, actor_user_id, action, entity, entity_id, metadata) \
             VALUES ($1::uuid, $2::uuid, 'admin.parent_student_linked', \
                     'parent_student_link', $3, $4::jsonb)",
        )
        .bind(parent.center_id.as_deref())
        .bind(caller.user_id())
        .bind(&id)
        .bind(&metadata)
        .execute(&mut *tx)
        .await?;
        links.push(ParentStudentLink {
            id,
            student_user_id: student.id.clone(),
            relationship: relationship.to_string(),
            created,
            created_at,
        });
    }
    tx.commit().await?;

    Ok(Envelope::ok(LinkStudentResponse {
        parent_user_id,
        links,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_admin_role_is_never_assignable_from_center_admin() {
        assert!(ensure_assignable_roles(&["TEACHER".to_string()]).is_ok());
        let error =
            ensure_assignable_roles(&["SUPER_ADMIN".to_string(), "PLATFORM_ADMIN".to_string()])
                .unwrap_err();
        assert_eq!(error.code, "PERMISSION_DENIED");
    }

    #[test]
    fn pagination_defaults_to_twenty_and_caps_at_one_hundred() {
        assert_eq!(normalize_pagination(None, None), (1, 20));
        assert_eq!(normalize_pagination(Some(0), Some(500)), (1, 100));
        assert_eq!(normalize_pagination(Some(3), Some(50)), (3, 50));
    }

    #[test]
    fn session_status_prefers_revoked_over_expired() {
        assert_eq!(session_status(false, false), "active");
        assert_eq!(session_status(false, true), "expired");
        assert_eq!(session_status(true, true), "revoked");
    }

    #[test]
    fn blank_filters_mean_no_filter() {
        assert_eq!(clean_filter(None), None);
        assert_eq!(clean_filter(Some("  ")), None);
        assert_eq!(
            clean_filter(Some(" admin.user_locked ")),
            Some("admin.user_locked")
        );
    }

    #[test]
    fn audit_day_validation_accepts_real_days_only() {
        for valid in ["2026-12-18", "2024-02-29", "2000-02-29", "2026-01-31"] {
            assert!(is_valid_audit_day(valid), "{valid}");
        }
        for invalid in [
            "2026-02-29",
            "1900-02-29",
            "2026-04-31",
            "2026-13-01",
            "2026-00-10",
            "2026-12-00",
            "2026-12-32",
            "18-12-2026",
            "2026/12/18",
            "2026-1-8",
            "2026-12-18T00:00:00",
            "",
        ] {
            assert!(!is_valid_audit_day(invalid), "{invalid}");
        }
    }

    #[test]
    fn audit_filters_reject_bad_ranges_and_match_nothing_on_bad_actor() {
        let reversed =
            parse_audit_log_filters(None, None, None, Some("2026-12-18"), Some("2026-12-01"));
        assert_eq!(reversed.err().map(|e| e.code), Some("VALIDATION_FAILED"));
        let malformed = parse_audit_log_filters(None, None, None, Some("18/12/2026"), None);
        assert_eq!(malformed.err().map(|e| e.code), Some("VALIDATION_FAILED"));
        // A malformed actor id matches nothing instead of erroring.
        assert!(
            parse_audit_log_filters(None, None, Some("not-a-uuid"), None, None)
                .unwrap()
                .is_none()
        );
        let ok = parse_audit_log_filters(
            Some(" admin.user_locked "),
            None,
            None,
            Some("2026-12-01"),
            Some("2026-12-18"),
        )
        .unwrap()
        .expect("valid filters");
        assert_eq!(ok.action, Some("admin.user_locked"));
        assert_eq!(ok.from, Some("2026-12-01"));
        assert_eq!(ok.to, Some("2026-12-18"));
    }

    #[test]
    fn audit_csv_cells_quote_and_neutralize_formulas() {
        assert_eq!(audit_csv_cell("plain"), "plain");
        assert_eq!(audit_csv_cell("a,b"), "\"a,b\"");
        assert_eq!(audit_csv_cell("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(audit_csv_cell("line1\nline2"), "\"line1\nline2\"");
        for formula in ["=2+2", "+2+2", "-2+2", "@SUM(A1)", "  =2+2", "\t=2+2"] {
            assert!(
                audit_csv_cell(formula).starts_with('\''),
                "{formula} must be neutralized"
            );
        }
    }

    #[test]
    fn audit_csv_document_has_bom_header_and_crlf_rows() {
        let rows = vec![(
            7_i64,
            Some("center-1".to_string()),
            None,
            Some("admin@example.com".to_string()),
            Some("Nguyễn Văn A".to_string()),
            "admin.user_locked".to_string(),
            "user".to_string(),
            Some("user-1".to_string()),
            "{\"reason\":\"x,y\"}".to_string(),
            "2026-12-18 10:00:00+07".to_string(),
        )];
        let csv = render_audit_log_csv(&rows);
        assert!(csv.starts_with("\u{feff}ID,Thời gian,"), "{csv}");
        assert!(csv.contains("\r\n7,2026-12-18 10:00:00+07,center-1,,admin@example.com,"));
        assert!(
            csv.contains("\"{\"\"reason\"\":\"\"x,y\"\"}\"\r\n"),
            "{csv}"
        );
        // An empty export is still a valid header-only document.
        assert_eq!(render_audit_log_csv(&[]).matches("\r\n").count(), 1);
    }

    #[test]
    fn email_is_normalized_and_validated() {
        assert_eq!(
            normalize_email("  Student@Example.COM ").unwrap(),
            "student@example.com"
        );
        for invalid in [
            "",
            "no-at-sign",
            "a@localhost",
            "@example.com",
            "a b@example.com",
        ] {
            assert!(normalize_email(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn create_student_request_ignores_password_and_roles() {
        // The DTO allowlist is email + fullName only: a client-supplied
        // password, role list or center id must never reach the handler.
        let request: CreateStudentRequest = serde_json::from_value(serde_json::json!({
            "email": "student@example.com",
            "fullName": "Nguyen Van A",
            "password": "AdminChosen123",
            "roles": ["SUPER_ADMIN"],
            "centerId": "11111111-1111-4111-8111-111111111111",
        }))
        .unwrap();
        assert_eq!(request.email, "student@example.com");
        assert_eq!(request.full_name, "Nguyen Van A");
    }

    #[test]
    fn create_student_response_flattens_user_with_invite_fields() {
        let response = CreateStudentResponse {
            user: AdminUser {
                id: "user-1".to_string(),
                email: "student@example.com".to_string(),
                full_name: "Nguyen Van A".to_string(),
                center_id: Some("center-1".to_string()),
                status: "active".to_string(),
                roles: vec!["STUDENT".to_string()],
                must_change_password: true,
                created_at: "2026-12-16 16:00:00+07".to_string(),
            },
            activation_code: "plain-code".to_string(),
            expires_at: "2026-12-18 16:00:00+07".to_string(),
        };
        let value = serde_json::to_value(response).unwrap();
        assert_eq!(value["id"], "user-1");
        assert_eq!(value["roles"][0], "STUDENT");
        assert_eq!(value["mustChangePassword"], true);
        assert_eq!(value["activationCode"], "plain-code");
        assert_eq!(value["expiresAt"], "2026-12-18 16:00:00+07");
        assert!(value.get("user").is_none());
    }

    #[test]
    fn admin_cannot_reset_own_password_here() {
        assert!(ensure_not_self_reset("user-1", "user-1").is_err());
        assert!(ensure_not_self_reset("user-1", "user-2").is_ok());
    }

    #[test]
    fn role_codes_are_normalized_and_deduplicated() {
        let raw = vec![
            " teacher ".to_string(),
            "TEACHER".to_string(),
            String::new(),
            "ta".to_string(),
        ];
        assert_eq!(normalize_role_codes(&raw), vec!["TEACHER", "TA"]);
    }

    fn link_request(students: Vec<String>, relationship: &str) -> LinkStudentRequest {
        LinkStudentRequest {
            parent_user_id: "11111111-1111-4111-8111-111111111111".to_string(),
            student_user_ids: students,
            relationship: relationship.to_string(),
        }
    }

    #[test]
    fn link_request_deduplicates_students_and_normalizes_relationship() {
        let student = "22222222-2222-4222-8222-222222222222".to_string();
        let (parent, students, relationship) =
            normalize_link_request(&link_request(vec![student.clone(), student], " Mother "))
                .unwrap();
        assert_eq!(parent, "11111111-1111-4111-8111-111111111111");
        assert_eq!(students.len(), 1);
        assert_eq!(relationship, "mother");
    }

    #[test]
    fn link_request_rejects_empty_self_and_unknown_relationship() {
        assert!(normalize_link_request(&link_request(Vec::new(), "father")).is_err());
        let parent = "11111111-1111-4111-8111-111111111111".to_string();
        assert!(normalize_link_request(&link_request(vec![parent], "father")).is_err());
        let student = "22222222-2222-4222-8222-222222222222".to_string();
        assert!(normalize_link_request(&link_request(vec![student], "uncle")).is_err());
        assert!(
            normalize_link_request(&link_request(vec!["not-a-uuid".to_string()], "father"))
                .is_err()
        );
    }

    fn bulk_row(email: &str, full_name: &str) -> CreateStudentRequest {
        CreateStudentRequest {
            email: email.to_string(),
            full_name: full_name.to_string(),
        }
    }

    #[test]
    fn bulk_import_plan_flags_bad_rows_and_in_batch_duplicates() {
        let plans = plan_bulk_import(&[
            bulk_row(" An@Example.com ", "Nguyen Van An"),
            bulk_row("not-an-email", "Nguyen Van Be"),
            bulk_row("an@example.com", "Nguyen Van An Hai"),
            bulk_row("chi@example.com", "x"),
            bulk_row("dung@example.com", "Nguyen Van Dung"),
        ])
        .unwrap();
        assert!(
            matches!(&plans[0], BulkImportRowPlan::Valid { email, .. } if email == "an@example.com")
        );
        assert!(
            matches!(&plans[1], BulkImportRowPlan::Failed { error_code, .. } if *error_code == "INVALID_EMAIL_FORMAT")
        );
        assert!(
            matches!(&plans[2], BulkImportRowPlan::Failed { error_code, .. } if *error_code == "EMAIL_ALREADY_EXISTS")
        );
        assert!(
            matches!(&plans[3], BulkImportRowPlan::Failed { error_code, .. } if *error_code == "VALIDATION_FAILED")
        );
        assert!(matches!(&plans[4], BulkImportRowPlan::Valid { .. }));
    }

    #[test]
    fn bulk_import_plan_rejects_empty_and_over_cap_batches() {
        assert!(plan_bulk_import(&[]).is_err());
        let rows: Vec<_> = (0..=MAX_STUDENTS_PER_BULK_IMPORT)
            .map(|i| bulk_row(&format!("student{i}@example.com"), "Nguyen Van A"))
            .collect();
        assert!(plan_bulk_import(&rows).is_err());
    }

    #[test]
    fn bulk_import_row_result_omits_empty_fields() {
        let failed = BulkImportRowResult {
            row: 2,
            email: "an@example.com".to_string(),
            status: "failed",
            user_id: None,
            activation_code: None,
            expires_at: None,
            error_code: Some("EMAIL_ALREADY_EXISTS"),
        };
        let value = serde_json::to_value(failed).unwrap();
        assert_eq!(value["row"], 2);
        assert_eq!(value["errorCode"], "EMAIL_ALREADY_EXISTS");
        assert!(value.get("activationCode").is_none());
        assert!(value.get("userId").is_none());
    }
}
