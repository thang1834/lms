//! HTTP handlers for authentication: registration with OTP
//! verification, login (with the TOTP two-factor second step),
//! account activation,
//! forgot/reset password, refresh-token rotation, logout, the
//! current-user profile, password change and per-device session
//! listing/revocation (API specification, section 2.1).
//!
//! Handlers stay thin: password and token rules live in `password` and
//! `token`, device-session rules in `service`. Login failures always return
//! the same `INVALID_CREDENTIALS` error and cost the same Argon2 work,
//! whether the account is unknown, ambiguous across centers, or the
//! password is wrong, so the endpoint cannot be used to probe accounts.

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::anti_abuse::handler as anti_abuse;
use crate::modules::auth::password;
use crate::modules::auth::service::{self, DeviceType};
use crate::modules::auth::token::{self, AccessClaims, TokenError};
use crate::modules::auth::totp;

/// Login request body. `centerSlug` is optional while the platform runs a
/// single center; it becomes required in practice once the same email
/// exists in several centers, because such a login is ambiguous and is
/// rejected like a wrong password instead of guessing a center.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
    pub device_type: String,
    pub center_slug: Option<String>,
    /// Solved CAPTCHA challenge (feature 102), sent only
    /// after `CAPTCHA_REQUIRED`/`CAPTCHA_INVALID`: the id
    /// from `POST /api/v1/auth/captcha/challenge` plus the
    /// typed answer. Absent while no challenge is required.
    pub captcha_challenge_id: Option<String>,
    pub captcha_answer: Option<String>,
}

/// Self-registration request body. `role` may only pick `student`
/// (default) or `parent`; staff roles are admin-assigned and any other
/// value is refused. `centerSlug` follows the login rule. Extra fields
/// (a center id, a status, a role list) are outside this allowlist and
/// ignored, never mass-assigned.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegisterRequest {
    pub email: String,
    pub full_name: String,
    pub password: String,
    pub role: Option<String>,
    pub center_slug: Option<String>,
    /// Solved CAPTCHA challenge (feature 102), sent only
    /// when the center requires one for registration.
    pub captcha_challenge_id: Option<String>,
    pub captcha_answer: Option<String>,
}

/// OTP verification request body: the registering email, the 6-digit
/// code from the delivery channel, and `centerSlug` under the login
/// rule when the same email is pending in several centers.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VerifyOtpRequest {
    pub email: String,
    #[serde(alias = "otp")]
    pub code: String,
    pub center_slug: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RefreshRequest {
    pub refresh_token: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActivateRequest {
    /// One-time activation code from the admin invite.
    pub code: String,
    pub new_password: String,
}

/// Forgot-password request body. `centerSlug` follows the login rule:
/// optional with a single center, required in practice when the same
/// email exists in several centers, because an ambiguous request issues
/// no code instead of guessing a center.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForgotPasswordRequest {
    pub email: String,
    pub center_slug: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResetPasswordRequest {
    /// One-time reset code delivered to the account owner.
    pub code: String,
    pub new_password: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

/// Profile fields the account owner may change directly. Email changes go
/// through the OTP verification flow (`verify-otp`), so email is not
/// accepted here.
/// Two-factor setup request body: enrolling an authenticator app is a
/// sensitive operation, so the current password is re-proven even
/// though the caller already holds an access token (security rules,
/// section 3.3).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TwoFactorSetupRequest {
    pub current_password: String,
}

/// Two-factor setup response: the secret and provisioning URI are shown
/// exactly once, to the authenticated owner, so the authenticator app
/// can be enrolled; only the encrypted secret is stored.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TwoFactorSetupResponse {
    pub secret: String,
    pub otpauth_uri: String,
    pub digits: u32,
    pub period_seconds: u64,
}

/// Two-factor confirmation request body: a current code from the newly
/// enrolled authenticator app, proving possession before enforcement.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TwoFactorConfirmRequest {
    pub code: String,
}

/// Two-factor disable request body: both the current password and a
/// current authenticator code (security rules, section 3.3).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TwoFactorDisableRequest {
    pub current_password: String,
    pub code: String,
}

/// Second-step sign-in request body: the short-lived challenge token
/// from the `TWO_FACTOR_REQUIRED` login answer plus the authenticator
/// code. The device type was fixed when the password was proven, so it
/// cannot be swapped between steps.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TwoFactorVerifyRequest {
    pub challenge_token: String,
    pub code: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProfileRequest {
    pub full_name: String,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    pub id: String,
    pub email: String,
    pub full_name: String,
    pub center_id: Option<String>,
    pub roles: Vec<String>,
    /// True after an admin password reset: the client must send the user
    /// to change-password before anything else, and permission-gated
    /// endpoints refuse with `PASSWORD_CHANGE_REQUIRED` until then.
    pub must_change_password: bool,
    /// True when TOTP two-factor authentication is enabled, so clients
    /// can offer disable instead of setup without probing endpoints.
    pub two_factor_enabled: bool,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: &'static str,
    /// Access-token lifetime in seconds.
    pub expires_in: u64,
    pub user: UserProfile,
}

/// Row shape shared by the user lookups: id, `center_id`, email, `full_name`,
/// status, `password_hash`, `must_change_password`.
pub(crate) type UserRow = (String, Option<String>, String, String, String, String, bool);

/// Refuses work other than signing in, viewing the profile, changing the
/// password and signing out while an admin-set temporary password is still
/// in place, so a leaked temporary password cannot be used as a full
/// credential.
pub(crate) fn ensure_password_changed(user: &UserRow) -> Result<(), ApiError> {
    if user.6 {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "PASSWORD_CHANGE_REQUIRED",
            "Password must be changed before continuing.",
        ));
    }
    Ok(())
}

fn invalid_credentials() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "INVALID_CREDENTIALS",
        "Invalid email or password.",
    )
}

/// Seconds until the attempted identity may try again, when it is
/// currently locked. Keyed by email + center slug (migration 0004), so an
/// unknown email locks exactly like a real account.
async fn login_retry_after_seconds(
    pool: &sqlx::PgPool,
    email: &str,
    center_slug: &str,
) -> Result<Option<u64>, ApiError> {
    let retry_after = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT ceil(extract(epoch FROM locked_until - now()))::bigint \
         FROM login_throttles \
         WHERE email = $1 AND center_slug = $2 AND locked_until > now()",
    )
    .bind(email)
    .bind(center_slug)
    .fetch_optional(pool)
    .await?;
    Ok(retry_after
        .flatten()
        .map(|seconds| seconds.max(1).cast_unsigned()))
}

/// Atomically counts one failed login and engages the lock at the
/// configured threshold. Failures older than the lockout window (or a
/// lock that already expired) restart the count, and attempts made while
/// locked never reach this function, so an attacker cannot extend a
/// victim's lock indefinitely. Returns whether this failure engaged it.
async fn record_login_failure(
    state: &AppState,
    email: &str,
    center_slug: &str,
) -> Result<bool, ApiError> {
    let max_attempts = state.config.login_max_failed_attempts.cast_signed();
    let lockout_minutes = state.config.login_lockout_minutes.cast_signed();
    let (failed_attempts, locked) = sqlx::query_as::<_, (i32, bool)>(
        "INSERT INTO login_throttles \
             (email, center_slug, failed_attempts, locked_until, last_failed_at) \
         VALUES ($1, $2, 1, \
                 CASE WHEN 1 >= $3 \
                      THEN now() + make_interval(mins => $4) END, \
                 now()) \
         ON CONFLICT (email, center_slug) DO UPDATE SET \
             failed_attempts = CASE \
                 WHEN (login_throttles.locked_until IS NOT NULL \
                       AND login_throttles.locked_until <= now()) \
                      OR login_throttles.last_failed_at \
                         < now() - make_interval(mins => $4) \
                 THEN 1 \
                 ELSE login_throttles.failed_attempts + 1 END, \
             locked_until = CASE \
                 WHEN (CASE \
                     WHEN (login_throttles.locked_until IS NOT NULL \
                           AND login_throttles.locked_until <= now()) \
                          OR login_throttles.last_failed_at \
                             < now() - make_interval(mins => $4) \
                     THEN 1 \
                     ELSE login_throttles.failed_attempts + 1 END) >= $3 \
                 THEN now() + make_interval(mins => $4) \
                 ELSE login_throttles.locked_until END, \
             last_failed_at = now() \
         RETURNING failed_attempts, \
                   locked_until IS NOT NULL AND locked_until > now()",
    )
    .bind(email)
    .bind(center_slug)
    .bind(max_attempts)
    .bind(lockout_minutes)
    .fetch_one(&state.pool)
    .await?;
    Ok(locked && service::lock_triggered(failed_attempts, state.config.login_max_failed_attempts))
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

pub(crate) async fn audit(
    pool: &sqlx::PgPool,
    center_id: Option<&str>,
    actor_user_id: &str,
    action: &str,
    entity: &str,
    entity_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .execute(pool)
    .await?;
    Ok(())
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "two_factor_enabled mirrors the stored account flag verbatim"
)]
fn profile(user: &UserRow, roles: Vec<String>, two_factor_enabled: bool) -> UserProfile {
    UserProfile {
        id: user.0.clone(),
        email: user.2.clone(),
        full_name: user.3.clone(),
        center_id: user.1.clone(),
        roles,
        must_change_password: user.6,
        two_factor_enabled,
    }
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "two_factor_enabled mirrors the stored account flag verbatim"
)]
fn token_response(
    state: &AppState,
    user: &UserRow,
    roles: Vec<String>,
    session_id: &str,
    refresh_token: String,
    two_factor_enabled: bool,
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
        user: profile(user, roles, two_factor_enabled),
    })
}

