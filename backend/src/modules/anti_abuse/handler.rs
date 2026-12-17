//! HTTP handlers for CAPTCHA and exam-entry OTP anti-abuse
//! controls (phase 9, feature 102, issue #174).
//!
//! A per-center policy (`SUPER_ADMIN`, `anti-abuse:manage`)
//! switches both controls; every switch defaults off and no
//! policy row exists until an admin saves one, so shipping
//! this slice cannot change existing register, sign-in or
//! exam-start flows.
//!
//! CAPTCHA guards self-registration (when the center opts
//! in) and abnormal sign-in: once the attempted identity
//! (email + center slug, the `login_throttles` key, so
//! unknown emails behave exactly like real accounts) has
//! failed `captchaLoginFailureThreshold` times inside the
//! lockout window, the next attempt must also solve a
//! challenge. The provider sits behind an adapter: `local`
//! is an arithmetic challenge this backend issues and
//! verifies itself (answer stored only as a peppered hash,
//! bound to the attempted identity, single-use,
//! attempt-limited); `external` is reserved for a hosted
//! provider (Turnstile/hCaptcha/...) once the owner picks
//! one and supplies credentials. FAIL-OPEN is a hard rule:
//! an unavailable external provider never blocks real users
//! — issuance falls back to the local challenge and says so
//! (`providerFallback`), and when no center can be resolved
//! for the attempt no challenge is required at all (the
//! underlying register/login flow then answers exactly as
//! before). A wrong or missing answer answers
//! `CAPTCHA_REQUIRED`/`CAPTCHA_INVALID` and never counts as
//! a login failure, so the challenge cannot be used to lock
//! a victim out.
//!
//! Exam OTP guards starting an important exam (`midterm` /
//! `final_module` quizzes; `quick` practice is never gated)
//! when the center enables it: the student requests a
//! 6-digit code (`exam-otp:request`), proves it
//! (`exam-otp:verify`), and starting the attempt consumes
//! the verified code exactly once inside the attempt
//! transaction. Codes are stored only as peppered hashes
//! bound to account + quiz, expire fast, are attempt-limited
//! and resend-throttled, and the plain code leaves only
//! through the delivery seam (email/Zalo/SMS provider is an
//! owner decision; no credentials exist yet), never in an
//! API response. A quiz outside the student's scope answers
//! the same `QUIZ_NOT_FOUND` as a missing one, and a missing
//! verification answers `403 EXAM_OTP_REQUIRED`.
//! `PLATFORM_ADMIN` receives none of these permissions.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::ToSchema;

use crate::app::AppState;
use crate::http::{ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::auth::service;
use crate::modules::auth::token;
use crate::modules::teacher::handler::{audit_tx, caller_roles, has_role, require_center};

/// Every tenant role reads its own center policy.
const READ_ROLES: [&str; 8] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "EXAMINER",
    "STUDENT",
    "PARENT",
];
/// Policy switches stay with the center owner role.
const MANAGE_ROLES: [&str; 1] = ["SUPER_ADMIN"];
/// The issue role entering an important exam.
const STUDENT_ROLES: [&str; 1] = ["STUDENT"];
/// CAPTCHA purposes: guest registration and sign-in.
const PURPOSES: [&str; 2] = ["register", "login"];
/// Quiz kinds treated as important exams for the OTP step.
const IMPORTANT_QUIZ_KINDS: [&str; 2] = ["midterm", "final_module"];

/// Local challenge lifetime: long enough to read and type,
/// short enough that a harvested challenge is nearly useless.
const CAPTCHA_TTL_MINUTES: i32 = 5;
/// Wrong answers allowed against one challenge before it is
/// revoked; the client then requests a fresh challenge.
const CAPTCHA_MAX_ATTEMPTS: i32 = 5;
/// Exam OTP lifetime, mirroring the registration OTP: a
/// 6-digit code expires fast and is attempt-limited.
const EXAM_OTP_TTL_MINUTES: i32 = 10;
const EXAM_OTP_MAX_ATTEMPTS: i32 = 5;
/// Resend throttle for exam OTP issuance, per student+quiz.
const EXAM_OTP_MIN_INTERVAL_SECONDS: i64 = 60;
const EXAM_OTP_MAX_PER_HOUR: i64 = 5;
/// A verified exam OTP stays usable for starting the exam
/// this long, then the student verifies again.
const EXAM_OTP_VERIFIED_VALID_MINUTES: i32 = 15;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// The center anti-abuse policy. No stored row answers the
/// all-off default: nothing is enforced until an admin opts
/// in.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AntiAbusePolicy {
    pub captcha_enabled: bool,
    /// `local` arithmetic adapter, or `external` hosted
    /// provider (falls back to local while unavailable).
    pub captcha_provider: String,
    pub captcha_on_register: bool,
    /// Recent sign-in failures for the attempted identity
    /// that trigger the challenge (abnormal login).
    pub captcha_login_failure_threshold: i64,
    /// OTP step before `midterm`/`final_module` exams.
    pub exam_otp_enabled: bool,
    pub updated_at: Option<String>,
}

