//! HTTP handlers for authentication: login, refresh-token rotation,
//! logout and the current-user profile (API specification, section 2.1).
//!
//! Handlers stay thin: password and token rules live in `password` and
//! `token`, device-session rules in `service`. Login failures always return
//! the same `INVALID_CREDENTIALS` error and cost the same Argon2 work,
//! whether the account is unknown, ambiguous across centers, or the
//! password is wrong, so the endpoint cannot be used to probe accounts.

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::app::AppState;
use crate::http::{ApiError, Envelope};
use crate::modules::auth::password;
use crate::modules::auth::service::DeviceType;
use crate::modules::auth::token::{self, AccessClaims, TokenError};

/// Login request body. `centerSlug` is optional while the platform runs a
/// single center; it becomes required in practice once the same email
/// exists in several centers, because such a login is ambiguous and is
/// rejected like a wrong password instead of guessing a center.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
    pub device_type: String,
    pub center_slug: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshRequest {
    pub refresh_token: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    pub id: String,
    pub email: String,
    pub full_name: String,
    pub center_id: Option<String>,
    pub roles: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: &'static str,
    /// Access-token lifetime in seconds.
    pub expires_in: u64,
    pub user: UserProfile,
}

/// Row shape shared by the user lookups: id, center_id, email, full_name,
/// status, password_hash.
type UserRow = (String, Option<String>, String, String, String, String);

fn invalid_credentials() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "INVALID_CREDENTIALS",
        "Invalid email or password.",
    )
}

async fn load_roles(pool: &sqlx::PgPool, user_id: &str) -> Result<Vec<String>, ApiError> {
    let roles = sqlx::query_scalar::<_, String>(
        "SELECT r.code FROM roles r \
         JOIN user_roles ur ON ur.role_id = r.id \
         WHERE ur.user_id = $1::uuid ORDER BY r.code",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(roles)
}

async fn audit(
    pool: &sqlx::PgPool,
    center_id: Option<&str>,
    actor_user_id: &str,
    action: &str,
    entity_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, $3, 'session', $4)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(entity_id)
    .execute(pool)
    .await?;
    Ok(())
}

fn profile(user: &UserRow, roles: Vec<String>) -> UserProfile {
    UserProfile {
        id: user.0.clone(),
        email: user.2.clone(),
        full_name: user.3.clone(),
        center_id: user.1.clone(),
        roles,
    }
}

fn token_response(
    state: &AppState,
    user: &UserRow,
    roles: Vec<String>,
    session_id: &str,
    refresh_token: String,
) -> Result<TokenResponse, ApiError> {
    let access_token = token::issue_access_token(
        &state.config.jwt_signing_key,
        &user.0,
        user.1.as_deref(),
        session_id,
        roles.clone(),
        state.config.access_token_ttl_minutes,
    )
    .map_err(|error| {
        tracing::error!(%error, "cannot issue access token");
        ApiError::internal()
    })?;
    Ok(TokenResponse {
        access_token,
        refresh_token,
        token_type: "Bearer",
        expires_in: state.config.access_token_ttl_minutes * 60,
        user: profile(user, roles),
    })
}