/// Second-step challenge lifetime in minutes: long enough to open the
/// authenticator app, short enough that a leaked challenge token is
/// nearly useless.
const TWO_FACTOR_CHALLENGE_TTL_MINUTES: i32 = 5;
/// Wrong codes allowed against one challenge before it is revoked; a
/// 6-digit code has too little entropy to guess against unbounded.
const TWO_FACTOR_MAX_ATTEMPTS: i32 = 5;

fn two_factor_invalid() -> ApiError {
    // One answer for a wrong, expired, replayed or malformed code and
    // for a dead challenge, so the second step cannot probe which part
    // failed (API error codes: TWO_FACTOR_INVALID).
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "TWO_FACTOR_INVALID",
        "Two-factor code is invalid or has expired.",
    )
}

/// Pending ciphertext, active ciphertext, last accepted counter.
type TwoFactorRow = (Option<String>, Option<String>, Option<i64>);

async fn load_two_factor(
    pool: &sqlx::PgPool,
    user_id: &str,
) -> Result<Option<TwoFactorRow>, ApiError> {
    let row = sqlx::query_as::<_, TwoFactorRow>(
        "SELECT pending_secret_ciphertext, secret_ciphertext, last_used_counter \
         FROM user_two_factor WHERE user_id = $1::uuid",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

/// Verifies a submitted code against an encrypted stored secret.
/// Returns the matched counter for replay bookkeeping, or `None` for
/// every failure shape (wrong/replayed/malformed code, unreadable
/// secret) so callers answer uniformly.
fn verify_totp_code(
    state: &AppState,
    user_id: &str,
    secret_ciphertext: &str,
    code: &str,
    last_used_counter: Option<i64>,
) -> Option<i64> {
    let secret = totp::decrypt_secret(
        &state.config.totp_encryption_key,
        user_id,
        secret_ciphertext,
    )
    .map_err(|error| {
        // Server-side detail only: the client still sees the generic
        // two-factor failure, never key or storage information.
        tracing::error!(%error, "cannot read stored TOTP secret");
    })
    .ok()?;
    totp::verify_code(&secret, code.trim(), totp::now_seconds(), last_used_counter)
}

/// Re-proves the current password for a sensitive self-service
/// operation, off the async runtime like every Argon2 check.
async fn verify_current_password(user: &UserRow, attempt: &str) -> bool {
    let attempt = attempt.to_string();
    let stored_hash = user.5.clone();
    tokio::task::spawn_blocking(move || password::verify_password(&attempt, &stored_hash))
        .await
        .unwrap_or(false)
}

fn current_password_incorrect() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "CURRENT_PASSWORD_INCORRECT",
        "Current password is incorrect.",
    )
}

/// Issues a device session and the token pair for a fully authenticated
/// user: the previous session of the same device type is revoked
/// (mobile 1, tablet 1, pc 1), the new refresh token is stored hashed,
/// and the sign-in is audit-logged. Shared by password login and the
/// two-factor second step so both enforce identical session rules.
async fn issue_session(
    state: &AppState,
    user: &UserRow,
    device_type: DeviceType,
) -> Result<TokenResponse, ApiError> {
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
        "session",
        &session_id,
    )
    .await?;
    let roles = load_roles(&state.pool, &user.0).await?;
    let two_factor_enabled = matches!(
        load_two_factor(&state.pool, &user.0).await?,
        Some((_, Some(_), _))
    );
    token_response(
        state,
        user,
        roles,
        &session_id,
        refresh_token,
        two_factor_enabled,
    )
}

/// `POST /api/v1/auth/login`
#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    tag = "auth",
    description = "Sign in with email and password. Accounts with two-factor authentication enabled answer 401 TWO_FACTOR_REQUIRED with a short-lived challenge token in error details instead of a session. Ambiguous center or wrong credentials answer INVALID_CREDENTIALS; repeated failures answer ACCOUNT_LOCKED with Retry-After. When the center anti-abuse policy enables CAPTCHA (feature 102), an identity with repeated recent failures must also solve a challenge (captchaChallengeId + captchaAnswer from POST /api/v1/auth/captcha/challenge) or answers CAPTCHA_REQUIRED/CAPTCHA_INVALID without counting as a login failure.",
    request_body = LoginRequest,
    responses((status = 200, description = "Session tokens and profile", body = Envelope<TokenResponse>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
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
    let center_slug = service::normalize_center_slug(request.center_slug.as_deref());

    // Temporary lockout after repeated failures (security rules, section
    // 10): checked before any password work, keyed by the attempted
    // identity so unknown emails behave identically to real accounts.
    if let Some(retry_after) = login_retry_after_seconds(&state.pool, &email, &center_slug).await? {
        return Err(ApiError::too_many_requests(
            "ACCOUNT_LOCKED",
            "Too many failed login attempts. Try again later.",
            retry_after,
        ));
    }

    // Abnormal-login CAPTCHA (feature 102): only when the
    // center policy enables it and this attempted identity
    // already failed repeatedly; keyed by the attempted
    // identity like the lockout, so unknown emails are
    // challenged identically and nothing leaks. A missing or
    // wrong answer never counts as a login failure.
    anti_abuse::enforce_captcha(
        &state,
        "login",
        &email,
        &center_slug,
        request.captcha_challenge_id.as_deref(),
        request.captcha_answer.as_deref(),
    )
    .await?;

    // Center status rides along so a locked tenant (feature 91) is
    // refused after the password proof, like an inactive account:
    // wrong passwords still answer INVALID_CREDENTIALS and reveal
    // nothing about the tenant state.
    let users = sqlx::query_as::<
        _,
        (
            String,
            Option<String>,
            String,
            String,
            String,
            String,
            bool,
            Option<String>,
        ),
    >(
        "SELECT u.id::text, u.center_id::text, u.email, u.full_name, u.status, \
                u.password_hash, u.must_change_password, c.status \
         FROM users u LEFT JOIN centers c ON c.id = u.center_id \
         WHERE lower(u.email) = $1 AND ($2 = '' OR c.slug = $2) \
         LIMIT 2",
    )
    .bind(&email)
    .bind(&center_slug)
    .fetch_all(&state.pool)
    .await?;

    // Unknown or ambiguous (same email in several centers, no centerSlug):
    // burn the same Argon2 work as a real check, then fail identically.
    if users.len() != 1 {
        let password_attempt = request.password.clone();
        let _ =
            tokio::task::spawn_blocking(move || password::verify_against_dummy(&password_attempt))
                .await;
        record_login_failure(&state, &email, &center_slug).await?;
        return Err(invalid_credentials());
    }
    let row = &users[0];
    let user: &UserRow = &(
        row.0.clone(),
        row.1.clone(),
        row.2.clone(),
        row.3.clone(),
        row.4.clone(),
        row.5.clone(),
        row.6,
    );
    let center_status = &row.7;

    let password_attempt = request.password.clone();
    let stored_hash = user.5.clone();
    let password_ok = tokio::task::spawn_blocking(move || {
        password::verify_password(&password_attempt, &stored_hash)
    })
    .await
    .unwrap_or(false);
    if !password_ok {
        let lock_engaged = record_login_failure(&state, &email, &center_slug).await?;
        // Best-effort audit of the failure (security rules, section 8):
        // an audit write problem must not turn a 401 into a 500 or leak
        // that the account exists through a different response.
        let _ = audit(
            &state.pool,
            user.1.as_deref(),
            &user.0,
            if lock_engaged {
                "auth.login_locked"
            } else {
                "auth.login_failed"
            },
            "user",
            &user.0,
        )
        .await;
        return Err(invalid_credentials());
    }
    // Correct password: clear the failure counter even if the account
    // then turns out inactive, so only guessing is throttled.
    sqlx::query("DELETE FROM login_throttles WHERE email = $1 AND center_slug = $2")
        .bind(&email)
        .bind(&center_slug)
        .execute(&state.pool)
        .await?;
    if user.4 != "active" {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "ACCOUNT_INACTIVE",
            "Account is not active.",
        ));
    }
    if center_status.as_deref() == Some("locked") {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "CENTER_LOCKED",
            "This center is currently locked. Please contact the platform operator.",
        ));
    }

    // Two-factor accounts stop here: a correct password alone issues
    // no session, only a short-lived, single-use challenge for the
    // authenticator code (security rules, section 3.3: the second step
    // cannot be bypassed by calling later endpoints directly, because
    // no access token exists until it completes).
    if let Some((_, Some(_), _)) = load_two_factor(&state.pool, &user.0).await? {
        let challenge_token = token::generate_one_time_code();
        let challenge_hash = token::hash_one_time_code(
            &state.config.refresh_token_pepper,
            "two-factor-challenge",
            &challenge_token,
        );
        let mut tx = state.pool.begin().await?;
        // A fresh password proof supersedes earlier unused challenges,
        // so at most one second step is live per account.
        sqlx::query(
            "UPDATE two_factor_challenges SET revoked_at = now() \
             WHERE user_id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL",
        )
        .bind(&user.0)
        .execute(&mut *tx)
        .await?;
        let challenge_id = sqlx::query_scalar::<_, String>(
            "INSERT INTO two_factor_challenges \
                 (user_id, device_type, challenge_hash, expires_at) \
             VALUES ($1::uuid, $2, $3, now() + make_interval(mins => $4)) \
             RETURNING id::text",
        )
        .bind(&user.0)
        .bind(device_type.as_str())
        .bind(&challenge_hash)
        .bind(TWO_FACTOR_CHALLENGE_TTL_MINUTES)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO audit_logs \
                 (center_id, actor_user_id, action, entity, entity_id) \
             VALUES ($1::uuid, $2::uuid, 'auth.two_factor_challenge_issued', 'user', $3)",
        )
        .bind(user.1.as_deref())
        .bind(&user.0)
        .bind(&challenge_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        let mut error = ApiError::new(
            StatusCode::UNAUTHORIZED,
            "TWO_FACTOR_REQUIRED",
            "Two-factor authentication is required.",
        );
        error.details = Some(serde_json::json!({
            "challengeToken": challenge_token,
            "expiresInSeconds": TWO_FACTOR_CHALLENGE_TTL_MINUTES * 60,
        }));
        return Err(error);
    }

    Ok(Envelope::ok(
        issue_session(&state, user, device_type).await?,
    ))
}