/// Replace the center policy; every switch is explicit so a
/// partial body can never silently turn a control off.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AntiAbusePolicyRequest {
    pub captcha_enabled: bool,
    pub captcha_provider: String,
    pub captcha_on_register: bool,
    pub captcha_login_failure_threshold: Option<i64>,
    pub exam_otp_enabled: bool,
}

/// Ask whether the next register/sign-in attempt for this
/// identity needs a CAPTCHA, and get the challenge if so.
/// Public: the caller is a guest registering or signing in.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CaptchaChallengeRequest {
    /// `register` or `login`.
    pub purpose: String,
    pub email: String,
    pub center_slug: Option<String>,
}

/// Challenge answer. `required: false` means proceed
/// without one (policy off, risk below threshold, or
/// fail-open); the client then sends no captcha fields.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CaptchaChallenge {
    pub required: bool,
    /// Adapter that issued the challenge (`local`).
    pub provider: String,
    /// True when the configured external provider was
    /// unavailable and the local challenge took over instead
    /// of blocking the user (fail-open).
    pub provider_fallback: bool,
    pub challenge_id: Option<String>,
    /// Human prompt of the local challenge, e.g. `7 + 5 = ?`.
    pub prompt: Option<String>,
    pub expires_in_seconds: i64,
}

/// Result of requesting an exam-entry OTP. The plain code
/// is never in this answer; it leaves through the delivery
/// channel only.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExamOtpIssued {
    /// False when no OTP is needed (policy off or a quick
    /// practice quiz): start the exam directly.
    pub required: bool,
    /// Delivery channel label (`email` until the owner picks
    /// a provider).
    pub channel: String,
    pub expires_in_seconds: i64,
    pub resend_after_seconds: i64,
}

/// Prove the exam-entry OTP for one quiz.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExamOtpVerifyRequest {
    pub code: String,
}

/// Result of proving the exam-entry OTP.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExamOtpVerified {
    pub required: bool,
    pub verified: bool,
    /// Seconds the verification stays usable for starting
    /// the exam.
    pub valid_for_seconds: i64,
}

// ---------------------------------------------------------------------
// Policy and provider rules
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn quiz_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "QUIZ_NOT_FOUND", "Quiz not found.")
}

/// The all-off default answered when no policy row exists.
fn default_policy() -> AntiAbusePolicy {
    AntiAbusePolicy {
        captcha_enabled: false,
        captcha_provider: "local".to_string(),
        captcha_on_register: false,
        captcha_login_failure_threshold: 3,
        exam_otp_enabled: false,
        updated_at: None,
    }
}

async fn load_policy(state: &AppState, center_id: &str) -> Result<AntiAbusePolicy, ApiError> {
    let row = sqlx::query(
        "SELECT captcha_enabled, captcha_provider, captcha_on_register, \
                captcha_login_failure_threshold, exam_otp_enabled, \
                updated_at::text AS updated_at \
         FROM anti_abuse_policies \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => Ok(AntiAbusePolicy {
            captcha_enabled: row.try_get("captcha_enabled")?,
            captcha_provider: row.try_get("captcha_provider")?,
            captcha_on_register: row.try_get("captcha_on_register")?,
            captcha_login_failure_threshold: i64::from(
                row.try_get::<i32, _>("captcha_login_failure_threshold")?,
            ),
            exam_otp_enabled: row.try_get("exam_otp_enabled")?,
            updated_at: row.try_get("updated_at")?,
        }),
        None => Ok(default_policy()),
    }
}

/// Whether one attempt needs a challenge under the policy:
/// registration only when the center opted in, sign-in only
/// once recent failures reach the abnormal-login threshold.
fn captcha_required(policy: &AntiAbusePolicy, purpose: &str, recent_failures: i64) -> bool {
    if !policy.captcha_enabled {
        return false;
    }
    match purpose {
        "register" => policy.captcha_on_register,
        "login" => recent_failures >= policy.captcha_login_failure_threshold,
        _ => false,
    }
}

/// The adapter that actually serves a challenge, and whether
/// it is a fail-open fallback. The external adapter has no
/// provider implementation or credentials yet (owner
/// decision), so selecting it falls back to the local
/// challenge instead of blocking real users; when a hosted
/// provider lands, its outage takes the same fallback path.
fn effective_provider(configured: &str, external_secret: Option<&str>) -> (&'static str, bool) {
    match configured {
        "external" => {
            let _ = external_secret;
            ("local", true)
        }
        _ => ("local", false),
    }
}

fn is_important_quiz_kind(quiz_kind: &str) -> bool {
    IMPORTANT_QUIZ_KINDS.contains(&quiz_kind)
}

/// Binds a challenge to the attempted identity (purpose +
/// normalized email + center slug) without storing the
/// email again; unknown emails hash exactly like real ones.
fn identity_hash(state: &AppState, purpose: &str, email: &str, center_slug: &str) -> String {
    token::hash_one_time_code(
        &state.config.refresh_token_pepper,
        "captcha-identity",
        &format!("{purpose}:{email}:{center_slug}"),
    )
}