/// `POST /api/v1/auth/login`
pub async fn login(
    State(state): State<AppState>,
    Json(request): Json<LoginRequest>,
) -> Result<Json<Envelope<TokenResponse>>, ApiError> {
    let email = request.email.trim().to_lowercase();
    if !email.contains('@') || request.password.is_empty() {
        return Err(ApiError::validation("Email and password are required."));
    }
    let device_type = DeviceType::parse(&request.device_type)
        .ok_or_else(|| ApiError::validation("deviceType must be mobile, tablet or pc."))?;

    let users = sqlx::query_as::<_, UserRow>(
        "SELECT u.id::text, u.center_id::text, u.email, u.full_name, u.status, u.password_hash \
         FROM users u LEFT JOIN centers c ON c.id = u.center_id \
         WHERE lower(u.email) = $1 AND ($2::text IS NULL OR c.slug = $2) \
         LIMIT 2",
    )
    .bind(&email)
    .bind(request.center_slug.as_deref())
    .fetch_all(&state.pool)
    .await?;

    // Unknown or ambiguous (same email in several centers, no centerSlug):
    // burn the same Argon2 work as a real check, then fail identically.
    if users.len() != 1 {
        let password_attempt = request.password.clone();
        let _ =
            tokio::task::spawn_blocking(move || password::verify_against_dummy(&password_attempt))
                .await;
        return Err(invalid_credentials());
    }
    let user = &users[0];

    let password_attempt = request.password.clone();
    let stored_hash = user.5.clone();
    let password_ok = tokio::task::spawn_blocking(move || {
        password::verify_password(&password_attempt, &stored_hash)
    })
    .await
    .unwrap_or(false);
    if !password_ok {
        return Err(invalid_credentials());
    }
    if user.4 != "active" {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "ACCOUNT_INACTIVE",
            "Account is not active.",
        ));
    }

    // One concurrent session per device type: a new login revokes the
    // previous session of the same type (mobile 1, tablet 1, pc 1).
    sqlx::query(
        "UPDATE sessions SET revoked_at = now() \
         WHERE user_id = $1::uuid AND device_type = $2 AND revoked_at IS NULL",
    )
    .bind(&user.0)
    .bind(device_type.as_str())
    .execute(&state.pool)
    .await?;

    let refresh_token = token::generate_refresh_token();
    let refresh_hash =
        token::hash_refresh_token(&state.config.refresh_token_pepper, &refresh_token);
    let session_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO sessions (user_id, device_type, refresh_token_hash, expires_at) \
         VALUES ($1::uuid, $2, $3, now() + make_interval(days => $4)) \
         RETURNING id::text",
    )
    .bind(&user.0)
    .bind(device_type.as_str())
    .bind(&refresh_hash)
    .bind(state.config.refresh_token_ttl_days)
    .fetch_one(&state.pool)
    .await?;

    audit(
        &state.pool,
        user.1.as_deref(),
        &user.0,
        "auth.login",
        &session_id,
    )
    .await?;
    let roles = load_roles(&state.pool, &user.0).await?;
    Ok(Envelope::ok(token_response(
        &state,
        user,
        roles,
        &session_id,
        refresh_token,
    )?))
}

/// `POST /api/v1/auth/refresh` — rotates the refresh token: the presented
/// token stops working, a new pair is issued. Presenting an already
/// rotated-out token is treated as theft: every session of the user is
/// revoked and the event is audit-logged.
pub async fn refresh(
    State(state): State<AppState>,
    Json(request): Json<RefreshRequest>,
) -> Result<Json<Envelope<TokenResponse>>, ApiError> {
    if request.refresh_token.trim().is_empty() {
        return Err(ApiError::validation("refreshToken is required."));
    }
    let presented_hash = token::hash_refresh_token(
        &state.config.refresh_token_pepper,
        request.refresh_token.trim(),
    );

    // session id, user id, revoked, expired, matched the previous hash
    let session = sqlx::query_as::<_, (String, String, bool, bool, bool)>(
        "SELECT id::text, user_id::text, revoked_at IS NOT NULL, \
                expires_at <= now(), previous_refresh_token_hash = $1 \
         FROM sessions \
         WHERE refresh_token_hash = $1 OR previous_refresh_token_hash = $1 \
         LIMIT 1",
    )
    .bind(&presented_hash)
    .fetch_optional(&state.pool)
    .await?;

    let invalid_refresh = || {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "REFRESH_TOKEN_INVALID",
            "Refresh token is invalid or expired.",
        )
    };
    let Some((session_id, user_id, revoked, expired, matched_previous)) = session else {
        return Err(invalid_refresh());
    };

    if matched_previous {
        sqlx::query(
            "UPDATE sessions SET revoked_at = now() \
             WHERE user_id = $1::uuid AND revoked_at IS NULL",
        )
        .bind(&user_id)
        .execute(&state.pool)
        .await?;
        let center_id = sqlx::query_scalar::<_, Option<String>>(
            "SELECT center_id::text FROM users WHERE id = $1::uuid",
        )
        .bind(&user_id)
        .fetch_one(&state.pool)
        .await?;
        audit(
            &state.pool,
            center_id.as_deref(),
            &user_id,
            "auth.refresh_token_reused",
            &session_id,
        )
        .await?;
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "REFRESH_TOKEN_REUSED",
            "Refresh token was already rotated; all sessions were revoked.",
        ));
    }
    if revoked || expired {
        return Err(invalid_refresh());
    }

    let user = sqlx::query_as::<_, UserRow>(
        "SELECT id::text, center_id::text, email, full_name, status, password_hash \
         FROM users WHERE id = $1::uuid",
    )
    .bind(&user_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(invalid_refresh)?;
    if user.4 != "active" {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "ACCOUNT_INACTIVE",
            "Account is not active.",
        ));
    }

    let refresh_token = token::generate_refresh_token();
    let refresh_hash =
        token::hash_refresh_token(&state.config.refresh_token_pepper, &refresh_token);
    // Conditional update: only rotate if the presented token is still the
    // current one, so two concurrent refreshes cannot both succeed.
    let rotated = sqlx::query(
        "UPDATE sessions \
         SET previous_refresh_token_hash = refresh_token_hash, \
             refresh_token_hash = $2, \
             expires_at = now() + make_interval(days => $3) \
         WHERE id = $1::uuid AND refresh_token_hash = $4 AND revoked_at IS NULL",
    )
    .bind(&session_id)
    .bind(&refresh_hash)
    .bind(state.config.refresh_token_ttl_days)
    .bind(&presented_hash)
    .execute(&state.pool)
    .await?;
    if rotated.rows_affected() != 1 {
        return Err(invalid_refresh());
    }

    let roles = load_roles(&state.pool, &user.0).await?;
    Ok(Envelope::ok(token_response(
        &state,
        &user,
        roles,
        &session_id,
        refresh_token,
    )?))
}