/// `POST /api/v1/auth/refresh` — rotates the refresh token: the presented
/// token stops working, a new pair is issued. Presenting an already
/// rotated-out token is treated as theft: every session of the user is
/// revoked and the event is audit-logged.
#[utoipa::path(
    post,
    path = "/api/v1/auth/refresh",
    tag = "auth",
    description = "Rotate the refresh token and issue a new access token. Reusing a rotated token revokes every session.",
    request_body = RefreshRequest,
    responses((status = 200, description = "Rotated session tokens", body = Envelope<TokenResponse>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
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
            "session",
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
        "SELECT id::text, center_id::text, email, full_name, status, password_hash, \
                must_change_password \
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
    let two_factor_enabled = matches!(
        load_two_factor(&state.pool, &user.0).await?,
        Some((_, Some(_), _))
    );
    Ok(Envelope::ok(token_response(
        &state,
        &user,
        roles,
        &session_id,
        refresh_token,
        two_factor_enabled,
    )?))
}

/// Extracts and verifies the `Authorization: Bearer <access-token>` header.
pub(crate) fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<AccessClaims, ApiError> {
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
#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    tag = "auth",
    description = "Revoke the current device session.",
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Signed out"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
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
        "session",
        &claims.sid,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Loads the account behind a verified access token and rejects inactive
/// accounts, shared by every authenticated auth endpoint.
pub(crate) async fn load_current_user(
    state: &AppState,
    claims: &AccessClaims,
) -> Result<UserRow, ApiError> {
    let user = sqlx::query_as::<_, UserRow>(
        "SELECT id::text, center_id::text, email, full_name, status, password_hash, \
                must_change_password \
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
    Ok(user)
}

/// `GET /api/v1/auth/me`
#[utoipa::path(
    get,
    path = "/api/v1/auth/me",
    tag = "auth",
    description = "Current account profile, roles and account flags.",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<UserProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<UserProfile>>, ApiError> {
    let claims = authenticate(&state, &headers)?;
    let user = load_current_user(&state, &claims).await?;
    let roles = load_roles(&state.pool, &user.0).await?;
    let two_factor_enabled = matches!(
        load_two_factor(&state.pool, &user.0).await?,
        Some((_, Some(_), _))
    );
    Ok(Envelope::ok(profile(&user, roles, two_factor_enabled)))
}

/// Normalizes and validates a display name per the shared validation
/// rules: 2-100 characters, keeps Vietnamese diacritics, must contain a
/// letter, no control characters, surrounding/repeated whitespace trimmed.
pub(crate) fn validate_full_name(raw: &str) -> Result<String, ApiError> {
    if raw.chars().any(char::is_control) {
        return Err(ApiError::validation(
            "fullName contains invalid characters.",
        ));
    }
    let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let length = normalized.chars().count();
    if !(2..=100).contains(&length) || !normalized.chars().any(char::is_alphabetic) {
        return Err(ApiError::validation(
            "fullName must be 2-100 characters and contain a letter.",
        ));
    }
    Ok(normalized)
}

/// `PUT /api/v1/auth/me` — updates the owner's own profile. Only
/// `fullName` is self-service for now; changing the login email requires
/// OTP verification of the new address (separate slice).
#[utoipa::path(
    put,
    path = "/api/v1/auth/me",
    tag = "auth",
    description = "Update the display name of the current account.",
    request_body = UpdateProfileRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<UserProfile>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_me(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpdateProfileRequest>,
) -> Result<Json<Envelope<UserProfile>>, ApiError> {
    let claims = authenticate(&state, &headers)?;
    let mut user = load_current_user(&state, &claims).await?;
    ensure_password_changed(&user)?;
    let full_name = validate_full_name(&request.full_name)?;
    sqlx::query("UPDATE users SET full_name = $2 WHERE id = $1::uuid")
        .bind(&user.0)
        .bind(&full_name)
        .execute(&state.pool)
        .await?;
    audit(
        &state.pool,
        user.1.as_deref(),
        &user.0,
        "auth.profile_updated",
        "user",
        &user.0,
    )
    .await?;
    user.3 = full_name;
    let roles = load_roles(&state.pool, &user.0).await?;
    let two_factor_enabled = matches!(
        load_two_factor(&state.pool, &user.0).await?,
        Some((_, Some(_), _))
    );
    Ok(Envelope::ok(profile(&user, roles, two_factor_enabled)))
}

/// `POST /api/v1/auth/change-password` — the signed-in user proves the
/// current password, then every session is revoked (security rules,
/// section 3.2: revoke all sessions on password change), including the
/// current device, so the client must sign in again with the new password.
#[utoipa::path(
    post,
    path = "/api/v1/auth/change-password",
    tag = "auth",
    description = "Change the password after proving the current one; other sessions are revoked.",
    request_body = ChangePasswordRequest,
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Password changed"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn change_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ChangePasswordRequest>,
) -> Result<StatusCode, ApiError> {
    let claims = authenticate(&state, &headers)?;
    let user = load_current_user(&state, &claims).await?;

    let current_attempt = request.current_password.clone();
    let stored_hash = user.5.clone();
    let current_ok = tokio::task::spawn_blocking(move || {
        password::verify_password(&current_attempt, &stored_hash)
    })
    .await
    .unwrap_or(false);
    if !current_ok {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "CURRENT_PASSWORD_INCORRECT",
            "Current password is incorrect.",
        ));
    }
    if request.new_password == request.current_password {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "PASSWORD_TOO_WEAK",
            "New password must differ from the current password.",
        ));
    }
    password::validate_new_password(&request.new_password, &user.2, &user.3).map_err(|reason| {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "PASSWORD_TOO_WEAK",
            reason,
        )
    })?;

    let new_password = request.new_password.clone();
    let new_hash = tokio::task::spawn_blocking(move || password::hash_password(&new_password))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|error| {
            tracing::error!(%error, "cannot hash new password");
            ApiError::internal()
        })?;
    sqlx::query(
        "UPDATE users SET password_hash = $2, must_change_password = false \
         WHERE id = $1::uuid",
    )
    .bind(&user.0)
    .bind(&new_hash)
    .execute(&state.pool)
    .await?;
    sqlx::query(
        "UPDATE sessions SET revoked_at = now() \
         WHERE user_id = $1::uuid AND revoked_at IS NULL",
    )
    .bind(&user.0)
    .execute(&state.pool)
    .await?;
    audit(
        &state.pool,
        user.1.as_deref(),
        &user.0,
        "auth.password_changed",
        "user",
        &user.0,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn activation_code_invalid() -> ApiError {
    // One answer for a wrong, expired, revoked or already-used code, and
    // for a locked account, so the endpoint cannot probe account state
    // (API error codes: ACTIVATION_CODE_INVALID).
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "ACTIVATION_CODE_INVALID",
        "Activation code is invalid or has expired.",
    )
}

