//! HTTP handlers for admin user management: list, create, role assignment
//! and lock/unlock (API specification, section 2.14). Every handler first
//! requires its RBAC permission; conditional grants for non-SUPER_ADMIN
//! roles land with campus/class scope enforcement, so for now only
//! SUPER_ADMIN passes these checks in practice.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::app::AppState;
use crate::http::{ApiError, Envelope, PageMeta};
use crate::modules::auth::handler::{audit, validate_full_name};
use crate::modules::auth::{password, rbac};

/// Account statuses an admin may set. Locking also revokes every session
/// (RBAC matrix: `users:update-status`); unlocking never resurrects old
/// sessions, the user signs in again.
const SETTABLE_STATUSES: [&str; 2] = ["active", "locked"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListUsersQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub search: Option<String>,
    pub status: Option<String>,
    pub role: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateUserRequest {
    pub email: String,
    pub full_name: String,
    pub password: String,
    #[serde(default)]
    pub roles: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRolesRequest {
    pub roles: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatusRequest {
    pub status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetPasswordRequest {
    pub new_password: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminUser {
    pub id: String,
    pub email: String,
    pub full_name: String,
    pub center_id: Option<String>,
    pub status: String,
    pub roles: Vec<String>,
    /// True while an admin-set temporary password awaits replacement by
    /// the account owner at the next sign-in.
    pub must_change_password: bool,
    pub created_at: String,
}

/// id, email, full_name, center_id, status, created_at, roles (comma
/// list), must_change_password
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

fn user_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "USER_NOT_FOUND",
        "User was not found.",
    )
}

/// Normalizes pagination per the API conventions: page from 1, perPage
/// defaults to 20 and is capped at 100 (admin tables default to 20 rows).
fn normalize_pagination(page: Option<i64>, per_page: Option<i64>) -> (i64, i64) {
    let page = page.unwrap_or(1).max(1);
    let per_page = per_page.unwrap_or(20).clamp(1, 100);
    (page, per_page)
}

fn page_meta(page: i64, per_page: i64, total: i64) -> PageMeta {
    PageMeta {
        page,
        per_page,
        total,
        total_pages: if total == 0 {
            0
        } else {
            (total + per_page - 1) / per_page
        },
    }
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
async fn resolve_role_ids(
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
pub async fn create_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateUserRequest>,
) -> Result<(StatusCode, Json<Envelope<AdminUser>>), ApiError> {
    let caller = rbac::require_permission(&state, &headers, "users:create").await?;
    let email = request.email.trim().to_lowercase();
    let email_valid = email.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty() && domain.contains('.') && !email.contains(char::is_whitespace)
    });
    if !email_valid {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_EMAIL_FORMAT",
            "Email address is not valid.",
        ));
    }
    let full_name = validate_full_name(&request.full_name)?;
    password::validate_new_password(&request.password, &email, &full_name).map_err(|reason| {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "PASSWORD_TOO_WEAK",
            reason,
        )
    })?;
    let role_codes = normalize_role_codes(&request.roles);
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListAuditLogsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub action: Option<String>,
    pub entity: Option<String>,
    pub actor_user_id: Option<String>,
}

#[derive(Serialize)]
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

/// id, center_id, actor_user_id, actor email, actor name, action, entity,
/// entity_id, metadata, created_at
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

/// `GET /api/v1/admin/audit-logs` — newest first, paginated, filterable by
/// action, entity and actor. Scope filtering happens before counting, so
/// `total` never leaks another center's activity; platform-level rows
/// (center_id NULL) are visible only to a caller without a center. The
/// ACADEMIC_MANAGER conditional grant (◐, training logs in scope) lands
/// with campus/class scope enforcement; until then only SUPER_ADMIN holds
/// `audit-logs:read` in practice.
pub async fn list_audit_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListAuditLogsQuery>,
) -> Result<Json<Envelope<Vec<AuditLogEntry>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "audit-logs:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let action = clean_filter(query.action.as_deref());
    let entity = clean_filter(query.entity.as_deref());
    // A malformed actor id matches nothing instead of erroring, mirroring
    // how an unknown filter value behaves.
    let actor_filter = clean_filter(query.actor_user_id.as_deref());
    if actor_filter.is_some_and(|value| uuid::Uuid::parse_str(value).is_err()) {
        return Ok(Envelope::paged(Vec::new(), page_meta(page, per_page, 0)));
    }
    let actor_user_id = actor_filter;

    let filter = "WHERE ($1::uuid IS NULL OR a.center_id = $1::uuid) \
         AND ($2::text IS NULL OR a.action = $2) \
         AND ($3::text IS NULL OR a.entity = $3) \
         AND ($4::uuid IS NULL OR a.actor_user_id = $4::uuid)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM audit_logs a {filter}"
    )))
    .bind(caller.center_id())
    .bind(action)
    .bind(entity)
    .bind(actor_user_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query_as::<_, AuditLogRow>(sqlx::AssertSqlSafe(format!(
        "SELECT a.id, a.center_id::text, a.actor_user_id::text, \
                u.email, u.full_name, a.action, a.entity, a.entity_id, \
                a.metadata::text, a.created_at::text \
         FROM audit_logs a LEFT JOIN users u ON u.id = a.actor_user_id \
         {filter} ORDER BY a.created_at DESC, a.id DESC LIMIT $5 OFFSET $6"
    )))
    .bind(caller.center_id())
    .bind(action)
    .bind(entity)
    .bind(actor_user_id)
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListUserSessionsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Serialize)]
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