/// Extracts and verifies the `Authorization: Bearer <access-token>` header.
fn authenticate(state: &AppState, headers: &HeaderMap) -> Result<AccessClaims, ApiError> {
    let header_value = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "AUTHENTICATION_REQUIRED",
                "Authentication is required.",
            )
        })?;
    let token_value = header_value.strip_prefix("Bearer ").ok_or_else(|| {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "ACCESS_TOKEN_INVALID",
            "Access token is invalid.",
        )
    })?;
    token::verify_access_token(&state.config.jwt_signing_key, token_value.trim()).map_err(|error| {
        match error {
            TokenError::Expired => ApiError::new(
                StatusCode::UNAUTHORIZED,
                "ACCESS_TOKEN_EXPIRED",
                "Access token has expired.",
            ),
            TokenError::Invalid => ApiError::new(
                StatusCode::UNAUTHORIZED,
                "ACCESS_TOKEN_INVALID",
                "Access token is invalid.",
            ),
        }
    })
}

/// `POST /api/v1/auth/logout` — revokes the session behind the access
/// token server-side, not just on the client.
pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let claims = authenticate(&state, &headers)?;
    sqlx::query(
        "UPDATE sessions SET revoked_at = now() \
         WHERE id = $1::uuid AND user_id = $2::uuid AND revoked_at IS NULL",
    )
    .bind(&claims.sid)
    .bind(&claims.sub)
    .execute(&state.pool)
    .await?;
    audit(
        &state.pool,
        claims.center_id.as_deref(),
        &claims.sub,
        "auth.logout",
        &claims.sid,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/auth/me`
pub async fn me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<UserProfile>>, ApiError> {
    let claims = authenticate(&state, &headers)?;
    let user = sqlx::query_as::<_, UserRow>(
        "SELECT id::text, center_id::text, email, full_name, status, password_hash \
         FROM users WHERE id = $1::uuid",
    )
    .bind(&claims.sub)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "ACCESS_TOKEN_INVALID",
            "Access token is invalid.",
        )
    })?;
    if user.4 != "active" {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "ACCOUNT_INACTIVE",
            "Account is not active.",
        ));
    }
    let roles = load_roles(&state.pool, &user.0).await?;
    Ok(Envelope::ok(profile(&user, roles)))
}