/// `POST /api/v1/auth/activate` — the account owner trades a one-time
/// invite code for their own first password. The code is consumed
/// atomically in the same transaction that sets the password, clears any
/// forced-change flag, revokes every existing session and clears the
/// login-failure counter, so a replayed or raced code can never set a
/// second password. A weak new password is refused before consumption,
/// leaving the code usable for a corrected retry.
#[utoipa::path(
    post,
    path = "/api/v1/auth/activate",
    tag = "auth",
    description = "Set the first password with a one-time admin invite activation code.",
    request_body = ActivateRequest,
    responses((status = 204, description = "Account activated"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn activate(
    State(state): State<AppState>,
    Json(request): Json<ActivateRequest>,
) -> Result<StatusCode, ApiError> {
    let code = request.code.trim();
    if code.is_empty() {
        return Err(activation_code_invalid());
    }
    let code_hash = token::hash_one_time_code(&state.config.refresh_token_pepper, "invite", code);
    // invite id, user id, center id, email, full name, current password hash
    let invite = sqlx::query_as::<_, (String, String, Option<String>, String, String, String)>(
        "SELECT i.id::text, u.id::text, u.center_id::text, u.email, \
                u.full_name, u.password_hash \
         FROM account_invites i JOIN users u ON u.id = i.user_id \
         WHERE i.code_hash = $1 AND i.used_at IS NULL \
           AND i.revoked_at IS NULL AND i.expires_at > now() \
           AND u.status = 'active'",
    )
    .bind(&code_hash)
    .fetch_optional(&state.pool)
    .await?;
    let Some((invite_id, user_id, center_id, email, full_name, current_hash)) = invite else {
        return Err(activation_code_invalid());
    };

    password::validate_new_password(&request.new_password, &email, &full_name).map_err(
        |reason| {
            ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "PASSWORD_TOO_WEAK",
                reason,
            )
        },
    )?;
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
                tracing::error!(%error, "cannot hash activation password");
                ApiError::internal()
            })?;

    let mut tx = state.pool.begin().await?;
    let consumed = sqlx::query(
        "UPDATE account_invites SET used_at = now() \
         WHERE id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL \
           AND expires_at > now()",
    )
    .bind(&invite_id)
    .execute(&mut *tx)
    .await?;
    if consumed.rows_affected() == 0 {
        // Lost a race against a parallel activation or a re-invite.
        return Err(activation_code_invalid());
    }
    sqlx::query(
        "UPDATE users SET password_hash = $2, must_change_password = false \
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
    // A pending password-reset code is a parallel path to setting the
    // password; activation supersedes it, as it does a registration
    // OTP left over from before the account became active.
    sqlx::query(
        "UPDATE password_reset_codes SET revoked_at = now() \
         WHERE user_id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE registration_otp_codes SET revoked_at = now() \
         WHERE user_id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM login_throttles \
         WHERE email = lower($1) \
           AND (center_slug = '' \
                OR center_slug = COALESCE( \
                    (SELECT c.slug FROM centers c \
                     JOIN users u ON u.center_id = c.id \
                     WHERE u.id = $2::uuid), ''))",
    )
    .bind(&email)
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    audit(
        &state.pool,
        center_id.as_deref(),
        &user_id,
        "auth.account_activated",
        "user",
        &user_id,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Reset codes stay valid for 30 minutes: long enough for the owner to
/// open the delivery channel and type the code, short enough that a
/// leaked code ages out quickly (security rules: one-time codes expire
/// fast and are single-use).
const PASSWORD_RESET_TTL_MINUTES: i32 = 30;
/// Minimum gap between two reset-code issuances for one account, and the
/// hourly issuance cap. Both are enforced silently (see
/// `service::one_time_code_issue_allowed`).
const PASSWORD_RESET_MIN_INTERVAL_SECONDS: i64 = 60;
const PASSWORD_RESET_MAX_PER_HOUR: i64 = 5;

/// Delivery seam for the plain reset code. The email/Zalo OA channel
/// (ADR-0011) is not wired yet, so this intentionally sends nothing: the
/// code lifecycle (issue, hash-only storage, expiry, single use) is
/// complete, and the channel adapter plugs in here without changing the
/// endpoints. The plain code must never be returned by the public
/// forgot-password response (that would hand any caller the account),
/// and must never be logged or audit-logged.
fn deliver_password_reset_code(email: &str, code: &str, ttl_minutes: i32) {
    // TODO(notification channel): send `code` to the verified `email`
    // (and/or linked Zalo) via the channel adapter, stating the
    // `ttl_minutes` validity. Until then the request is audit-logged and
    // the owner falls back to the admin reset/invite flow.
    let _ = (email, code, ttl_minutes);
}

/// `POST /api/v1/auth/forgot-password` — requests a one-time reset code
/// for the account owner. Always answers the same generic `204`,
/// whether the email is unknown, ambiguous across centers, locked, or
/// throttled, so the endpoint cannot probe account existence (security
/// rules, section 3.1). A code is issued only for exactly one matching
/// active account, revoking every still-unused code first so at most
/// one code is live; only its peppered, purpose-bound hash is stored
/// and the plain code leaves solely through the delivery seam.
#[utoipa::path(
    post,
    path = "/api/v1/auth/forgot-password",
    tag = "auth",
    description = "Request a one-time password reset code. The answer never reveals whether the account exists.",
    request_body = ForgotPasswordRequest,
    responses((status = 204, description = "Reset request accepted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn forgot_password(
    State(state): State<AppState>,
    Json(request): Json<ForgotPasswordRequest>,
) -> Result<StatusCode, ApiError> {
    let email = request.email.trim().to_lowercase();
    let center_slug = service::normalize_center_slug(request.center_slug.as_deref());

    // user id, center id, status
    let users = sqlx::query_as::<_, (String, Option<String>, String)>(
        "SELECT u.id::text, u.center_id::text, u.status \
         FROM users u LEFT JOIN centers c ON c.id = u.center_id \
         WHERE lower(u.email) = $1 AND ($2 = '' OR c.slug = $2) \
         LIMIT 2",
    )
    .bind(&email)
    .bind(&center_slug)
    .fetch_all(&state.pool)
    .await?;
    if users.len() != 1 || users[0].2 != "active" {
        return Ok(StatusCode::NO_CONTENT);
    }
    let (user_id, center_id, _) = &users[0];

    // Per-account issuance throttle, counted from the codes table itself
    // so it needs no extra state and survives restarts.
    let (issued_last_hour, seconds_since_last_issue) = sqlx::query_as::<_, (i64, Option<i64>)>(
        "SELECT count(*) FILTER (WHERE created_at > now() - interval '1 hour'), \
                    extract(epoch FROM now() - max(created_at))::bigint \
             FROM password_reset_codes WHERE user_id = $1::uuid",
    )
    .bind(user_id)
    .fetch_one(&state.pool)
    .await?;
    if !service::one_time_code_issue_allowed(
        issued_last_hour,
        seconds_since_last_issue,
        PASSWORD_RESET_MIN_INTERVAL_SECONDS,
        PASSWORD_RESET_MAX_PER_HOUR,
    ) {
        return Ok(StatusCode::NO_CONTENT);
    }

    let code = token::generate_one_time_code();
    let code_hash =
        token::hash_one_time_code(&state.config.refresh_token_pepper, "password-reset", &code);
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE password_reset_codes SET revoked_at = now() \
         WHERE user_id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO password_reset_codes (user_id, code_hash, expires_at) \
         VALUES ($1::uuid, $2, now() + make_interval(mins => $3))",
    )
    .bind(user_id)
    .bind(&code_hash)
    .bind(PASSWORD_RESET_TTL_MINUTES)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    audit(
        &state.pool,
        center_id.as_deref(),
        user_id,
        "auth.password_reset_requested",
        "user",
        user_id,
    )
    .await?;
    deliver_password_reset_code(&email, &code, PASSWORD_RESET_TTL_MINUTES);
    Ok(StatusCode::NO_CONTENT)
}

fn password_reset_code_invalid() -> ApiError {
    // One answer for a wrong, expired, revoked or already-used code, and
    // for a locked account, so the endpoint cannot probe account state
    // (API error codes: PASSWORD_RESET_CODE_INVALID).
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "PASSWORD_RESET_CODE_INVALID",
        "Password reset code is invalid or has expired.",
    )
}

/// `POST /api/v1/auth/reset-password` — the account owner trades a
/// one-time reset code for a new password. The code is consumed
/// atomically in the same transaction that sets the password, clears any
/// forced-change flag, revokes every existing session and any other
/// pending one-time code (reset or activation invite), and clears the
/// login-failure counter, so a replayed or raced code can never set a
/// second password. A weak new password is refused before consumption,
/// leaving the code usable for a corrected retry.
#[utoipa::path(
    post,
    path = "/api/v1/auth/reset-password",
    tag = "auth",
    description = "Set a new password with the one-time reset code; all sessions are revoked.",
    request_body = ResetPasswordRequest,
    responses((status = 204, description = "Password reset"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reset_password(
    State(state): State<AppState>,
    Json(request): Json<ResetPasswordRequest>,
) -> Result<StatusCode, ApiError> {
    let code = request.code.trim();
    if code.is_empty() {
        return Err(password_reset_code_invalid());
    }
    let code_hash =
        token::hash_one_time_code(&state.config.refresh_token_pepper, "password-reset", code);
    // reset code id, user id, center id, email, full name, current password hash
    let reset = sqlx::query_as::<_, (String, String, Option<String>, String, String, String)>(
        "SELECT r.id::text, u.id::text, u.center_id::text, u.email, \
                u.full_name, u.password_hash \
         FROM password_reset_codes r JOIN users u ON u.id = r.user_id \
         WHERE r.code_hash = $1 AND r.used_at IS NULL \
           AND r.revoked_at IS NULL AND r.expires_at > now() \
           AND u.status = 'active'",
    )
    .bind(&code_hash)
    .fetch_optional(&state.pool)
    .await?;
    let Some((reset_id, user_id, center_id, email, full_name, current_hash)) = reset else {
        return Err(password_reset_code_invalid());
    };

    password::validate_new_password(&request.new_password, &email, &full_name).map_err(
        |reason| {
            ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "PASSWORD_TOO_WEAK",
                reason,
            )
        },
    )?;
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
    let consumed = sqlx::query(
        "UPDATE password_reset_codes SET used_at = now() \
         WHERE id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL \
           AND expires_at > now()",
    )
    .bind(&reset_id)
    .execute(&mut *tx)
    .await?;
    if consumed.rows_affected() == 0 {
        // Lost a race against a parallel reset or a fresh forgot request.
        return Err(password_reset_code_invalid());
    }
    sqlx::query(
        "UPDATE users SET password_hash = $2, must_change_password = false \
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
    // Any other pending one-time code (a raced reset code, an activation
    // invite) is a parallel path to setting the password; the completed
    // reset supersedes them all.
    sqlx::query(
        "UPDATE password_reset_codes SET revoked_at = now() \
         WHERE user_id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE account_invites SET revoked_at = now() \
         WHERE user_id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE registration_otp_codes SET revoked_at = now() \
         WHERE user_id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM login_throttles \
         WHERE email = lower($1) \
           AND (center_slug = '' \
                OR center_slug = COALESCE( \
                    (SELECT c.slug FROM centers c \
                     JOIN users u ON u.center_id = c.id \
                     WHERE u.id = $2::uuid), ''))",
    )
    .bind(&email)
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    audit(
        &state.pool,
        center_id.as_deref(),
        &user_id,
        "auth.password_reset",
        "user",
        &user_id,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Registration OTP codes stay valid for 10 minutes: a 6-digit code has
/// far less entropy than the 256-bit invite/reset codes, so it expires
/// faster and is revoked after a few wrong guesses (security rules:
/// one-time codes expire fast, are single-use and attempt-limited).
const REGISTRATION_OTP_TTL_MINUTES: i32 = 10;
/// Wrong guesses allowed against one registration OTP before it is
/// revoked; the owner then requests a fresh code by registering again.
const REGISTRATION_OTP_MAX_ATTEMPTS: i32 = 5;
/// Minimum gap between two registration OTP issuances for one account,
/// and the hourly issuance cap, enforced silently like the reset-code
/// throttle so the generic register response cannot probe existence.
const REGISTRATION_OTP_MIN_INTERVAL_SECONDS: i64 = 60;
const REGISTRATION_OTP_MAX_PER_HOUR: i64 = 5;

/// Account status between self-registration and OTP verification. Login
/// already refuses every non-`active` status with `ACCOUNT_INACTIVE`
/// (after the password check, so a wrong password still answers
/// `INVALID_CREDENTIALS`), and forgot-password/invite only serve
/// `active` accounts, so a pending account has no parallel path in.
const PENDING_VERIFICATION_STATUS: &str = "pending_verification";

/// Normalizes and validates an account email the same way for
/// registration and admin account creation, so every surface answers
/// `INVALID_EMAIL_FORMAT` identically (shared validation rules: trim,
/// lowercase, at most 254 characters).
pub(crate) fn normalize_email(raw: &str) -> Result<String, ApiError> {
    let email = raw.trim().to_lowercase();
    let valid = email.len() <= 254
        && !email.contains(char::is_whitespace)
        && !email.chars().any(char::is_control)
        && email.matches('@').count() == 1
        && email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        });
    if !valid {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_EMAIL_FORMAT",
            "Email address is not valid.",
        ));
    }
    Ok(email)
}

/// Resolves the center a self-registration belongs to. `centerSlug`
/// follows the login rule (optional while one center runs, required in
/// practice with several), except registration must land in a concrete
/// center: a self-registered account is never a platform account, so an
/// unknown slug or an ambiguous omission is a validation error naming
/// the field. Center slugs are public identifiers (website settings
/// resolve by slug), so this reveals nothing the login form does not.
async fn resolve_registration_center(
    pool: &sqlx::PgPool,
    center_slug: &str,
) -> Result<String, ApiError> {
    if center_slug.is_empty() {
        let centers = sqlx::query_scalar::<_, String>(
            "SELECT id::text FROM centers ORDER BY created_at, id LIMIT 2",
        )
        .fetch_all(pool)
        .await?;
        if let [only_center] = centers.as_slice() {
            return Ok(only_center.clone());
        }
        return Err(ApiError::validation(
            "centerSlug is required to choose a center.",
        ));
    }
    sqlx::query_scalar::<_, String>("SELECT id::text FROM centers WHERE slug = $1")
        .bind(center_slug)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| ApiError::validation("centerSlug is not valid."))
}