fn captcha_answer_hash(state: &AppState, identity: &str, answer: &str) -> String {
    token::hash_one_time_code(
        &state.config.refresh_token_pepper,
        &format!("captcha:{identity}"),
        answer,
    )
}

/// Canonical form of a typed answer: a plain integer, so
/// ` 12 `, `+12` and `012` all prove the same challenge.
/// Anything else is not an answer at all.
fn normalize_answer(raw: &str) -> Option<String> {
    raw.trim()
        .parse::<i64>()
        .ok()
        .map(|value| value.to_string())
}

/// One local arithmetic challenge: prompt plus expected
/// answer. Operands stay small and subtraction never goes
/// negative, so the challenge tests presence, not maths.
fn arithmetic_challenge(draw: [u8; 3]) -> (String, i64) {
    match draw[0] % 3 {
        0 => {
            let left = 2 + i64::from(draw[1] % 18);
            let right = 2 + i64::from(draw[2] % 18);
            (format!("{left} + {right} = ?"), left + right)
        }
        1 => {
            let left = 5 + i64::from(draw[1] % 16);
            let right = 1 + i64::from(draw[2] % 5);
            (format!("{left} - {right} = ?"), left - right)
        }
        _ => {
            let left = 2 + i64::from(draw[1] % 8);
            let right = 2 + i64::from(draw[2] % 8);
            (format!("{left} × {right} = ?"), left * right)
        }
    }
}

/// Resolves the center a guest attempt belongs to for policy
/// purposes: the slug when given, the single center when
/// omitted and unambiguous, otherwise `None` — and no
/// challenge is required then (fail-open; the register /
/// login flow itself still answers exactly as before).
async fn resolve_guest_center(
    state: &AppState,
    center_slug: &str,
) -> Result<Option<String>, ApiError> {
    if center_slug.is_empty() {
        let centers = sqlx::query_scalar::<_, String>(
            "SELECT id::text FROM centers ORDER BY created_at, id LIMIT 2",
        )
        .fetch_all(&state.pool)
        .await?;
        return Ok(match centers.as_slice() {
            [only_center] => Some(only_center.clone()),
            _ => None,
        });
    }
    Ok(
        sqlx::query_scalar::<_, String>("SELECT id::text FROM centers WHERE slug = $1")
            .bind(center_slug)
            .fetch_optional(&state.pool)
            .await?,
    )
}

/// Recent failures of the attempted identity inside the
/// lockout window — the abnormal-login signal. Keyed like
/// `login_throttles`, so unknown emails count identically.
async fn recent_login_failures(
    state: &AppState,
    email: &str,
    center_slug: &str,
) -> Result<i64, ApiError> {
    let failures = sqlx::query_scalar::<_, i32>(
        "SELECT failed_attempts FROM login_throttles \
         WHERE email = $1 AND center_slug = $2 \
           AND last_failed_at > now() - make_interval(mins => $3)",
    )
    .bind(email)
    .bind(center_slug)
    .bind(state.config.login_lockout_minutes.cast_signed())
    .fetch_optional(&state.pool)
    .await?;
    Ok(i64::from(failures.unwrap_or(0)))
}

fn captcha_required_error(purpose: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::BAD_REQUEST,
        "CAPTCHA_REQUIRED",
        "A CAPTCHA challenge must be solved to continue.",
    );
    error.details = Some(serde_json::json!({ "purpose": purpose }));
    error
}

fn captcha_invalid_error(purpose: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::BAD_REQUEST,
        "CAPTCHA_INVALID",
        "The CAPTCHA answer is incorrect or the challenge has expired.",
    );
    error.details = Some(serde_json::json!({ "purpose": purpose }));
    error
}