/// Resolves a self-service role code to the role row visible in the
/// registration center (center role preferred over the system role,
/// like admin role assignment). The seeded system roles guarantee a
/// row exists; a missing one is a server configuration error.
async fn resolve_self_service_role_id(
    pool: &sqlx::PgPool,
    center_id: &str,
    role_code: &str,
) -> Result<String, ApiError> {
    sqlx::query_scalar::<_, String>(
        "SELECT id::text FROM roles \
         WHERE code = $1 AND (center_id IS NULL OR center_id = $2::uuid) \
         ORDER BY center_id NULLS LAST LIMIT 1",
    )
    .bind(role_code)
    .bind(center_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| {
        tracing::error!(role_code, "self-service role is not seeded");
        ApiError::internal()
    })
}

/// Delivery seam for the plain registration OTP, mirroring the
/// password-reset seam: the email/Zalo OA channel (ADR-0011) is not
/// wired yet, so this intentionally sends nothing. The plain code must
/// never be returned by the public register response (that would let
/// any caller verify an address they do not own) and must never be
/// logged or audit-logged.
fn deliver_registration_otp(email: &str, code: &str, ttl_minutes: i32) {
    // TODO(notification channel): send `code` to the registering
    // `email` (and/or linked Zalo) via the channel adapter, stating the
    // `ttl_minutes` validity. Until then the request is audit-logged
    // and the account stays pending verification.
    let _ = (email, code, ttl_minutes);
}

/// The stored hash binds the code to one account and one purpose, so
/// the same 6 digits issued to two accounts (or reused by another
/// flow) never collide or cross over.
fn registration_otp_hash(state: &AppState, user_id: &str, code: &str) -> String {
    token::hash_one_time_code(
        &state.config.refresh_token_pepper,
        &format!("registration-otp:{user_id}"),
        code,
    )
}

/// Re-issues a registration OTP for an account still pending
/// verification (registering again is the resend path), revoking the
/// previous code so at most one is live. Issuance is throttled per
/// account and silently skipped when throttled, keeping the generic
/// register response indistinguishable; the plain code leaves only
/// through the delivery seam.
async fn reissue_registration_otp(
    state: &AppState,
    user_id: &str,
    center_id: &str,
    email: &str,
) -> Result<(), ApiError> {
    let (issued_last_hour, seconds_since_last_issue) = sqlx::query_as::<_, (i64, Option<i64>)>(
        "SELECT count(*) FILTER (WHERE created_at > now() - interval '1 hour'), \
                extract(epoch FROM now() - max(created_at))::bigint \
         FROM registration_otp_codes WHERE user_id = $1::uuid",
    )
    .bind(user_id)
    .fetch_one(&state.pool)
    .await?;
    if !service::one_time_code_issue_allowed(
        issued_last_hour,
        seconds_since_last_issue,
        REGISTRATION_OTP_MIN_INTERVAL_SECONDS,
        REGISTRATION_OTP_MAX_PER_HOUR,
    ) {
        return Ok(());
    }

    let code = token::generate_otp_code();
    let code_hash = registration_otp_hash(state, user_id, &code);
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE registration_otp_codes SET revoked_at = now() \
         WHERE user_id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO registration_otp_codes (user_id, code_hash, expires_at) \
         VALUES ($1::uuid, $2, now() + make_interval(mins => $3))",
    )
    .bind(user_id)
    .bind(&code_hash)
    .bind(REGISTRATION_OTP_TTL_MINUTES)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, 'auth.registration_otp_resent', 'user', $3)",
    )
    .bind(center_id)
    .bind(user_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    deliver_registration_otp(email, &code, REGISTRATION_OTP_TTL_MINUTES);
    Ok(())
}

/// `POST /api/v1/auth/register` — self-registration for students and
/// parents (API specification, section 2.1). The owner chooses their
/// password up front (same policy as every password change); the
/// account is created `pending_verification` with exactly the STUDENT
/// role (PARENT when `role: "parent"`; staff roles are never
/// client-chosen) and cannot sign in until `verify-otp` proves control
/// of the email. The response is the same generic `204` whether the
/// account was just created, was already pending (registering again
/// re-issues the OTP, throttled silently, without touching the stored
/// name/password — an unauthenticated caller must not be able to
/// change a pending account's password and then wait for the owner to
/// verify it), or already exists active/locked, so the endpoint
/// cannot probe account existence, mirroring forgot-password. Only
/// input-shape problems (email format, name, password policy, role,
/// center slug) answer distinctly, as they describe the request, not
/// an existing account.
#[utoipa::path(
    post,
    path = "/api/v1/auth/register",
    tag = "auth",
    description = "Self-register a student or parent account; a one-time OTP is issued through the delivery channel. The answer is identical whether the email is new or already registered. When the center anti-abuse policy requires a registration CAPTCHA (feature 102), solve a challenge from POST /api/v1/auth/captcha/challenge first and send captchaChallengeId + captchaAnswer, or the call answers CAPTCHA_REQUIRED/CAPTCHA_INVALID.",
    request_body = RegisterRequest,
    responses((status = 204, description = "Registration accepted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn register(
    State(state): State<AppState>,
    Json(request): Json<RegisterRequest>,
) -> Result<StatusCode, ApiError> {
    let email = normalize_email(&request.email)?;
    let full_name = validate_full_name(&request.full_name)?;
    let role_code = service::parse_self_service_role(request.role.as_deref())
        .ok_or_else(|| ApiError::validation("role must be student or parent."))?;
    password::validate_new_password(&request.password, &email, &full_name).map_err(|reason| {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "PASSWORD_TOO_WEAK",
            reason,
        )
    })?;
    let center_slug = service::normalize_center_slug(request.center_slug.as_deref());
    let center_id = resolve_registration_center(&state.pool, &center_slug).await?;

    // Registration CAPTCHA (feature 102): only when the
    // center policy opts in; checked before any account work
    // and identical for new and existing emails, so the
    // generic register answer still cannot probe existence.
    anti_abuse::enforce_captcha(
        &state,
        "register",
        &email,
        &center_slug,
        request.captcha_challenge_id.as_deref(),
        request.captcha_answer.as_deref(),
    )
    .await?;

    // Hash before the existence check so a duplicate registration costs
    // the same Argon2 work as a fresh one and timing cannot probe
    // whether the email is already registered in this center.
    let plain_password = request.password.clone();
    let password_hash =
        tokio::task::spawn_blocking(move || password::hash_password(&plain_password))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(|error| {
                tracing::error!(%error, "cannot hash registration password");
                ApiError::internal()
            })?;

    // user id, status
    let existing = sqlx::query_as::<_, (String, String)>(
        "SELECT id::text, status FROM users \
         WHERE lower(email) = $1 AND center_id = $2::uuid",
    )
    .bind(&email)
    .bind(&center_id)
    .fetch_optional(&state.pool)
    .await?;
    if let Some((user_id, status)) = existing {
        if status == PENDING_VERIFICATION_STATUS {
            reissue_registration_otp(&state, &user_id, &center_id, &email).await?;
        }
        return Ok(StatusCode::NO_CONTENT);
    }

    let role_id = resolve_self_service_role_id(&state.pool, &center_id, role_code).await?;
    let code = token::generate_otp_code();
    let mut tx = state.pool.begin().await?;
    let user_id = match sqlx::query_scalar::<_, String>(
        "INSERT INTO users \
             (center_id, email, password_hash, full_name, status, must_change_password) \
         VALUES ($1::uuid, $2, $3, $4, $5, false) RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&email)
    .bind(&password_hash)
    .bind(&full_name)
    .bind(PENDING_VERIFICATION_STATUS)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(user_id) => user_id,
        Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
            // Lost a race against a parallel registration of the same
            // email in this center: same generic answer, no second
            // account and no second code from this request.
            return Ok(StatusCode::NO_CONTENT);
        }
        Err(error) => return Err(ApiError::from(error)),
    };
    sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1::uuid, $2::uuid)")
        .bind(&user_id)
        .bind(&role_id)
        .execute(&mut *tx)
        .await?;
    let code_hash = registration_otp_hash(&state, &user_id, &code);
    sqlx::query(
        "INSERT INTO registration_otp_codes (user_id, code_hash, expires_at) \
         VALUES ($1::uuid, $2, now() + make_interval(mins => $3))",
    )
    .bind(&user_id)
    .bind(&code_hash)
    .bind(REGISTRATION_OTP_TTL_MINUTES)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, 'auth.registered', 'user', $3)",
    )
    .bind(&center_id)
    .bind(&user_id)
    .bind(&user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    deliver_registration_otp(&email, &code, REGISTRATION_OTP_TTL_MINUTES);
    Ok(StatusCode::NO_CONTENT)
}

fn otp_invalid() -> ApiError {
    // One answer for a wrong, expired, revoked or already-used code,
    // for an unknown/ambiguous email and for an account that is not
    // pending verification, so the endpoint cannot probe account state
    // (API error codes: OTP_INVALID). The attempt limit is enforced by
    // revoking the code, not by a distinct response that would confirm
    // a pending account exists.
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "OTP_INVALID",
        "Verification code is invalid or has expired.",
    )
}