/// Enforces the CAPTCHA gate for one register/sign-in
/// attempt, called by the auth handlers at the real entry
/// points. Policy off, risk below threshold, or an
/// unresolvable center all pass untouched (fail-open); a
/// required challenge must be presented and is consumed
/// exactly once. Never counts as a login failure.
pub(crate) async fn enforce_captcha(
    state: &AppState,
    purpose: &str,
    email: &str,
    center_slug: &str,
    challenge_id: Option<&str>,
    answer: Option<&str>,
) -> Result<(), ApiError> {
    let Some(center_id) = resolve_guest_center(state, center_slug).await? else {
        return Ok(());
    };
    let policy = load_policy(state, &center_id).await?;
    let failures = if purpose == "login" {
        recent_login_failures(state, email, center_slug).await?
    } else {
        0
    };
    if !captcha_required(&policy, purpose, failures) {
        return Ok(());
    }
    let (Some(challenge_id), Some(answer)) = (challenge_id, answer) else {
        return Err(captcha_required_error(purpose));
    };
    if uuid::Uuid::parse_str(challenge_id).is_err() {
        return Err(captcha_invalid_error(purpose));
    }
    let identity = identity_hash(state, purpose, email, center_slug);
    let row = sqlx::query(
        "SELECT answer_hash FROM captcha_challenges \
         WHERE id = $1::uuid AND purpose = $2 AND identity_hash = $3 \
           AND consumed_at IS NULL AND revoked_at IS NULL \
           AND expires_at > now() AND attempt_count < $4",
    )
    .bind(challenge_id)
    .bind(purpose)
    .bind(&identity)
    .bind(CAPTCHA_MAX_ATTEMPTS)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(captcha_invalid_error(purpose));
    };
    let stored_hash: String = row.try_get("answer_hash")?;
    let correct = normalize_answer(answer).is_some_and(|canonical| {
        token::constant_time_eq(
            &captcha_answer_hash(state, &identity, &canonical),
            &stored_hash,
        )
    });
    if !correct {
        // Count the guess atomically and revoke at the
        // limit, like every one-time code in this codebase.
        sqlx::query(
            "UPDATE captcha_challenges \
             SET attempt_count = attempt_count + 1, \
                 revoked_at = CASE \
                     WHEN attempt_count + 1 >= $2 THEN now() \
                     ELSE revoked_at END \
             WHERE id = $1::uuid AND consumed_at IS NULL \
               AND revoked_at IS NULL AND expires_at > now()",
        )
        .bind(challenge_id)
        .bind(CAPTCHA_MAX_ATTEMPTS)
        .execute(&state.pool)
        .await?;
        return Err(captcha_invalid_error(purpose));
    }
    let consumed = sqlx::query(
        "UPDATE captcha_challenges SET consumed_at = now() \
         WHERE id = $1::uuid AND consumed_at IS NULL \
           AND revoked_at IS NULL AND expires_at > now()",
    )
    .bind(challenge_id)
    .execute(&state.pool)
    .await?;
    if consumed.rows_affected() == 0 {
        // Lost a race against a parallel solve or re-issue.
        return Err(captcha_invalid_error(purpose));
    }
    Ok(())
}

/// Requires the given permission, a center scope and one of
/// the matrix roles; the permission alone is not enough, the
/// same precedence as the other slices.
async fn require_anti_abuse(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<(Authorized, String), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_role(&roles, allowed_roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id))
}

// ---------------------------------------------------------------------
// Handlers: policy
// ---------------------------------------------------------------------

#[utoipa::path(
    get,
    path = "/api/v1/anti-abuse/policy",
    tag = "anti-abuse",
    description = "Read the caller's center CAPTCHA/exam OTP anti-abuse policy; no stored policy answers the all-off default (nothing enforced). Requires permission anti-abuse:read (every tenant role).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Center anti-abuse policy", body = Envelope<AntiAbusePolicy>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_anti_abuse_policy(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<AntiAbusePolicy>>, ApiError> {
    let (_caller, center_id) =
        require_anti_abuse(&state, &headers, "anti-abuse:read", &READ_ROLES).await?;
    Ok(Envelope::ok(load_policy(&state, &center_id).await?))
}

#[utoipa::path(
    put,
    path = "/api/v1/admin/anti-abuse/policy",
    tag = "anti-abuse",
    description = "Replace the center CAPTCHA/exam OTP policy: captchaEnabled, captchaProvider (local arithmetic adapter or external hosted provider, which falls back to local while unavailable so real users are never blocked), captchaOnRegister, captchaLoginFailureThreshold 1-20 (recent failures triggering the sign-in challenge), examOtpEnabled (OTP step before midterm/final_module exams). Every switch defaults off. Audit-logged. Requires permission anti-abuse:manage (SUPER_ADMIN).",
    request_body = AntiAbusePolicyRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Stored anti-abuse policy", body = Envelope<AntiAbusePolicy>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn upsert_anti_abuse_policy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AntiAbusePolicyRequest>,
) -> Result<Json<Envelope<AntiAbusePolicy>>, ApiError> {
    let (caller, center_id) =
        require_anti_abuse(&state, &headers, "anti-abuse:manage", &MANAGE_ROLES).await?;
    let provider = match request.captcha_provider.trim() {
        "local" => "local",
        "external" => "external",
        _ => {
            return Err(ApiError::validation(
                "captchaProvider must be local or external.",
            ))
        }
    };
    let threshold = request.captcha_login_failure_threshold.unwrap_or(3);
    if !(1..=20).contains(&threshold) {
        return Err(ApiError::validation(
            "captchaLoginFailureThreshold must be between 1 and 20.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    let policy_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO anti_abuse_policies (center_id, captcha_enabled, \
             captcha_provider, captcha_on_register, \
             captcha_login_failure_threshold, exam_otp_enabled, \
             created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7::uuid, $7::uuid) \
         ON CONFLICT (center_id) WHERE deleted_at IS NULL \
         DO UPDATE SET captcha_enabled = EXCLUDED.captcha_enabled, \
             captcha_provider = EXCLUDED.captcha_provider, \
             captcha_on_register = EXCLUDED.captcha_on_register, \
             captcha_login_failure_threshold = \
                 EXCLUDED.captcha_login_failure_threshold, \
             exam_otp_enabled = EXCLUDED.exam_otp_enabled, \
             updated_at = now(), updated_by = EXCLUDED.updated_by \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(request.captcha_enabled)
    .bind(provider)
    .bind(request.captcha_on_register)
    .bind(i32::try_from(threshold).unwrap_or(3))
    .bind(request.exam_otp_enabled)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "anti_abuse_policy.update",
        "anti_abuse_policy",
        &policy_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(load_policy(&state, &center_id).await?))
}

// ---------------------------------------------------------------------
// Handlers: CAPTCHA challenge issuance (public)
// ---------------------------------------------------------------------

#[utoipa::path(
    post,
    path = "/api/v1/auth/captcha/challenge",
    tag = "anti-abuse",
    description = "Ask whether the next register/sign-in attempt for this identity needs a CAPTCHA and get the challenge if so: purpose register/login, email, centerSlug. required=false when the center policy is off, sign-in risk is below the failure threshold, or no center resolves (fail-open). A required challenge is a local arithmetic prompt (providerFallback=true when the configured external provider is unavailable); solve it and resend register/login with captchaChallengeId + captchaAnswer. Public, rate-limited with the sensitive auth endpoints; unknown emails behave exactly like real accounts.",
    request_body = CaptchaChallengeRequest,
    responses((status = 200, description = "Whether a challenge is required, and the challenge", body = Envelope<CaptchaChallenge>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn issue_captcha_challenge(
    State(state): State<AppState>,
    Json(request): Json<CaptchaChallengeRequest>,
) -> Result<Json<Envelope<CaptchaChallenge>>, ApiError> {
    let purpose = request.purpose.trim();
    if !PURPOSES.contains(&purpose) {
        return Err(ApiError::validation("purpose must be register or login."));
    }
    let email = request.email.trim().to_lowercase();
    if email.is_empty() || email.len() > 254 || !email.contains('@') {
        return Err(ApiError::validation("A valid email is required."));
    }
    let center_slug = service::normalize_center_slug(request.center_slug.as_deref());
    let not_required = |provider: &str, fallback: bool| {
        Envelope::ok(CaptchaChallenge {
            required: false,
            provider: provider.to_string(),
            provider_fallback: fallback,
            challenge_id: None,
            prompt: None,
            expires_in_seconds: 0,
        })
    };
    let Some(center_id) = resolve_guest_center(&state, &center_slug).await? else {
        return Ok(not_required("local", false));
    };
    let policy = load_policy(&state, &center_id).await?;
    let failures = if purpose == "login" {
        recent_login_failures(&state, &email, &center_slug).await?
    } else {
        0
    };
    let (provider, fallback) = effective_provider(
        &policy.captcha_provider,
        state.config.captcha_provider_secret.as_deref(),
    );
    if !captcha_required(&policy, purpose, failures) {
        return Ok(not_required(provider, fallback));
    }
    if fallback {
        // Fail-open visibility: the external provider could
        // not serve, the local challenge takes over and the
        // user is never hard-blocked by the outage.
        tracing::warn!(
            center_id = %center_id,
            purpose,
            "external CAPTCHA provider unavailable; local challenge issued"
        );
    }
    let identity = identity_hash(&state, purpose, &email, &center_slug);
    let mut draw = [0u8; 3];
    rand::fill(&mut draw);
    let (prompt, answer) = arithmetic_challenge(draw);
    let answer_hash = captcha_answer_hash(&state, &identity, &answer.to_string());
    let mut tx = state.pool.begin().await?;
    // One live challenge per attempted identity + purpose:
    // re-issuing revokes the previous prompt.
    sqlx::query(
        "UPDATE captcha_challenges SET revoked_at = now() \
         WHERE identity_hash = $1 AND purpose = $2 \
           AND consumed_at IS NULL AND revoked_at IS NULL",
    )
    .bind(&identity)
    .bind(purpose)
    .execute(&mut *tx)
    .await?;
    let challenge_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO captcha_challenges (center_id, purpose, \
             identity_hash, provider, answer_hash, expires_at) \
         VALUES ($1::uuid, $2, $3, $4, $5, \
             now() + make_interval(mins => $6)) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(purpose)
    .bind(&identity)
    .bind(provider)
    .bind(&answer_hash)
    .bind(CAPTCHA_TTL_MINUTES)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(CaptchaChallenge {
        required: true,
        provider: provider.to_string(),
        provider_fallback: fallback,
        challenge_id: Some(challenge_id),
        prompt: Some(prompt),
        expires_in_seconds: i64::from(CAPTCHA_TTL_MINUTES) * 60,
    }))
}

// ---------------------------------------------------------------------
// Exam-entry OTP
// ---------------------------------------------------------------------

/// Quiz scope for the OTP step: kind/status plus whether the
/// student is actively enrolled in its class. Outside scope
/// answers the same not-found as a missing quiz.
async fn load_exam_quiz_scope(
    state: &AppState,
    center_id: &str,
    quiz_id: &str,
    student_id: &str,
) -> Result<(String, bool), ApiError> {
    if uuid::Uuid::parse_str(quiz_id).is_err() {
        return Err(quiz_not_found());
    }
    let row = sqlx::query(
        "SELECT z.quiz_kind, \
                EXISTS (SELECT 1 FROM enrollments e \
                  WHERE e.class_id = z.class_id \
                    AND e.student_id = $3::uuid \
                    AND e.status = 'active' \
                    AND e.deleted_at IS NULL) AS enrolled \
         FROM quizzes z JOIN classes c ON c.id = z.class_id \
         WHERE z.id = $1::uuid AND z.center_id = $2::uuid \
           AND z.status = 'published' \
           AND z.deleted_at IS NULL AND c.deleted_at IS NULL",
    )
    .bind(quiz_id)
    .bind(center_id)
    .bind(student_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => Ok((row.try_get("quiz_kind")?, row.try_get("enrolled")?)),
        None => Err(quiz_not_found()),
    }
}

fn exam_otp_required(policy: &AntiAbusePolicy, quiz_kind: &str) -> bool {
    policy.exam_otp_enabled && is_important_quiz_kind(quiz_kind)
}

fn exam_otp_invalid() -> ApiError {
    // One answer for a wrong, expired, revoked or consumed
    // code, so the step cannot probe which part failed.
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "EXAM_OTP_INVALID",
        "Exam verification code is invalid or has expired.",
    )
}

/// Delivery seam for the plain exam OTP, mirroring the
/// registration OTP seam: the email/Zalo/SMS channel is an
/// owner decision and not wired yet, so this intentionally
/// sends nothing. The plain code must never be returned by
/// the request response and never logged or audit-logged.
fn deliver_exam_otp(email: &str, code: &str, ttl_minutes: i32) {
    // TODO(notification channel): send `code` to the
    // student's `email` (and/or linked Zalo/SMS) via the
    // channel adapter, stating the `ttl_minutes` validity.
    // Until then the request is audit-logged.
    let _ = (email, code, ttl_minutes);
}

fn exam_otp_hash(state: &AppState, user_id: &str, quiz_id: &str, code: &str) -> String {
    token::hash_one_time_code(
        &state.config.refresh_token_pepper,
        &format!("exam-otp:{user_id}:{quiz_id}"),
        code,
    )
}

#[utoipa::path(
    post,
    path = "/api/v1/quizzes/{id}/exam-otp/request",
    tag = "anti-abuse",
    description = "Request the OTP step before starting an important exam (midterm/final_module) when the center policy enables it: a 6-digit code is issued through the delivery channel (never in this answer), resend-throttled (60s gap, 5/hour, 429 EXAM_OTP_RATE_LIMITED). required=false when the policy is off or the quiz is quick practice. A quiz outside the student's scope answers QUIZ_NOT_FOUND. Audit-logged. Requires permission exam-otp:request (STUDENT).",
    params(("id" = String, Path, description = "Quiz id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Whether an OTP is required, and its validity", body = Envelope<ExamOtpIssued>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn request_exam_otp(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(quiz_id): Path<String>,
) -> Result<Json<Envelope<ExamOtpIssued>>, ApiError> {
    let (caller, center_id) =
        require_anti_abuse(&state, &headers, "exam-otp:request", &STUDENT_ROLES).await?;
    let (quiz_kind, enrolled) =
        load_exam_quiz_scope(&state, &center_id, &quiz_id, caller.user_id()).await?;
    if !enrolled {
        return Err(quiz_not_found());
    }
    let policy = load_policy(&state, &center_id).await?;
    if !exam_otp_required(&policy, &quiz_kind) {
        return Ok(Envelope::ok(ExamOtpIssued {
            required: false,
            channel: "email".to_string(),
            expires_in_seconds: 0,
            resend_after_seconds: 0,
        }));
    }
    let (issued_last_hour, seconds_since_last_issue) = sqlx::query_as::<_, (i64, Option<i64>)>(
        "SELECT count(*) FILTER (WHERE created_at > now() - interval '1 hour'), \
                extract(epoch FROM now() - max(created_at))::bigint \
         FROM exam_otp_codes \
         WHERE center_id = $1::uuid AND user_id = $2::uuid \
           AND quiz_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&quiz_id)
    .fetch_one(&state.pool)
    .await?;
    if !service::one_time_code_issue_allowed(
        issued_last_hour,
        seconds_since_last_issue,
        EXAM_OTP_MIN_INTERVAL_SECONDS,
        EXAM_OTP_MAX_PER_HOUR,
    ) {
        let retry_after = seconds_since_last_issue.map_or(3600, |seconds| {
            (EXAM_OTP_MIN_INTERVAL_SECONDS - seconds).clamp(1, 3600)
        });
        return Err(ApiError::too_many_requests(
            "EXAM_OTP_RATE_LIMITED",
            "Please wait before requesting another exam verification code.",
            retry_after.cast_unsigned(),
        ));
    }
    let email = sqlx::query_scalar::<_, String>("SELECT email FROM users WHERE id = $1::uuid")
        .bind(caller.user_id())
        .fetch_one(&state.pool)
        .await?;
    let code = token::generate_otp_code();
    let code_hash = exam_otp_hash(&state, caller.user_id(), &quiz_id, &code);
    let mut tx = state.pool.begin().await?;
    // At most one live code per student + quiz.
    sqlx::query(
        "UPDATE exam_otp_codes SET revoked_at = now(), updated_at = now() \
         WHERE center_id = $1::uuid AND user_id = $2::uuid \
           AND quiz_id = $3::uuid AND consumed_at IS NULL \
           AND revoked_at IS NULL AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&quiz_id)
    .execute(&mut *tx)
    .await?;
    let otp_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO exam_otp_codes (center_id, user_id, quiz_id, \
             code_hash, channel, expires_at, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, 'email', \
             now() + make_interval(mins => $5), $2::uuid, $2::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&quiz_id)
    .bind(&code_hash)
    .bind(EXAM_OTP_TTL_MINUTES)
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "exam_otp.requested",
        "exam_otp_code",
        &otp_id,
    )
    .await?;
    tx.commit().await?;
    deliver_exam_otp(&email, &code, EXAM_OTP_TTL_MINUTES);
    Ok(Envelope::ok(ExamOtpIssued {
        required: true,
        channel: "email".to_string(),
        expires_in_seconds: i64::from(EXAM_OTP_TTL_MINUTES) * 60,
        resend_after_seconds: EXAM_OTP_MIN_INTERVAL_SECONDS,
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/quizzes/{id}/exam-otp/verify",
    tag = "anti-abuse",
    description = "Prove the exam-entry OTP for one important exam; the verification then stays usable for starting the attempt for 15 minutes and is consumed exactly once by the start. Wrong/expired/revoked codes answer one EXAM_OTP_INVALID and count atomically toward the attempt limit. required=false/verified=true when no OTP step applies. Audit-logged. Requires permission exam-otp:verify (STUDENT).",
    params(("id" = String, Path, description = "Quiz id")),
    request_body = ExamOtpVerifyRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Verification result", body = Envelope<ExamOtpVerified>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn verify_exam_otp(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(quiz_id): Path<String>,
    Json(request): Json<ExamOtpVerifyRequest>,
) -> Result<Json<Envelope<ExamOtpVerified>>, ApiError> {
    let (caller, center_id) =
        require_anti_abuse(&state, &headers, "exam-otp:verify", &STUDENT_ROLES).await?;
    let (quiz_kind, enrolled) =
        load_exam_quiz_scope(&state, &center_id, &quiz_id, caller.user_id()).await?;
    if !enrolled {
        return Err(quiz_not_found());
    }
    let policy = load_policy(&state, &center_id).await?;
    if !exam_otp_required(&policy, &quiz_kind) {
        return Ok(Envelope::ok(ExamOtpVerified {
            required: false,
            verified: true,
            valid_for_seconds: 0,
        }));
    }
    let code = request.code.trim();
    if !service::is_valid_otp_format(code) {
        return Err(exam_otp_invalid());
    }
    let row = sqlx::query(
        "SELECT id::text AS id, code_hash FROM exam_otp_codes \
         WHERE center_id = $1::uuid AND user_id = $2::uuid \
           AND quiz_id = $3::uuid AND verified_at IS NULL \
           AND consumed_at IS NULL AND revoked_at IS NULL \
           AND deleted_at IS NULL AND expires_at > now() \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&quiz_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(exam_otp_invalid());
    };
    let otp_id: String = row.try_get("id")?;
    let stored_hash: String = row.try_get("code_hash")?;
    let candidate = exam_otp_hash(&state, caller.user_id(), &quiz_id, code);
    if !token::constant_time_eq(&candidate, &stored_hash) {
        sqlx::query(
            "UPDATE exam_otp_codes \
             SET attempt_count = attempt_count + 1, \
                 revoked_at = CASE \
                     WHEN attempt_count + 1 >= $2 THEN now() \
                     ELSE revoked_at END, \
                 updated_at = now() \
             WHERE id = $1::uuid AND verified_at IS NULL \
               AND consumed_at IS NULL AND revoked_at IS NULL \
               AND expires_at > now()",
        )
        .bind(&otp_id)
        .bind(EXAM_OTP_MAX_ATTEMPTS)
        .execute(&state.pool)
        .await?;
        return Err(exam_otp_invalid());
    }
    let mut tx = state.pool.begin().await?;
    let verified = sqlx::query(
        "UPDATE exam_otp_codes \
         SET verified_at = now(), updated_at = now(), \
             updated_by = $2::uuid \
         WHERE id = $1::uuid AND verified_at IS NULL \
           AND consumed_at IS NULL AND revoked_at IS NULL \
           AND expires_at > now()",
    )
    .bind(&otp_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if verified.rows_affected() == 0 {
        return Err(exam_otp_invalid());
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "exam_otp.verified",
        "exam_otp_code",
        &otp_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(ExamOtpVerified {
        required: true,
        verified: true,
        valid_for_seconds: i64::from(EXAM_OTP_VERIFIED_VALID_MINUTES) * 60,
    }))
}

/// Consumes one verified exam OTP inside the attempt-start
/// transaction, or refuses the start. Policy off / quick
/// quiz passes untouched; an in-progress attempt never
/// reaches this (the caller returns it first), so a student
/// already inside the exam is never re-gated.
pub(crate) async fn consume_exam_otp_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    quiz_id: &str,
    quiz_kind: &str,
) -> Result<(), ApiError> {
    if !is_important_quiz_kind(quiz_kind) {
        return Ok(());
    }
    let enabled = sqlx::query_scalar::<_, bool>(
        "SELECT exam_otp_enabled FROM anti_abuse_policies \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?
    .unwrap_or(false);
    if !enabled {
        return Ok(());
    }
    let consumed_id = sqlx::query_scalar::<_, String>(
        "UPDATE exam_otp_codes \
         SET consumed_at = now(), updated_at = now(), \
             updated_by = $2::uuid \
         WHERE id = ( \
             SELECT id FROM exam_otp_codes \
             WHERE center_id = $1::uuid AND user_id = $2::uuid \
               AND quiz_id = $3::uuid \
               AND verified_at IS NOT NULL \
               AND verified_at > now() - make_interval(mins => $4) \
               AND consumed_at IS NULL AND revoked_at IS NULL \
               AND deleted_at IS NULL \
             ORDER BY verified_at DESC LIMIT 1) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(user_id)
    .bind(quiz_id)
    .bind(EXAM_OTP_VERIFIED_VALID_MINUTES)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(otp_id) = consumed_id else {
        let mut error = ApiError::new(
            StatusCode::FORBIDDEN,
            "EXAM_OTP_REQUIRED",
            "Verify the exam OTP before starting this exam.",
        );
        error.details = Some(serde_json::json!({ "quizId": quiz_id }));
        return Err(error);
    };
    audit_tx(
        tx,
        center_id,
        user_id,
        "exam_otp.consumed",
        "exam_otp_code",
        &otp_id,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> AntiAbusePolicy {
        AntiAbusePolicy {
            captcha_enabled: true,
            captcha_on_register: true,
            exam_otp_enabled: true,
            ..default_policy()
        }
    }

    #[test]
    fn default_policy_enforces_nothing() {
        let policy = default_policy();
        assert!(!captcha_required(&policy, "register", 99));
        assert!(!captcha_required(&policy, "login", 99));
        assert!(!exam_otp_required(&policy, "final_module"));
    }

    #[test]
    fn register_challenge_only_when_center_opts_in() {
        assert!(captcha_required(&policy(), "register", 0));
        let opted_out = AntiAbusePolicy {
            captcha_on_register: false,
            ..policy()
        };
        assert!(!captcha_required(&opted_out, "register", 99));
    }

    #[test]
    fn login_challenge_only_after_failure_threshold() {
        let policy = policy();
        assert!(!captcha_required(&policy, "login", 0));
        assert!(!captcha_required(&policy, "login", 2));
        assert!(captcha_required(&policy, "login", 3));
        assert!(captcha_required(&policy, "login", 10));
    }

    #[test]
    fn unavailable_external_provider_falls_back_to_local() {
        assert_eq!(effective_provider("local", None), ("local", false));
        // Fail-open: selecting an external provider without a
        // working adapter never hard-blocks; the local
        // challenge serves instead and says so.
        assert_eq!(effective_provider("external", None), ("local", true));
        assert_eq!(
            effective_provider("external", Some("secret")),
            ("local", true)
        );
    }

    #[test]
    fn only_important_exams_are_otp_gated() {
        let policy = policy();
        assert!(exam_otp_required(&policy, "midterm"));
        assert!(exam_otp_required(&policy, "final_module"));
        assert!(!exam_otp_required(&policy, "quick"));
    }

    #[test]
    fn arithmetic_challenge_answer_matches_prompt() {
        for draw in [
            [0u8, 0, 0],
            [1, 200, 90],
            [2, 7, 5],
            [0, 255, 255],
            [1, 0, 255],
        ] {
            let (prompt, answer) = arithmetic_challenge(draw);
            assert!(prompt.ends_with("= ?"), "{prompt}");
            assert!(answer >= 0, "{prompt} -> {answer}");
        }
        assert_eq!(
            arithmetic_challenge([0, 5, 3]),
            ("7 + 5 = ?".to_string(), 12)
        );
        assert_eq!(
            arithmetic_challenge([2, 1, 2]),
            ("3 × 4 = ?".to_string(), 12)
        );
    }

    #[test]
    fn answer_normalization_accepts_plain_integers_only() {
        assert_eq!(normalize_answer(" 12 "), Some("12".to_string()));
        assert_eq!(normalize_answer("+12"), Some("12".to_string()));
        assert_eq!(normalize_answer("012"), Some("12".to_string()));
        assert_eq!(normalize_answer(""), None);
        assert_eq!(normalize_answer("twelve"), None);
        assert_eq!(normalize_answer("1.5"), None);
    }
}