/// `POST /api/v1/auth/verify-otp` — proves control of the registering
/// email and activates the pending account. The code is consumed
/// atomically in the same transaction that flips the status to
/// `active`, clears any forced-change flag, revokes every other
/// pending one-time code and clears the login-failure counter, so a
/// replayed or raced code can never verify twice. A wrong guess is
/// counted atomically against the live code and revokes it at the
/// attempt limit. Changing the contact email of an already active
/// account through this endpoint lands with the profile slice; for
/// now only registration verification is served.
#[utoipa::path(
    post,
    path = "/api/v1/auth/verify-otp",
    tag = "auth",
    description = "Verify the registration OTP and activate the account.",
    request_body = VerifyOtpRequest,
    responses((status = 204, description = "Account activated"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn verify_otp(
    State(state): State<AppState>,
    Json(request): Json<VerifyOtpRequest>,
) -> Result<StatusCode, ApiError> {
    let email = request.email.trim().to_lowercase();
    let code = request.code.trim();
    if !service::is_valid_otp_format(code) {
        return Err(otp_invalid());
    }
    let center_slug = service::normalize_center_slug(request.center_slug.as_deref());

    // user id, center id, status, email
    let users = sqlx::query_as::<_, (String, Option<String>, String, String)>(
        "SELECT u.id::text, u.center_id::text, u.status, u.email \
         FROM users u LEFT JOIN centers c ON c.id = u.center_id \
         WHERE lower(u.email) = $1 AND ($2 = '' OR c.slug = $2) \
         LIMIT 2",
    )
    .bind(&email)
    .bind(&center_slug)
    .fetch_all(&state.pool)
    .await?;
    if users.len() != 1 || users[0].2 != PENDING_VERIFICATION_STATUS {
        return Err(otp_invalid());
    }
    let (user_id, center_id, _, account_email) = &users[0];

    // otp id, stored code hash
    let otp = sqlx::query_as::<_, (String, String)>(
        "SELECT id::text, code_hash FROM registration_otp_codes \
         WHERE user_id = $1::uuid AND used_at IS NULL \
           AND revoked_at IS NULL AND expires_at > now() \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((otp_id, stored_hash)) = otp else {
        return Err(otp_invalid());
    };

    let candidate_hash = registration_otp_hash(&state, user_id, code);
    if !token::constant_time_eq(&candidate_hash, &stored_hash) {
        // Count the guess atomically and revoke at the limit, so
        // parallel guesses cannot slip past it (database rules:
        // one-time code attempts are counted atomically).
        sqlx::query(
            "UPDATE registration_otp_codes \
             SET attempt_count = attempt_count + 1, \
                 revoked_at = CASE \
                     WHEN attempt_count + 1 >= $2 THEN now() \
                     ELSE revoked_at END \
             WHERE id = $1::uuid AND used_at IS NULL \
               AND revoked_at IS NULL AND expires_at > now()",
        )
        .bind(&otp_id)
        .bind(REGISTRATION_OTP_MAX_ATTEMPTS)
        .execute(&state.pool)
        .await?;
        return Err(otp_invalid());
    }

    let mut tx = state.pool.begin().await?;
    let consumed = sqlx::query(
        "UPDATE registration_otp_codes SET used_at = now() \
         WHERE id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL \
           AND expires_at > now()",
    )
    .bind(&otp_id)
    .execute(&mut *tx)
    .await?;
    if consumed.rows_affected() == 0 {
        // Lost a race against a parallel verification or a re-issue.
        return Err(otp_invalid());
    }
    let activated = sqlx::query(
        "UPDATE users SET status = 'active', must_change_password = false \
         WHERE id = $1::uuid AND status = $2",
    )
    .bind(user_id)
    .bind(PENDING_VERIFICATION_STATUS)
    .execute(&mut *tx)
    .await?;
    if activated.rows_affected() == 0 {
        return Err(otp_invalid());
    }
    // Any other pending one-time code is a parallel path into the
    // account; verification supersedes them all.
    sqlx::query(
        "UPDATE registration_otp_codes SET revoked_at = now() \
         WHERE user_id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE password_reset_codes SET revoked_at = now() \
         WHERE user_id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE account_invites SET revoked_at = now() \
         WHERE user_id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM login_throttles \
         WHERE email = lower($1) \
           AND (center_slug = '' \
                OR center_slug = COALESCE( \
                    (SELECT c.slug FROM centers c \
                     JOIN users u ON u.center_id = c.id \
                     WHERE u.id = $2::uuid), ''))",
    )
    .bind(account_email)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, 'auth.otp_verified', 'user', $3)",
    )
    .bind(center_id.as_deref())
    .bind(user_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/auth/two-factor/setup` — starts TOTP enrollment for
/// the signed-in owner. The current password is re-proven (sensitive
/// operation), a fresh secret is stored encrypted as *pending* and
/// shown exactly once with its provisioning URI; nothing is enforced
/// until `confirm` proves the authenticator app holds it. Re-running
/// setup before confirmation replaces the pending secret; an already
/// enabled account must disable first, so a hijacked session cannot
/// silently swap the second factor.
#[utoipa::path(
    post,
    path = "/api/v1/auth/two-factor/setup",
    tag = "auth",
    description = "Start TOTP enrollment after re-proving the current password. The secret and otpauth URI are returned exactly once.",
    request_body = TwoFactorSetupRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Enrollment secret shown once", body = Envelope<TwoFactorSetupResponse>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn two_factor_setup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<TwoFactorSetupRequest>,
) -> Result<Json<Envelope<TwoFactorSetupResponse>>, ApiError> {
    let claims = authenticate(&state, &headers)?;
    let user = load_current_user(&state, &claims).await?;
    ensure_password_changed(&user)?;
    if !verify_current_password(&user, &request.current_password).await {
        return Err(current_password_incorrect());
    }
    if let Some((_, Some(_), _)) = load_two_factor(&state.pool, &user.0).await? {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TWO_FACTOR_ALREADY_ENABLED",
            "Two-factor authentication is already enabled.",
        ));
    }

    let secret = totp::generate_secret();
    let ciphertext = totp::encrypt_secret(&state.config.totp_encryption_key, &user.0, &secret)
        .map_err(|error| {
            tracing::error!(%error, "cannot encrypt pending TOTP secret");
            ApiError::internal()
        })?;
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO user_two_factor (user_id, pending_secret_ciphertext) \
         VALUES ($1::uuid, $2) \
         ON CONFLICT (user_id) DO UPDATE SET \
             pending_secret_ciphertext = EXCLUDED.pending_secret_ciphertext, \
             updated_at = now() \
         WHERE user_two_factor.secret_ciphertext IS NULL",
    )
    .bind(&user.0)
    .bind(&ciphertext)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, 'auth.two_factor_setup_started', 'user', $2)",
    )
    .bind(user.1.as_deref())
    .bind(&user.0)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(Envelope::ok(TwoFactorSetupResponse {
        secret: totp::base32_encode(&secret),
        otpauth_uri: totp::otpauth_uri(&user.2, &secret),
        digits: totp::TOTP_DIGITS,
        period_seconds: totp::TOTP_PERIOD_SECONDS,
    }))
}

/// `POST /api/v1/auth/two-factor/confirm` — proves the authenticator
/// app holds the pending secret and only then enables enforcement.
/// The confirmation code's counter is recorded as last used, so the
/// same code cannot immediately be replayed at sign-in. Other device
/// sessions are revoked: enabling a second factor is exactly when
/// sessions minted without it should stop working.
#[utoipa::path(
    post,
    path = "/api/v1/auth/two-factor/confirm",
    tag = "auth",
    description = "Confirm TOTP enrollment with a current authenticator code.",
    request_body = TwoFactorConfirmRequest,
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Two-factor authentication enabled"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn two_factor_confirm(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<TwoFactorConfirmRequest>,
) -> Result<StatusCode, ApiError> {
    let claims = authenticate(&state, &headers)?;
    let user = load_current_user(&state, &claims).await?;
    ensure_password_changed(&user)?;

    let Some((Some(pending_ciphertext), None, _)) = load_two_factor(&state.pool, &user.0).await?
    else {
        return Err(two_factor_invalid());
    };
    let Some(counter) = verify_totp_code(&state, &user.0, &pending_ciphertext, &request.code, None)
    else {
        let _ = audit(
            &state.pool,
            user.1.as_deref(),
            &user.0,
            "auth.two_factor_confirm_failed",
            "user",
            &user.0,
        )
        .await;
        return Err(two_factor_invalid());
    };

    let mut tx = state.pool.begin().await?;
    let enabled = sqlx::query(
        "UPDATE user_two_factor SET \
             secret_ciphertext = pending_secret_ciphertext, \
             pending_secret_ciphertext = NULL, \
             enabled_at = now(), last_used_counter = $2, updated_at = now() \
         WHERE user_id = $1::uuid AND secret_ciphertext IS NULL \
           AND pending_secret_ciphertext = $3",
    )
    .bind(&user.0)
    .bind(counter)
    .bind(&pending_ciphertext)
    .execute(&mut *tx)
    .await?;
    if enabled.rows_affected() == 0 {
        // Lost a race against a parallel confirm or a fresh setup.
        return Err(two_factor_invalid());
    }
    sqlx::query(
        "UPDATE sessions SET revoked_at = now() \
         WHERE user_id = $1::uuid AND id <> $2::uuid AND revoked_at IS NULL",
    )
    .bind(&user.0)
    .bind(&claims.sid)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, 'auth.two_factor_enabled', 'user', $2)",
    )
    .bind(user.1.as_deref())
    .bind(&user.0)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/auth/two-factor/disable` — removes the second factor
/// after proving both the current password and a current code
/// (security rules, section 3.3). Other device sessions and any live
/// second-step challenges are revoked with it.
#[utoipa::path(
    post,
    path = "/api/v1/auth/two-factor/disable",
    tag = "auth",
    description = "Disable TOTP after proving the current password and a current authenticator code.",
    request_body = TwoFactorDisableRequest,
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Two-factor authentication disabled"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn two_factor_disable(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<TwoFactorDisableRequest>,
) -> Result<StatusCode, ApiError> {
    let claims = authenticate(&state, &headers)?;
    let user = load_current_user(&state, &claims).await?;
    ensure_password_changed(&user)?;
    if !verify_current_password(&user, &request.current_password).await {
        return Err(current_password_incorrect());
    }

    let Some((_, Some(secret_ciphertext), last_used_counter)) =
        load_two_factor(&state.pool, &user.0).await?
    else {
        return Err(two_factor_invalid());
    };
    if verify_totp_code(
        &state,
        &user.0,
        &secret_ciphertext,
        &request.code,
        last_used_counter,
    )
    .is_none()
    {
        let _ = audit(
            &state.pool,
            user.1.as_deref(),
            &user.0,
            "auth.two_factor_disable_failed",
            "user",
            &user.0,
        )
        .await;
        return Err(two_factor_invalid());
    }

    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM user_two_factor WHERE user_id = $1::uuid")
        .bind(&user.0)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE two_factor_challenges SET revoked_at = now() \
         WHERE user_id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(&user.0)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE sessions SET revoked_at = now() \
         WHERE user_id = $1::uuid AND id <> $2::uuid AND revoked_at IS NULL",
    )
    .bind(&user.0)
    .bind(&claims.sid)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, 'auth.two_factor_disabled', 'user', $2)",
    )
    .bind(user.1.as_deref())
    .bind(&user.0)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/auth/two-factor/verify` — the second sign-in step:
/// trades a live challenge token plus a valid authenticator code for
/// the device session the password step withheld. Wrong codes are
/// counted atomically against the challenge and revoke it at the
/// limit; a consumed code counter can never verify again. Every
/// failure shape answers the same `TWO_FACTOR_INVALID`.
#[utoipa::path(
    post,
    path = "/api/v1/auth/two-factor/verify",
    tag = "auth",
    description = "Second sign-in step: exchange the login challenge token and authenticator code for a session.",
    request_body = TwoFactorVerifyRequest,
    responses((status = 200, description = "Session tokens and profile", body = Envelope<TokenResponse>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn two_factor_verify(
    State(state): State<AppState>,
    Json(request): Json<TwoFactorVerifyRequest>,
) -> Result<Json<Envelope<TokenResponse>>, ApiError> {
    let challenge_token = request.challenge_token.trim();
    if challenge_token.is_empty() || !service::is_valid_otp_format(request.code.trim()) {
        return Err(two_factor_invalid());
    }
    let challenge_hash = token::hash_one_time_code(
        &state.config.refresh_token_pepper,
        "two-factor-challenge",
        challenge_token,
    );

    // challenge id, device type, user row fields, secret, last counter
    let challenge = sqlx::query_as::<
        _,
        (
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            String,
            String,
            bool,
            Option<String>,
            Option<i64>,
        ),
    >(
        "SELECT c.id::text, c.device_type, \
                u.id::text, u.center_id::text, u.email, u.full_name, \
                u.status, u.password_hash, u.must_change_password, \
                t.secret_ciphertext, t.last_used_counter \
         FROM two_factor_challenges c \
         JOIN users u ON u.id = c.user_id \
         LEFT JOIN user_two_factor t ON t.user_id = u.id \
         WHERE c.challenge_hash = $1 AND c.used_at IS NULL \
           AND c.revoked_at IS NULL AND c.expires_at > now()",
    )
    .bind(&challenge_hash)
    .fetch_optional(&state.pool)
    .await?;
    let Some((
        challenge_id,
        device_type_raw,
        user_id,
        center_id,
        email,
        full_name,
        status,
        password_hash,
        must_change_password,
        secret_ciphertext,
        last_used_counter,
    )) = challenge
    else {
        return Err(two_factor_invalid());
    };
    let user: UserRow = (
        user_id,
        center_id,
        email,
        full_name,
        status,
        password_hash,
        must_change_password,
    );

    let matched_counter = secret_ciphertext.as_deref().and_then(|ciphertext| {
        verify_totp_code(
            &state,
            &user.0,
            ciphertext,
            &request.code,
            last_used_counter,
        )
    });
    let Some(counter) = matched_counter.filter(|_| user.4 == "active") else {
        // Count the guess atomically and revoke at the limit, so
        // parallel guesses cannot slip past it.
        sqlx::query(
            "UPDATE two_factor_challenges \
             SET attempt_count = attempt_count + 1, \
                 revoked_at = CASE \
                     WHEN attempt_count + 1 >= $2 THEN now() \
                     ELSE revoked_at END \
             WHERE id = $1::uuid AND used_at IS NULL \
               AND revoked_at IS NULL AND expires_at > now()",
        )
        .bind(&challenge_id)
        .bind(TWO_FACTOR_MAX_ATTEMPTS)
        .execute(&state.pool)
        .await?;
        let _ = audit(
            &state.pool,
            user.1.as_deref(),
            &user.0,
            "auth.two_factor_failed",
            "user",
            &user.0,
        )
        .await;
        return Err(two_factor_invalid());
    };

    let device_type = DeviceType::parse(&device_type_raw).ok_or_else(ApiError::internal)?;
    let mut tx = state.pool.begin().await?;
    let consumed = sqlx::query(
        "UPDATE two_factor_challenges SET used_at = now() \
         WHERE id = $1::uuid AND used_at IS NULL AND revoked_at IS NULL \
           AND expires_at > now()",
    )
    .bind(&challenge_id)
    .execute(&mut *tx)
    .await?;
    if consumed.rows_affected() == 0 {
        // Lost a race against a parallel verification.
        return Err(two_factor_invalid());
    }
    // Record the counter conditionally: a parallel sign-in that
    // consumed this or a newer code first makes this one a replay.
    let recorded = sqlx::query(
        "UPDATE user_two_factor SET last_used_counter = $2, updated_at = now() \
         WHERE user_id = $1::uuid AND secret_ciphertext IS NOT NULL \
           AND (last_used_counter IS NULL OR last_used_counter < $2)",
    )
    .bind(&user.0)
    .bind(counter)
    .execute(&mut *tx)
    .await?;
    if recorded.rows_affected() == 0 {
        return Err(two_factor_invalid());
    }
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, 'auth.two_factor_verified', 'user', $2)",
    )
    .bind(user.1.as_deref())
    .bind(&user.0)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(Envelope::ok(
        issue_session(&state, &user, device_type).await?,
    ))
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListOwnSessionsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OwnSession {
    pub id: String,
    pub device_type: String,
    /// `active`, `expired` or `revoked`, derived server-side so clients
    /// never compare timestamps themselves.
    pub status: &'static str,
    /// True for the session this access token was issued to, so the
    /// client can label "this device" and warn before revoking it.
    pub current: bool,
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

/// `GET /api/v1/auth/sessions` — the caller's own device sessions, newest
/// first, so the owner can see where the account is signed in and pick a
/// session to revoke (feature 40, session management). Scoped to the
/// access token's account only; refresh-token hashes never leave the
/// server. Allowed while a temporary password must still be changed,
/// like viewing the profile and revoking a session: the owner may need
/// to cut off another device before anything else.
#[utoipa::path(
    get,
    path = "/api/v1/auth/sessions",
    tag = "auth",
    description = "Own device sessions, newest first, paginated (default 20 per page).",
    params(ListOwnSessionsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of sessions with meta", body = Envelope<Vec<OwnSession>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListOwnSessionsQuery>,
) -> Result<Json<Envelope<Vec<OwnSession>>>, ApiError> {
    let claims = authenticate(&state, &headers)?;
    let user = load_current_user(&state, &claims).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total =
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sessions WHERE user_id = $1::uuid")
            .bind(&user.0)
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
    .bind(&user.0)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;

    Ok(Envelope::paged(
        rows.into_iter()
            .map(|row| OwnSession {
                current: row.0 == claims.sid,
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

/// Audit actions that count as a sign-in attempt in the owner's login
/// history (feature 40). Anything else in `audit_logs` (profile edits,
/// password changes, admin actions) stays out of this view.
const LOGIN_HISTORY_ACTIONS: [&str; 4] = [
    "auth.login",
    "auth.login_failed",
    "auth.login_locked",
    "auth.two_factor_failed",
];

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoginHistoryEntry {
    pub id: i64,
    pub action: String,
    /// `success`, `failed`, `locked` or `two_factor_failed`, derived
    /// server-side from the audit action so clients never parse action
    /// names themselves.
    pub outcome: &'static str,
    pub created_at: String,
}

fn login_history_outcome(action: &str) -> &'static str {
    match action {
        "auth.login" => "success",
        "auth.login_locked" => "locked",
        "auth.two_factor_failed" => "two_factor_failed",
        // `auth.login_failed`, and any future attempt action added to
        // the allowlist above, reads as a plain failure until it gets
        // its own outcome.
        _ => "failed",
    }
}

/// `GET /api/v1/auth/login-history` — the caller's own sign-in history,
/// newest first (feature 40, access history), read from the audit
/// trail the login paths already write. Scoped to the access token's
/// account only, and only to the sign-in attempt actions: audit
/// metadata and entity ids never leave the server here. Allowed while
/// a temporary password must still be changed, like viewing sessions:
/// the owner may need to check for unfamiliar access first.
#[utoipa::path(
    get,
    path = "/api/v1/auth/login-history",
    tag = "auth",
    description = "Own sign-in history (success, failed, locked, two-factor failed), newest first, paginated (default 20 per page).",
    params(ListOwnSessionsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of login history entries with meta", body = Envelope<Vec<LoginHistoryEntry>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_login_history(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListOwnSessionsQuery>,
) -> Result<Json<Envelope<Vec<LoginHistoryEntry>>>, ApiError> {
    let claims = authenticate(&state, &headers)?;
    let user = load_current_user(&state, &claims).await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let actions: Vec<&str> = LOGIN_HISTORY_ACTIONS.to_vec();

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM audit_logs \
         WHERE actor_user_id = $1::uuid AND action = ANY($2)",
    )
    .bind(&user.0)
    .bind(&actions)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query_as::<_, (i64, String, String)>(
        "SELECT id, action, created_at::text FROM audit_logs \
         WHERE actor_user_id = $1::uuid AND action = ANY($2) \
         ORDER BY created_at DESC, id DESC LIMIT $3 OFFSET $4",
    )
    .bind(&user.0)
    .bind(&actions)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;

    Ok(Envelope::paged(
        rows.into_iter()
            .map(|row| LoginHistoryEntry {
                outcome: login_history_outcome(&row.1),
                id: row.0,
                action: row.1,
                created_at: row.2,
            })
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `DELETE /api/v1/auth/sessions/{id}` — revokes one of the caller's own
/// device sessions. A session belonging to another account is reported
/// exactly like a nonexistent one (`SESSION_NOT_FOUND`), and revoking an
/// already-revoked own session stays a successful no-op.
#[utoipa::path(
    delete,
    path = "/api/v1/auth/sessions/{id}",
    tag = "auth",
    description = "Revoke one own device session. Another account session answers SESSION_NOT_FOUND.",
    params(("id" = String, Path, description = "Resource id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Session revoked"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn revoke_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let claims = authenticate(&state, &headers)?;
    let session_not_found = || {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "SESSION_NOT_FOUND",
            "Session was not found.",
        )
    };
    if uuid::Uuid::parse_str(&session_id).is_err() {
        return Err(session_not_found());
    }
    let revoked = sqlx::query(
        "UPDATE sessions SET revoked_at = now() \
         WHERE id = $1::uuid AND user_id = $2::uuid AND revoked_at IS NULL",
    )
    .bind(&session_id)
    .bind(&claims.sub)
    .execute(&state.pool)
    .await?;
    if revoked.rows_affected() == 0 {
        let own_session = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM sessions \
             WHERE id = $1::uuid AND user_id = $2::uuid)",
        )
        .bind(&session_id)
        .bind(&claims.sub)
        .fetch_one(&state.pool)
        .await?;
        if !own_session {
            return Err(session_not_found());
        }
        return Ok(StatusCode::NO_CONTENT);
    }
    audit(
        &state.pool,
        claims.center_id.as_deref(),
        &claims.sub,
        "auth.session_revoked",
        "session",
        &session_id,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_session_status() {
        assert_eq!(session_status(false, false), "active");
        assert_eq!(session_status(false, true), "expired");
        assert_eq!(session_status(true, false), "revoked");
        // Revocation wins over expiry: the owner cut the session off.
        assert_eq!(session_status(true, true), "revoked");
    }

    #[test]
    fn derives_login_history_outcome() {
        assert_eq!(login_history_outcome("auth.login"), "success");
        assert_eq!(login_history_outcome("auth.login_failed"), "failed");
        assert_eq!(login_history_outcome("auth.login_locked"), "locked");
        assert_eq!(
            login_history_outcome("auth.two_factor_failed"),
            "two_factor_failed"
        );
        // The allowlist and the outcome mapping stay in step: every
        // listed action is a sign-in attempt, nothing else leaks in.
        assert_eq!(LOGIN_HISTORY_ACTIONS.len(), 4);
        assert!(LOGIN_HISTORY_ACTIONS
            .iter()
            .all(|action| action.starts_with("auth.")));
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
            "a@b@example.com",
            "a@.example.com",
            "a@example.com.",
        ] {
            assert!(normalize_email(invalid).is_err(), "{invalid}");
        }
        assert!(normalize_email(&format!("{}@example.com", "a".repeat(250))).is_err());
    }

    #[test]
    fn register_request_ignores_status_and_center_id() {
        // The DTO allowlist is email/fullName/password/role/centerSlug:
        // a client-supplied status or center id must never reach the
        // handler, so registration cannot self-activate or pick a
        // center by id.
        let request: RegisterRequest = serde_json::from_value(serde_json::json!({
            "email": "student@example.com",
            "fullName": "Nguyen Van A",
            "password": "correct horse 9",
            "status": "active",
            "centerId": "11111111-1111-4111-8111-111111111111",
            "roles": ["SUPER_ADMIN"],
        }))
        .unwrap();
        assert_eq!(request.email, "student@example.com");
        assert!(request.role.is_none());
        assert!(request.center_slug.is_none());
    }

    #[test]
    fn validates_full_name() {
        assert_eq!(
            validate_full_name("  Nguyễn   Văn  A ").unwrap(),
            "Nguyễn Văn A"
        );
        assert!(validate_full_name("A").is_err());
        assert!(validate_full_name("123 456").is_err());
        assert!(validate_full_name(&"a".repeat(101)).is_err());
        assert!(validate_full_name("Nguyen\u{0007}Van").is_err());
    }
}
