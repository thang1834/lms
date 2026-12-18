//! Runtime configuration loaded from environment variables.
//!
//! Required settings fail fast at startup so a misconfigured deployment
//! never serves traffic with silent defaults. Secrets have no defaults and
//! are never printed: this struct intentionally does not derive `Debug`.

use std::env;

/// Minimum length for the JWT signing key (HS256 needs a strong secret).
const JWT_SIGNING_KEY_MIN_LENGTH: usize = 32;
/// Minimum length for the refresh-token pepper.
const REFRESH_TOKEN_PEPPER_MIN_LENGTH: usize = 16;
/// Minimum length for the optional metrics scrape token.
const METRICS_TOKEN_MIN_LENGTH: usize = 16;

/// Application configuration. `Debug` is implemented manually below and
/// redacts every secret field.
#[derive(Clone)]
pub struct AppConfig {
    /// PostgreSQL connection string.
    pub database_url: String,
    /// HTTP bind port (`APP_PORT`, falling back to the conventional `PORT`).
    pub port: u16,
    /// Maximum number of pooled PostgreSQL connections.
    pub database_pool_max_connections: u32,
    /// Secret key signing JWT access tokens (`JWT_SIGNING_KEY`).
    pub jwt_signing_key: String,
    /// Server-side pepper mixed into stored refresh-token hashes
    /// (`REFRESH_TOKEN_PEPPER`).
    pub refresh_token_pepper: String,
    /// AES-256 key encrypting stored TOTP secrets
    /// (`TOTP_ENCRYPTION_KEY`, 64 hex characters). Required even before
    /// anyone enrolls, so enabling two-factor authentication never
    /// discovers a missing key mid-flow; losing or rotating it without
    /// re-encrypting makes enrolled secrets unreadable, so it belongs
    /// in the secret store with the same care as the JWT signing key.
    pub totp_encryption_key: String,
    /// Access-token lifetime in minutes (`ACCESS_TOKEN_TTL_MINUTES`).
    pub access_token_ttl_minutes: u64,
    /// Refresh-token (session) lifetime in days (`REFRESH_TOKEN_TTL_DAYS`).
    pub refresh_token_ttl_days: i32,
    /// Failed logins before the attempted identity is temporarily locked
    /// (`LOGIN_MAX_FAILED_ATTEMPTS`). The threshold is operational
    /// configuration, tuned from staging measurements (security rules,
    /// section 14), not a product constant.
    pub login_max_failed_attempts: u32,
    /// Temporary login lockout length in minutes (`LOGIN_LOCKOUT_MINUTES`);
    /// also the window after which old failures stop counting.
    pub login_lockout_minutes: u32,
    /// Browser origins allowed to read API responses cross-origin
    /// (`CORS_ALLOWED_ORIGINS`, comma-separated). Empty means no
    /// cross-origin browser access; same-origin and native app calls are
    /// unaffected. Wildcards are rejected at startup (security rules,
    /// section 5: explicit allowlist per environment, never `*` for an
    /// authenticated API).
    pub cors_allowed_origins: Vec<String>,
    /// Requests allowed per peer IP and sensitive auth endpoint within
    /// one window (`AUTH_RATE_LIMIT_MAX_REQUESTS`, platform rules,
    /// section 6). Operational configuration like the login lockout
    /// threshold: a center behind one NAT address may need a higher
    /// value, tuned from measurements rather than guessed in code.
    pub auth_rate_limit_max_requests: u32,
    /// Fixed-window length in seconds for the auth rate limit
    /// (`AUTH_RATE_LIMIT_WINDOW_SECONDS`).
    pub auth_rate_limit_window_seconds: u64,
    /// Bearer token a Prometheus scraper must present to read `/metrics`
    /// (`METRICS_TOKEN`). Unset disables the endpoint entirely (it answers
    /// the generic 404), because metrics reveal route shapes and traffic
    /// volumes and must never be public by default (observability rules,
    /// section 3: internal endpoint, protected by network or auth).
    pub metrics_token: Option<String>,
    /// Hard per-request timeout in seconds (`REQUEST_TIMEOUT_SECONDS`).
    /// A handler that has not answered within this budget is cancelled
    /// and the client gets `504 REQUEST_TIMEOUT` instead of hanging
    /// until a proxy or the process supervisor gives up; it also bounds
    /// how long graceful shutdown can wait for in-flight requests.
    pub request_timeout_seconds: u64,
    /// Whether `GET /api/v1/openapi.json` serves the generated `OpenAPI`
    /// document (`OPENAPI_ENABLED`). Defaults to off: the document holds
    /// schema details only, but security rules section 7 makes public
    /// `OpenAPI` an explicit owner decision, so each environment opts in
    /// deliberately (development and staging on, production off unless
    /// the owner decides otherwise). When off, the route answers the
    /// generic 404 like an unknown path.
    pub openapi_enabled: bool,
    /// `Strict-Transport-Security` max-age in seconds
    /// (`HSTS_MAX_AGE_SECONDS`, phase 9 hardening, issue
    /// #13). Defaults to `0` (header absent): security rules
    /// section 5 puts HSTS only on a real HTTPS environment,
    /// and the backend cannot tell whether TLS terminates in
    /// front of it, so the operator opts in deliberately once
    /// HTTPS is live (for example `31536000` for one year).
    /// The emitted value is `max-age=<seconds>` only — no
    /// `includeSubDomains` and no `preload`, because both
    /// reach beyond this API host and preload is effectively
    /// irreversible; widening them is a separate owner call.
    pub hsts_max_age_seconds: u64,
    /// First platform admin to bootstrap at startup
    /// (`BOOTSTRAP_PLATFORM_ADMIN_EMAIL` / `_PASSWORD` / `_FULL_NAME`).
    /// `None` skips bootstrap with a warning; once any platform admin
    /// exists the values are ignored, and the temporary password must
    /// be changed at first sign-in. There is no default account.
    pub bootstrap_platform_admin: Option<BootstrapPlatformAdmin>,
    /// Whether the fictional demo center is seeded at startup
    /// (`SEED_DEMO_DATA`). Off by default; production never enables it.
    pub seed_demo_data: bool,
    /// Temporary password for the demo sample accounts
    /// (`SEED_DEMO_PASSWORD`), required only when demo seeding is on.
    /// Operator-chosen, never defaulted, redacted in `Debug`.
    pub seed_demo_password: Option<String>,
    /// Directory of the local media-storage adapter holding
    /// voice-note feedback audio (`VOICE_FEEDBACK_STORAGE_DIR`).
    /// Unset disables recording/playback with
    /// `503 STORAGE_UNAVAILABLE`: the production MinIO/S3 store
    /// is an owner infrastructure decision that has not been
    /// made yet, and the local directory is a development /
    /// single-node-trial adapter, not a silent production
    /// default. See `crate::storage`.
    pub voice_feedback_storage_dir: Option<String>,
    /// Days a voice note stays playable before it expires
    /// (`VOICE_FEEDBACK_RETENTION_DAYS`, default 180). The
    /// default is an explicit assumption pending the center's
    /// media-retention decision (privacy frame: recordings are
    /// kept only until grading plus the appeal window); the
    /// value is stamped on each note at creation, so changing
    /// it never shortens notes already recorded.
    pub voice_feedback_retention_days: i32,
    /// `VietQR`/Casso payment settings (`PAYMENT_BANK_BIN`,
    /// `PAYMENT_ACCOUNT_NUMBER`, `PAYMENT_ACCOUNT_NAME`,
    /// `PAYMENT_WEBHOOK_SECRET`, `PAYMENT_ORDER_TTL_MINUTES`).
    /// `None` disables paid checkout and the payment webhook
    /// with `503 PAYMENT_NOT_CONFIGURED` (free enrollment
    /// still works); a half-configured set fails fast at
    /// startup. One beneficiary account per deployment for
    /// now, an explicit assumption pending the owner's
    /// per-center payment-account decision (ADR-0011).
    pub payment: Option<PaymentConfig>,
    /// Secret of the external CAPTCHA provider adapter
    /// (`CAPTCHA_PROVIDER_SECRET`, feature 102). Unset is the
    /// normal state until the owner picks a provider
    /// (Turnstile/hCaptcha/...) and supplies credentials: a
    /// center policy selecting the `external` adapter then
    /// finds it unavailable and CAPTCHA challenges fail open
    /// instead of blocking real users. Redacted in `Debug`.
    pub captcha_provider_secret: Option<String>,
    /// Background notification scheduler settings
    /// (`NOTIFICATION_SCHEDULER_ENABLED`,
    /// `NOTIFICATION_SCHEDULER_INTERVAL_SECONDS`,
    /// `NOTIFICATION_REMINDER_LEAD_MINUTES`,
    /// `NOTIFICATION_TEACHER_LATE_THRESHOLD_MINUTES`): the
    /// worker that reminds students/teacher/assistant about
    /// upcoming sessions and alerts coordinators plus the
    /// teacher when no teacher check-in lands after the
    /// scheduled start. Enabled by default because the
    /// reminders are the product behaviour, not an opt-in
    /// integration; an operator can still switch it off per
    /// deployment (for example a read-only replica). The
    /// numeric defaults are explicit assumptions pending
    /// the owner's decision, documented on
    /// [`NotificationSchedulerConfig`].
    pub notification_scheduler: NotificationSchedulerConfig,
}

/// Background notification scheduler configuration (phase 9,
/// issue #13). Every value is operational configuration with
/// a documented default assumption, tunable per deployment
/// without a code change; none of them is a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationSchedulerConfig {
    /// Whether the worker runs at all
    /// (`NOTIFICATION_SCHEDULER_ENABLED`, default `true`).
    pub enabled: bool,
    /// Seconds between scans
    /// (`NOTIFICATION_SCHEDULER_INTERVAL_SECONDS`, default
    /// 60): frequent enough that a 10-minute late alert is
    /// never more than about a minute behind, cheap enough
    /// for the indexed session window queries.
    pub interval_seconds: u64,
    /// Minutes before the scheduled start at which the
    /// session reminder becomes due
    /// (`NOTIFICATION_REMINDER_LEAD_MINUTES`, default 60).
    /// One reminder per recipient per session, guarded by
    /// the notification dedupe key; a session created or a
    /// student enrolled inside the window is reminded on
    /// the next scan.
    pub reminder_lead_minutes: i64,
    /// Minutes after the scheduled start without a teacher
    /// check-in before the late alert fires
    /// (`NOTIFICATION_TEACHER_LATE_THRESHOLD_MINUTES`,
    /// default 10, the same threshold as the coordinator
    /// today-board watchdog FR-COORD-SHIFT-02; raising it
    /// here delays only the notification, not the board
    /// flag).
    pub teacher_late_threshold_minutes: i64,
    /// Minutes after the scheduled start by which student
    /// attendance should be fully marked before the
    /// headcount alert fires
    /// (`NOTIFICATION_HEADCOUNT_THRESHOLD_MINUTES`, default
    /// 15, an operational assumption pending the owner's
    /// decision).
    pub headcount_threshold_minutes: i64,
    /// Whether the scan also judges the recorded backup
    /// evidence and alerts platform operators while the
    /// computed backup status is warning or critical
    /// (`NOTIFICATION_BACKUP_ALERT_ENABLED`, default
    /// `true`, FR-BACKUP-01/02). Separate from `enabled` so
    /// an operator can silence backup alerts (for example
    /// while the external backup job is being set up and
    /// the registry is still empty) without losing session
    /// reminders; the once-per-day dedupe already bounds
    /// the volume either way.
    pub backup_alert_enabled: bool,
}

/// Beneficiary bank account and webhook secret for course
/// checkout (phase 8, FR-CRS-03/04). The webhook secret is
/// redacted in `Debug` and never committed; it lives in the
/// environment secret store (external-integrations.md 2.2).
#[derive(Clone)]
pub struct PaymentConfig {
    /// Six-digit Napas bank BIN, for example `970436`.
    pub bank_bin: String,
    /// Beneficiary account number receiving transfers.
    pub account_number: String,
    /// Beneficiary account holder name shown at checkout.
    pub account_name: String,
    /// Shared secret authenticating Casso webhooks
    /// (`Secure-Token` header or HMAC-SHA256 signature).
    pub webhook_secret: String,
    /// Minutes a pending order stays payable before it
    /// expires (default 30, an explicit assumption pending
    /// the owner's decision).
    pub order_ttl_minutes: i64,
}

impl std::fmt::Debug for PaymentConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PaymentConfig")
            .field("bank_bin", &self.bank_bin)
            .field("account_number", &self.account_number)
            .field("account_name", &self.account_name)
            .field("webhook_secret", &"<redacted>")
            .field("order_ttl_minutes", &self.order_ttl_minutes)
            .finish()
    }
}

/// Environment-provided first platform admin. `Debug` is manual and
/// redacts the temporary password.
#[derive(Clone)]
pub struct BootstrapPlatformAdmin {
    pub email: String,
    pub password: String,
    pub full_name: String,
}

impl std::fmt::Debug for BootstrapPlatformAdmin {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BootstrapPlatformAdmin")
            .field("email", &self.email)
            .field("password", &"<redacted>")
            .field("full_name", &self.full_name)
            .finish()
    }
}

impl std::fmt::Debug for AppConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AppConfig")
            .field("database_url", &"<redacted>")
            .field("port", &self.port)
            .field(
                "database_pool_max_connections",
                &self.database_pool_max_connections,
            )
            .field("jwt_signing_key", &"<redacted>")
            .field("refresh_token_pepper", &"<redacted>")
            .field("totp_encryption_key", &"<redacted>")
            .field("access_token_ttl_minutes", &self.access_token_ttl_minutes)
            .field("refresh_token_ttl_days", &self.refresh_token_ttl_days)
            .field("login_max_failed_attempts", &self.login_max_failed_attempts)
            .field("login_lockout_minutes", &self.login_lockout_minutes)
            .field("cors_allowed_origins", &self.cors_allowed_origins)
            .field(
                "auth_rate_limit_max_requests",
                &self.auth_rate_limit_max_requests,
            )
            .field(
                "auth_rate_limit_window_seconds",
                &self.auth_rate_limit_window_seconds,
            )
            .field(
                "metrics_token",
                &self.metrics_token.as_ref().map(|_| "<redacted>"),
            )
            .field("request_timeout_seconds", &self.request_timeout_seconds)
            .field("openapi_enabled", &self.openapi_enabled)
            .field("hsts_max_age_seconds", &self.hsts_max_age_seconds)
            .field("bootstrap_platform_admin", &self.bootstrap_platform_admin)
            .field("seed_demo_data", &self.seed_demo_data)
            .field(
                "seed_demo_password",
                &self.seed_demo_password.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "voice_feedback_storage_dir",
                &self.voice_feedback_storage_dir,
            )
            .field(
                "voice_feedback_retention_days",
                &self.voice_feedback_retention_days,
            )
            .field("payment", &self.payment)
            .field(
                "captcha_provider_secret",
                &self.captcha_provider_secret.as_ref().map(|_| "<redacted>"),
            )
            .field("notification_scheduler", &self.notification_scheduler)
            .finish()
    }
}

impl AppConfig {
    /// Loads configuration from the environment.
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(|name| env::var(name).ok())
    }

    /// Builds configuration from a lookup function so parsing stays testable
    /// without mutating process environment in tests.
    fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let database_url = lookup("DATABASE_URL")
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "DATABASE_URL is required".to_string())?;
        let port = lookup("APP_PORT")
            .or_else(|| lookup("PORT"))
            .unwrap_or_else(|| "8080".to_string())
            .parse::<u16>()
            .map_err(|_| "APP_PORT/PORT must be a valid port number".to_string())?;
        let database_pool_max_connections = lookup("DATABASE_POOL_MAX_CONNECTIONS")
            .unwrap_or_else(|| "10".to_string())
            .parse::<u32>()
            .ok()
            .filter(|value| *value > 0)
            .ok_or_else(|| "DATABASE_POOL_MAX_CONNECTIONS must be a positive number".to_string())?;
        let jwt_signing_key =
            required_secret(&lookup, "JWT_SIGNING_KEY", JWT_SIGNING_KEY_MIN_LENGTH)?;
        let refresh_token_pepper = required_secret(
            &lookup,
            "REFRESH_TOKEN_PEPPER",
            REFRESH_TOKEN_PEPPER_MIN_LENGTH,
        )?;
        let totp_encryption_key = required_hex_key(&lookup, "TOTP_ENCRYPTION_KEY", 32)?;
        let access_token_ttl_minutes = lookup("ACCESS_TOKEN_TTL_MINUTES")
            .unwrap_or_else(|| "15".to_string())
            .parse::<u64>()
            .ok()
            .filter(|value| *value > 0)
            .ok_or_else(|| "ACCESS_TOKEN_TTL_MINUTES must be a positive number".to_string())?;
        let refresh_token_ttl_days = lookup("REFRESH_TOKEN_TTL_DAYS")
            .unwrap_or_else(|| "30".to_string())
            .parse::<i32>()
            .ok()
            .filter(|value| *value > 0)
            .ok_or_else(|| "REFRESH_TOKEN_TTL_DAYS must be a positive number".to_string())?;
        let login_max_failed_attempts = lookup("LOGIN_MAX_FAILED_ATTEMPTS")
            .unwrap_or_else(|| "5".to_string())
            .parse::<u32>()
            .ok()
            .filter(|value| (1..=100).contains(value))
            .ok_or_else(|| {
                "LOGIN_MAX_FAILED_ATTEMPTS must be a number between 1 and 100".to_string()
            })?;
        let login_lockout_minutes = lookup("LOGIN_LOCKOUT_MINUTES")
            .unwrap_or_else(|| "15".to_string())
            .parse::<u32>()
            .ok()
            .filter(|value| (1..=1440).contains(value))
            .ok_or_else(|| {
                "LOGIN_LOCKOUT_MINUTES must be a number between 1 and 1440".to_string()
            })?;
        let cors_allowed_origins =
            parse_cors_allowed_origins(lookup("CORS_ALLOWED_ORIGINS").as_deref())?;
        let auth_rate_limit_max_requests = lookup("AUTH_RATE_LIMIT_MAX_REQUESTS")
            .unwrap_or_else(|| "30".to_string())
            .parse::<u32>()
            .ok()
            .filter(|value| (1..=10_000).contains(value))
            .ok_or_else(|| {
                "AUTH_RATE_LIMIT_MAX_REQUESTS must be a number between 1 and 10000".to_string()
            })?;
        let auth_rate_limit_window_seconds = lookup("AUTH_RATE_LIMIT_WINDOW_SECONDS")
            .unwrap_or_else(|| "60".to_string())
            .parse::<u64>()
            .ok()
            .filter(|value| (1..=3600).contains(value))
            .ok_or_else(|| {
                "AUTH_RATE_LIMIT_WINDOW_SECONDS must be a number between 1 and 3600".to_string()
            })?;
        let metrics_token = match lookup("METRICS_TOKEN").filter(|value| !value.trim().is_empty()) {
            Some(value) if value.chars().count() >= METRICS_TOKEN_MIN_LENGTH => Some(value),
            Some(_) => {
                return Err(format!(
                    "METRICS_TOKEN must be at least {METRICS_TOKEN_MIN_LENGTH} characters"
                ))
            }
            None => None,
        };
        let request_timeout_seconds = lookup("REQUEST_TIMEOUT_SECONDS")
            .unwrap_or_else(|| "30".to_string())
            .parse::<u64>()
            .ok()
            .filter(|value| (1..=300).contains(value))
            .ok_or_else(|| {
                "REQUEST_TIMEOUT_SECONDS must be a number between 1 and 300".to_string()
            })?;
        let voice_feedback_storage_dir = lookup("VOICE_FEEDBACK_STORAGE_DIR")
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let voice_feedback_retention_days = lookup("VOICE_FEEDBACK_RETENTION_DAYS")
            .unwrap_or_else(|| "180".to_string())
            .parse::<i32>()
            .ok()
            .filter(|value| (1..=3650).contains(value))
            .ok_or_else(|| {
                "VOICE_FEEDBACK_RETENTION_DAYS must be a number between 1 and 3650".to_string()
            })?;
        let seed_demo_data = parse_bool_flag(&lookup, "SEED_DEMO_DATA")?;
        let seed_demo_password = if seed_demo_data {
            Some(required_temporary_password(&lookup, "SEED_DEMO_PASSWORD")?)
        } else {
            // Do not retain a demo password that will not be used.
            None
        };
        Ok(Self {
            database_url,
            port,
            database_pool_max_connections,
            jwt_signing_key,
            refresh_token_pepper,
            totp_encryption_key,
            access_token_ttl_minutes,
            refresh_token_ttl_days,
            login_max_failed_attempts,
            login_lockout_minutes,
            cors_allowed_origins,
            auth_rate_limit_max_requests,
            auth_rate_limit_window_seconds,
            metrics_token,
            request_timeout_seconds,
            openapi_enabled: parse_openapi_enabled(lookup("OPENAPI_ENABLED").as_deref())?,
            hsts_max_age_seconds: lookup("HSTS_MAX_AGE_SECONDS")
                .unwrap_or_else(|| "0".to_string())
                .parse::<u64>()
                .ok()
                .filter(|value| *value <= 63_072_000)
                .ok_or_else(|| {
                    "HSTS_MAX_AGE_SECONDS must be a number between 0 and 63072000".to_string()
                })?,
            bootstrap_platform_admin: parse_bootstrap_platform_admin(&lookup)?,
            seed_demo_data,
            seed_demo_password,
            voice_feedback_storage_dir,
            voice_feedback_retention_days,
            payment: parse_payment_config(&lookup)?,
            captcha_provider_secret: parse_captcha_provider_secret(&lookup)?,
            notification_scheduler: parse_notification_scheduler_config(&lookup)?,
        })
    }
}

/// Minimum length for operator-chosen temporary passwords (bootstrap
/// platform admin, demo accounts): stronger than the user policy floor
/// because these credentials are typed once into the environment.
const TEMPORARY_PASSWORD_MIN_LENGTH: usize = 12;

/// Minimum length for the payment webhook secret.
const PAYMENT_WEBHOOK_SECRET_MIN_LENGTH: usize = 16;

/// Minimum length for the external CAPTCHA provider secret.
const CAPTCHA_PROVIDER_SECRET_MIN_LENGTH: usize = 16;

/// Parses the background notification scheduler settings.
/// Unlike the opt-in integrations this worker defaults to
/// enabled: reminders and late-teacher alerts are expected
/// product behaviour once deployed, and the dedupe key
/// makes a scan idempotent, so running it is the safe
/// default. A typo in any value fails fast instead of
/// silently disabling or mis-timing alerts.
fn parse_notification_scheduler_config(
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<NotificationSchedulerConfig, String> {
    let boolean = |name: &str| match lookup(name).as_deref().map(str::trim) {
        None | Some("" | "true" | "1") => Ok(true),
        Some("false" | "0") => Ok(false),
        Some(_) => Err(format!("{name} must be true or false")),
    };
    let enabled = boolean("NOTIFICATION_SCHEDULER_ENABLED")?;
    let backup_alert_enabled = boolean("NOTIFICATION_BACKUP_ALERT_ENABLED")?;
    let bounded = |name: &str, default: &str, range: std::ops::RangeInclusive<i64>| {
        lookup(name)
            .unwrap_or_else(|| default.to_string())
            .parse::<i64>()
            .ok()
            .filter(|value| range.contains(value))
            .ok_or_else(|| {
                format!(
                    "{name} must be a number between {} and {}",
                    range.start(),
                    range.end()
                )
            })
    };
    Ok(NotificationSchedulerConfig {
        enabled,
        interval_seconds: u64::try_from(bounded(
            "NOTIFICATION_SCHEDULER_INTERVAL_SECONDS",
            "60",
            10..=3600,
        )?)
        .unwrap_or(60),
        reminder_lead_minutes: bounded("NOTIFICATION_REMINDER_LEAD_MINUTES", "60", 5..=10_080)?,
        teacher_late_threshold_minutes: bounded(
            "NOTIFICATION_TEACHER_LATE_THRESHOLD_MINUTES",
            "10",
            1..=1440,
        )?,
        headcount_threshold_minutes: bounded(
            "NOTIFICATION_HEADCOUNT_THRESHOLD_MINUTES",
            "15",
            1..=1440,
        )?,
        backup_alert_enabled,
    })
}

/// Parses the optional external CAPTCHA provider secret
/// (feature 102). Unset/blank means no external provider is
/// configured, which is a supported state: centers selecting
/// the `external` adapter then fail open. A present but
/// implausibly short value fails fast instead of silently
/// running with a guessable secret.
fn parse_captcha_provider_secret(
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<Option<String>, String> {
    match lookup("CAPTCHA_PROVIDER_SECRET").filter(|value| !value.trim().is_empty()) {
        Some(value) if value.chars().count() >= CAPTCHA_PROVIDER_SECRET_MIN_LENGTH => {
            Ok(Some(value))
        }
        Some(_) => Err(format!(
            "CAPTCHA_PROVIDER_SECRET must be at least \
             {CAPTCHA_PROVIDER_SECRET_MIN_LENGTH} characters"
        )),
        None => Ok(None),
    }
}

/// Parses the optional `VietQR`/Casso payment settings. All
/// four beneficiary/secret values come together or not at
/// all: a half-configured checkout would take money it
/// cannot reconcile, so it fails fast instead. The order
/// TTL is operational configuration with a 30-minute
/// default assumption.
fn parse_payment_config(
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<Option<PaymentConfig>, String> {
    let trimmed = |name: &str| {
        lookup(name)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let bank_bin = trimmed("PAYMENT_BANK_BIN");
    let account_number = trimmed("PAYMENT_ACCOUNT_NUMBER");
    let account_name = trimmed("PAYMENT_ACCOUNT_NAME");
    let webhook_secret = lookup("PAYMENT_WEBHOOK_SECRET").filter(|value| !value.trim().is_empty());
    let order_ttl_minutes = lookup("PAYMENT_ORDER_TTL_MINUTES")
        .unwrap_or_else(|| "30".to_string())
        .parse::<i64>()
        .ok()
        .filter(|value| (1..=10_080).contains(value))
        .ok_or_else(|| {
            "PAYMENT_ORDER_TTL_MINUTES must be a number between 1 and 10080".to_string()
        })?;
    match (bank_bin, account_number, account_name, webhook_secret) {
        (None, None, None, None) => Ok(None),
        (Some(bank_bin), Some(account_number), Some(account_name), Some(webhook_secret)) => {
            if bank_bin.len() != 6 || !bank_bin.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err("PAYMENT_BANK_BIN must be the 6-digit Napas bank BIN".to_string());
            }
            if account_number.len() > 30
                || !account_number
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric())
            {
                return Err(
                    "PAYMENT_ACCOUNT_NUMBER must be at most 30 letters or digits".to_string(),
                );
            }
            if account_name.chars().count() > 100 {
                return Err("PAYMENT_ACCOUNT_NAME must be at most 100 characters".to_string());
            }
            if webhook_secret.chars().count() < PAYMENT_WEBHOOK_SECRET_MIN_LENGTH {
                return Err(format!(
                    "PAYMENT_WEBHOOK_SECRET must be at least \
                     {PAYMENT_WEBHOOK_SECRET_MIN_LENGTH} characters"
                ));
            }
            Ok(Some(PaymentConfig {
                bank_bin,
                account_number,
                account_name,
                webhook_secret,
                order_ttl_minutes,
            }))
        }
        _ => Err(
            "PAYMENT_BANK_BIN, PAYMENT_ACCOUNT_NUMBER, PAYMENT_ACCOUNT_NAME and \
             PAYMENT_WEBHOOK_SECRET must be set together"
                .to_string(),
        ),
    }
}

/// Parses the optional first-platform-admin bootstrap settings. Email
/// and password come as a pair: half-configured bootstrap fails fast
/// instead of silently skipping the only way into a fresh deployment.
fn parse_bootstrap_platform_admin(
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<Option<BootstrapPlatformAdmin>, String> {
    let email = lookup("BOOTSTRAP_PLATFORM_ADMIN_EMAIL")
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());
    let password =
        lookup("BOOTSTRAP_PLATFORM_ADMIN_PASSWORD").filter(|value| !value.trim().is_empty());
    match (email, password) {
        (None, None) => Ok(None),
        (Some(email), Some(password)) => {
            if !is_plausible_email(&email) {
                return Err(
                    "BOOTSTRAP_PLATFORM_ADMIN_EMAIL must be a valid email address".to_string(),
                );
            }
            if password.chars().count() < TEMPORARY_PASSWORD_MIN_LENGTH {
                return Err(format!(
                    "BOOTSTRAP_PLATFORM_ADMIN_PASSWORD must be at least \
                     {TEMPORARY_PASSWORD_MIN_LENGTH} characters"
                ));
            }
            let full_name = lookup("BOOTSTRAP_PLATFORM_ADMIN_FULL_NAME")
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "Quản trị nền tảng".to_string());
            Ok(Some(BootstrapPlatformAdmin {
                email,
                password,
                full_name,
            }))
        }
        _ => Err(
            "BOOTSTRAP_PLATFORM_ADMIN_EMAIL and BOOTSTRAP_PLATFORM_ADMIN_PASSWORD \
             must be set together"
                .to_string(),
        ),
    }
}

/// Reads a required operator-chosen temporary password.
fn required_temporary_password(
    lookup: &impl Fn(&str) -> Option<String>,
    name: &str,
) -> Result<String, String> {
    let value = lookup(name)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{name} is required"))?;
    if value.chars().count() < TEMPORARY_PASSWORD_MIN_LENGTH {
        return Err(format!(
            "{name} must be at least {TEMPORARY_PASSWORD_MIN_LENGTH} characters"
        ));
    }
    Ok(value)
}

/// Parses an opt-in boolean flag: unset/blank/`false`/`0` is off,
/// `true`/`1` is on, anything else fails fast so a typo never silently
/// enables demo data or hides a setting.
fn parse_bool_flag(lookup: &impl Fn(&str) -> Option<String>, name: &str) -> Result<bool, String> {
    match lookup(name).as_deref().map(str::trim) {
        None | Some("" | "false" | "0") => Ok(false),
        Some("true" | "1") => Ok(true),
        Some(_) => Err(format!("{name} must be true or false")),
    }
}

/// Minimal email shape check for configuration values; the account
/// flows apply the full shared validation rules.
fn is_plausible_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !value.contains(char::is_whitespace)
}

/// Parses `OPENAPI_ENABLED`: unset or blank keeps the document hidden;
/// `true`/`1` serve it, `false`/`0` hide it, anything else fails fast
/// so a typo never silently exposes or hides the contract.
fn parse_openapi_enabled(value: Option<&str>) -> Result<bool, String> {
    match value.map(str::trim) {
        None | Some("" | "false" | "0") => Ok(false),
        Some("true" | "1") => Ok(true),
        Some(_) => Err("OPENAPI_ENABLED must be true or false".to_string()),
    }
}

/// Maximum number of CORS origins accepted, so a pasted list gone wrong
/// fails fast instead of silently widening the allowlist.
const CORS_ALLOWED_ORIGINS_MAX: usize = 20;

/// Parses `CORS_ALLOWED_ORIGINS`: a comma-separated list of exact origins
/// (`scheme://host[:port]`, no path, query, fragment or credentials).
/// Unset or blank means no cross-origin browser access. `http`/`https`
/// cover the web app; `tauri://localhost` is the desktop/mobile shell
/// origin. Origins are normalized to lowercase scheme/host and
/// de-duplicated, matching how browsers serialize the `Origin` header.
fn parse_cors_allowed_origins(value: Option<&str>) -> Result<Vec<String>, String> {
    let Some(value) = value.filter(|value| !value.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let mut origins: Vec<String> = Vec::new();
    for entry in value.split(',') {
        let origin = normalize_origin(entry.trim()).ok_or_else(|| {
            "CORS_ALLOWED_ORIGINS must be a comma-separated list of exact origins \
             like https://app.example.com (no wildcard, path or credentials)"
                .to_string()
        })?;
        if !origins.contains(&origin) {
            origins.push(origin);
        }
    }
    if origins.len() > CORS_ALLOWED_ORIGINS_MAX {
        return Err(format!(
            "CORS_ALLOWED_ORIGINS must list at most {CORS_ALLOWED_ORIGINS_MAX} origins"
        ));
    }
    Ok(origins)
}

/// Validates and normalizes one origin, or returns `None` when it is not
/// an exact `scheme://host[:port]` origin.
fn normalize_origin(value: &str) -> Option<String> {
    let (scheme, authority) = value.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https" | "tauri") {
        return None;
    }
    if authority.is_empty() || authority.contains(['/', '?', '#', '@', '*', ' ', '\t']) {
        return None;
    }
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        // Bracketed IPv6 literal, optionally followed by `:port`.
        let (host, rest) = rest.split_once(']')?;
        if host.is_empty()
            || !host
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || matches!(byte, b':' | b'.'))
        {
            return None;
        }
        let port = match rest {
            "" => None,
            rest => Some(rest.strip_prefix(':')?),
        };
        (format!("[{}]", host.to_ascii_lowercase()), port)
    } else {
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        if host.is_empty()
            || host.starts_with(['.', '-'])
            || host.ends_with(['.', '-'])
            || host.contains("..")
            || !host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
        {
            return None;
        }
        (host.to_ascii_lowercase(), port)
    };
    // The Tauri shell only ever presents this one origin; anything else
    // under the scheme is a configuration mistake, not a real client.
    if scheme == "tauri" && host != "localhost" {
        return None;
    }
    match port {
        None => Some(format!("{scheme}://{host}")),
        Some(port) => {
            let port: u16 = port.parse().ok()?;
            if port == 0 {
                return None;
            }
            Some(format!("{scheme}://{host}:{port}"))
        }
    }
}

/// Reads a required secret, rejecting missing or too-short values. The error
/// names the variable and the minimum length, never the value itself.
fn required_secret(
    lookup: &impl Fn(&str) -> Option<String>,
    name: &str,
    min_length: usize,
) -> Result<String, String> {
    let value = lookup(name)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{name} is required"))?;
    if value.chars().count() < min_length {
        return Err(format!("{name} must be at least {min_length} characters"));
    }
    Ok(value)
}

/// Reads a required hex-encoded key of exactly `byte_length` bytes
/// (for example the 32-byte AES-256 TOTP encryption key). The error
/// names the variable and the expected shape, never the value itself.
fn required_hex_key(
    lookup: &impl Fn(&str) -> Option<String>,
    name: &str,
    byte_length: usize,
) -> Result<String, String> {
    let value = lookup(name)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{name} is required"))?;
    let value = value.trim().to_ascii_lowercase();
    if value.len() != byte_length * 2 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!(
            "{name} must be {} hex characters ({} bytes)",
            byte_length * 2,
            byte_length
        ));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const JWT_KEY: &str = "test-jwt-signing-key-0123456789abcdef";
    const PEPPER: &str = "test-refresh-pepper-0123";
    const TOTP_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    fn lookup<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    fn base_pairs() -> Vec<(&'static str, &'static str)> {
        vec![
            ("DATABASE_URL", "postgres://localhost/lms"),
            ("JWT_SIGNING_KEY", JWT_KEY),
            ("REFRESH_TOKEN_PEPPER", PEPPER),
            ("TOTP_ENCRYPTION_KEY", TOTP_KEY),
        ]
    }

    #[test]
    fn requires_database_url() {
        let error = AppConfig::from_lookup(lookup(&[])).unwrap_err();
        assert_eq!(error, "DATABASE_URL is required");
    }

    #[test]
    fn requires_auth_secrets() {
        let error = AppConfig::from_lookup(lookup(&[("DATABASE_URL", "postgres://localhost/lms")]))
            .unwrap_err();
        assert_eq!(error, "JWT_SIGNING_KEY is required");

        let mut pairs = base_pairs();
        pairs[1].1 = "too-short";
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert!(error.contains("JWT_SIGNING_KEY must be at least 32"));
        assert!(!error.contains("too-short"));
    }

    #[test]
    fn requires_a_32_byte_hex_totp_encryption_key() {
        let mut pairs = base_pairs();
        pairs.retain(|(name, _)| *name != "TOTP_ENCRYPTION_KEY");
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert_eq!(error, "TOTP_ENCRYPTION_KEY is required");

        for value in [
            "abcd",
            "zz0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
        ] {
            let mut pairs = base_pairs();
            pairs.retain(|(name, _)| *name != "TOTP_ENCRYPTION_KEY");
            pairs.push(("TOTP_ENCRYPTION_KEY", value));
            let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
            assert!(
                error.contains("TOTP_ENCRYPTION_KEY must be 64 hex"),
                "{error}"
            );
            assert!(!error.contains(value));
        }

        // Uppercase hex is accepted and normalized; the key is redacted
        // in Debug output like every other secret.
        let mut pairs = base_pairs();
        pairs.retain(|(name, _)| *name != "TOTP_ENCRYPTION_KEY");
        pairs.push((
            "TOTP_ENCRYPTION_KEY",
            "000102030405060708090A0B0C0D0E0F101112131415161718191A1B1C1D1E1F",
        ));
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        assert_eq!(config.totp_encryption_key, TOTP_KEY);
        assert!(!format!("{config:?}").contains(TOTP_KEY));
    }

    #[test]
    fn applies_defaults_and_prefers_app_port() {
        let mut pairs = base_pairs();
        pairs.push(("APP_PORT", "9090"));
        pairs.push(("PORT", "8080"));
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        assert_eq!(config.port, 9090);
        assert_eq!(config.database_pool_max_connections, 10);
        assert_eq!(config.access_token_ttl_minutes, 15);
        assert_eq!(config.refresh_token_ttl_days, 30);
        assert_eq!(config.login_max_failed_attempts, 5);
        assert_eq!(config.login_lockout_minutes, 15);
        assert_eq!(config.auth_rate_limit_max_requests, 30);
        assert_eq!(config.auth_rate_limit_window_seconds, 60);
        assert_eq!(config.metrics_token, None);
        assert_eq!(config.request_timeout_seconds, 30);
        assert!(!config.openapi_enabled);
        assert_eq!(config.hsts_max_age_seconds, 0);
        assert!(config.bootstrap_platform_admin.is_none());
        assert!(!config.seed_demo_data);
        assert_eq!(config.seed_demo_password, None);
        // Voice-note storage is off until the owner picks the
        // store; retention defaults to the documented 180 days.
        assert_eq!(config.voice_feedback_storage_dir, None);
        assert_eq!(config.voice_feedback_retention_days, 180);
    }

    #[test]
    fn voice_feedback_storage_is_opt_in_and_retention_is_bounded() {
        let mut pairs = base_pairs();
        pairs.push(("VOICE_FEEDBACK_STORAGE_DIR", "  /var/lib/lms/media  "));
        pairs.push(("VOICE_FEEDBACK_RETENTION_DAYS", "90"));
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        assert_eq!(
            config.voice_feedback_storage_dir.as_deref(),
            Some("/var/lib/lms/media")
        );
        assert_eq!(config.voice_feedback_retention_days, 90);

        for value in ["0", "3651", "soon"] {
            let mut pairs = base_pairs();
            pairs.push(("VOICE_FEEDBACK_RETENTION_DAYS", value));
            let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
            assert!(error.contains("VOICE_FEEDBACK_RETENTION_DAYS"), "{error}");
        }
    }

    #[test]
    fn bootstrap_platform_admin_requires_a_pair_and_strong_password() {
        let mut pairs = base_pairs();
        pairs.push(("BOOTSTRAP_PLATFORM_ADMIN_EMAIL", "Owner@Example.com"));
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert!(error.contains("must be set together"), "{error}");

        let mut pairs = base_pairs();
        pairs.push(("BOOTSTRAP_PLATFORM_ADMIN_EMAIL", "not-an-email"));
        pairs.push(("BOOTSTRAP_PLATFORM_ADMIN_PASSWORD", "temporary-pass-123"));
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert!(error.contains("BOOTSTRAP_PLATFORM_ADMIN_EMAIL"), "{error}");

        let mut pairs = base_pairs();
        pairs.push(("BOOTSTRAP_PLATFORM_ADMIN_EMAIL", "owner@example.com"));
        pairs.push(("BOOTSTRAP_PLATFORM_ADMIN_PASSWORD", "short"));
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert!(error.contains("at least 12"), "{error}");
        assert!(!error.contains("short"));

        let mut pairs = base_pairs();
        pairs.push(("BOOTSTRAP_PLATFORM_ADMIN_EMAIL", " Owner@Example.com "));
        pairs.push(("BOOTSTRAP_PLATFORM_ADMIN_PASSWORD", "temporary-pass-123"));
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        let bootstrap = config.bootstrap_platform_admin.as_ref().unwrap();
        assert_eq!(bootstrap.email, "owner@example.com");
        assert!(!format!("{config:?}").contains("temporary-pass-123"));
    }

    #[test]
    fn demo_seed_is_opt_in_and_requires_its_password() {
        let mut pairs = base_pairs();
        pairs.push(("SEED_DEMO_DATA", "true"));
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert!(error.contains("SEED_DEMO_PASSWORD is required"), "{error}");

        let mut pairs = base_pairs();
        pairs.push(("SEED_DEMO_DATA", "yes"));
        pairs.push(("SEED_DEMO_PASSWORD", "demo-temporary-123"));
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert_eq!(error, "SEED_DEMO_DATA must be true or false");

        let mut pairs = base_pairs();
        pairs.push(("SEED_DEMO_DATA", "true"));
        pairs.push(("SEED_DEMO_PASSWORD", "demo-temporary-123"));
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        assert!(config.seed_demo_data);
        assert!(!format!("{config:?}").contains("demo-temporary-123"));

        // A demo password without the flag is not retained.
        let mut pairs = base_pairs();
        pairs.push(("SEED_DEMO_PASSWORD", "demo-temporary-123"));
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        assert!(!config.seed_demo_data);
        assert_eq!(config.seed_demo_password, None);
    }

    #[test]
    fn metrics_token_is_optional_but_must_be_long_enough() {
        let mut pairs = base_pairs();
        pairs.push(("METRICS_TOKEN", "scrape-token-0123456789"));
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        assert_eq!(
            config.metrics_token.as_deref(),
            Some("scrape-token-0123456789")
        );
        // The token is a secret: Debug output must redact it.
        assert!(!format!("{config:?}").contains("scrape-token"));

        let mut pairs = base_pairs();
        pairs.push(("METRICS_TOKEN", "short"));
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert!(error.contains("METRICS_TOKEN must be at least 16"));
        assert!(!error.contains("short"));

        // Blank means disabled, like unset.
        let mut pairs = base_pairs();
        pairs.push(("METRICS_TOKEN", "  "));
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        assert_eq!(config.metrics_token, None);
    }

    #[test]
    fn parses_auth_rate_limit_and_rejects_out_of_range_values() {
        let mut pairs = base_pairs();
        pairs.push(("AUTH_RATE_LIMIT_MAX_REQUESTS", "120"));
        pairs.push(("AUTH_RATE_LIMIT_WINDOW_SECONDS", "300"));
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        assert_eq!(config.auth_rate_limit_max_requests, 120);
        assert_eq!(config.auth_rate_limit_window_seconds, 300);

        for (name, value) in [
            ("AUTH_RATE_LIMIT_MAX_REQUESTS", "0"),
            ("AUTH_RATE_LIMIT_MAX_REQUESTS", "10001"),
            ("AUTH_RATE_LIMIT_MAX_REQUESTS", "many"),
            ("AUTH_RATE_LIMIT_WINDOW_SECONDS", "0"),
            ("AUTH_RATE_LIMIT_WINDOW_SECONDS", "3601"),
            ("AUTH_RATE_LIMIT_WINDOW_SECONDS", "minute"),
        ] {
            let mut pairs = base_pairs();
            pairs.push((name, value));
            let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
            assert!(error.contains(name), "{name}={value} gave {error:?}");
        }
    }

    #[test]
    fn parses_request_timeout_and_rejects_out_of_range_values() {
        let mut pairs = base_pairs();
        pairs.push(("REQUEST_TIMEOUT_SECONDS", "45"));
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        assert_eq!(config.request_timeout_seconds, 45);

        for value in ["0", "301", "soon"] {
            let mut pairs = base_pairs();
            pairs.push(("REQUEST_TIMEOUT_SECONDS", value));
            let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
            assert!(
                error.contains("REQUEST_TIMEOUT_SECONDS"),
                "{value}: {error}"
            );
        }
    }

    #[test]
    fn rejects_out_of_range_login_lockout() {
        let mut pairs = base_pairs();
        pairs.push(("LOGIN_MAX_FAILED_ATTEMPTS", "0"));
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert!(error.contains("LOGIN_MAX_FAILED_ATTEMPTS"));

        let mut pairs = base_pairs();
        pairs.push(("LOGIN_LOCKOUT_MINUTES", "1441"));
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert!(error.contains("LOGIN_LOCKOUT_MINUTES"));
    }

    #[test]
    fn cors_origins_default_to_no_cross_origin_access() {
        let config = AppConfig::from_lookup(lookup(&base_pairs())).unwrap();
        assert_eq!(config.cors_allowed_origins, Vec::<String>::new());
    }

    #[test]
    fn parses_normalizes_and_deduplicates_cors_origins() {
        let mut pairs = base_pairs();
        pairs.push((
            "CORS_ALLOWED_ORIGINS",
            " http://localhost:3000, HTTPS://App.Example.com:443 ,\
             http://localhost:3000, tauri://localhost, http://[::1]:3000 ",
        ));
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        assert_eq!(
            config.cors_allowed_origins,
            vec![
                "http://localhost:3000",
                "https://app.example.com:443",
                "tauri://localhost",
                "http://[::1]:3000",
            ]
        );
    }

    #[test]
    fn rejects_wildcard_and_non_origin_cors_values() {
        for value in [
            "*",
            "https://*.example.com",
            "https://app.example.com/login",
            "https://user@app.example.com",
            "https://app.example.com?next=/",
            "ftp://app.example.com",
            "tauri://evil.example.com",
            "app.example.com",
            "https://app.example.com,",
            "https://app.example.com:0",
            "https://app.example.com:notaport",
        ] {
            let mut pairs = base_pairs();
            pairs.push(("CORS_ALLOWED_ORIGINS", value));
            let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
            assert!(
                error.contains("CORS_ALLOWED_ORIGINS"),
                "value {value:?} gave error {error:?}"
            );
        }
    }

    #[test]
    fn rejects_zero_pool_size() {
        let mut pairs = base_pairs();
        pairs.push(("DATABASE_POOL_MAX_CONNECTIONS", "0"));
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert!(error.contains("DATABASE_POOL_MAX_CONNECTIONS"));
    }
    #[test]
    fn openapi_enabled_is_opt_in_and_rejects_typos() {
        for (value, expected) in [
            ("true", true),
            ("1", true),
            ("false", false),
            ("0", false),
            ("", false),
        ] {
            let mut pairs = base_pairs();
            pairs.push(("OPENAPI_ENABLED", value));
            let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
            assert_eq!(config.openapi_enabled, expected, "{value}");
        }
        let mut pairs = base_pairs();
        pairs.push(("OPENAPI_ENABLED", "yes"));
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert_eq!(error, "OPENAPI_ENABLED must be true or false");
    }

    #[test]
    fn hsts_max_age_is_opt_in_and_bounded() {
        let mut pairs = base_pairs();
        pairs.push(("HSTS_MAX_AGE_SECONDS", "31536000"));
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        assert_eq!(config.hsts_max_age_seconds, 31_536_000);
        for value in ["-1", "63072001", "one-year"] {
            let mut pairs = base_pairs();
            pairs.push(("HSTS_MAX_AGE_SECONDS", value));
            let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
            assert!(
                error.contains("HSTS_MAX_AGE_SECONDS"),
                "value {value:?} gave error {error:?}"
            );
        }
    }

    #[test]
    fn payment_config_is_all_or_nothing() {
        // Unset disables paid checkout; free enrollment works.
        let config = AppConfig::from_lookup(lookup(&base_pairs())).unwrap();
        assert!(config.payment.is_none());

        // Half-configured fails fast instead of taking money
        // it cannot reconcile.
        let mut pairs = base_pairs();
        pairs.push(("PAYMENT_BANK_BIN", "970436"));
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert!(error.contains("must be set together"), "{error}");

        let mut pairs = base_pairs();
        pairs.extend([
            ("PAYMENT_BANK_BIN", "970436"),
            ("PAYMENT_ACCOUNT_NUMBER", "0123456789"),
            ("PAYMENT_ACCOUNT_NAME", "TRUNG TAM LMS"),
            ("PAYMENT_WEBHOOK_SECRET", "test-webhook-secret-0123"),
        ]);
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        let payment = config.payment.expect("payment configured");
        assert_eq!(payment.bank_bin, "970436");
        assert_eq!(payment.order_ttl_minutes, 30);
        // The secret never reaches Debug output.
        assert!(!format!("{payment:?}").contains("test-webhook-secret"));

        for (name, value) in [
            ("PAYMENT_BANK_BIN", "97043"),
            ("PAYMENT_ACCOUNT_NUMBER", "0123 456"),
            ("PAYMENT_WEBHOOK_SECRET", "short"),
            ("PAYMENT_ORDER_TTL_MINUTES", "0"),
        ] {
            let mut pairs = base_pairs();
            pairs.extend([
                ("PAYMENT_BANK_BIN", "970436"),
                ("PAYMENT_ACCOUNT_NUMBER", "0123456789"),
                ("PAYMENT_ACCOUNT_NAME", "TRUNG TAM LMS"),
                ("PAYMENT_WEBHOOK_SECRET", "test-webhook-secret-0123"),
            ]);
            pairs.retain(|(key, _)| *key != name);
            pairs.push((name, value));
            let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
            assert!(error.contains(name), "{name} gave {error}");
            assert!(!error.contains(value) || name == "PAYMENT_ORDER_TTL_MINUTES");
        }
    }

    #[test]
    fn notification_scheduler_defaults_on_and_is_bounded() {
        // Enabled by default with the documented assumptions:
        // 60-second scans, reminders 60 minutes ahead, late
        // alert at the 10-minute watchdog threshold.
        let config = AppConfig::from_lookup(lookup(&base_pairs())).unwrap();
        assert!(config.notification_scheduler.enabled);
        assert_eq!(config.notification_scheduler.interval_seconds, 60);
        assert_eq!(config.notification_scheduler.reminder_lead_minutes, 60);
        assert_eq!(
            config.notification_scheduler.teacher_late_threshold_minutes,
            10
        );
        assert_eq!(
            config.notification_scheduler.headcount_threshold_minutes,
            15
        );
        assert!(config.notification_scheduler.backup_alert_enabled);

        let mut pairs = base_pairs();
        pairs.extend([
            ("NOTIFICATION_SCHEDULER_ENABLED", "false"),
            ("NOTIFICATION_SCHEDULER_INTERVAL_SECONDS", "120"),
            ("NOTIFICATION_REMINDER_LEAD_MINUTES", "1440"),
            ("NOTIFICATION_TEACHER_LATE_THRESHOLD_MINUTES", "15"),
            ("NOTIFICATION_HEADCOUNT_THRESHOLD_MINUTES", "20"),
            ("NOTIFICATION_BACKUP_ALERT_ENABLED", "false"),
        ]);
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        assert!(!config.notification_scheduler.enabled);
        assert_eq!(config.notification_scheduler.interval_seconds, 120);
        assert_eq!(config.notification_scheduler.reminder_lead_minutes, 1440);
        assert_eq!(
            config.notification_scheduler.teacher_late_threshold_minutes,
            15
        );
        assert_eq!(
            config.notification_scheduler.headcount_threshold_minutes,
            20
        );
        assert!(!config.notification_scheduler.backup_alert_enabled);

        for (name, value) in [
            ("NOTIFICATION_SCHEDULER_ENABLED", "yes"),
            ("NOTIFICATION_SCHEDULER_INTERVAL_SECONDS", "9"),
            ("NOTIFICATION_SCHEDULER_INTERVAL_SECONDS", "3601"),
            ("NOTIFICATION_REMINDER_LEAD_MINUTES", "4"),
            ("NOTIFICATION_REMINDER_LEAD_MINUTES", "soon"),
            ("NOTIFICATION_TEACHER_LATE_THRESHOLD_MINUTES", "0"),
            ("NOTIFICATION_TEACHER_LATE_THRESHOLD_MINUTES", "1441"),
            ("NOTIFICATION_HEADCOUNT_THRESHOLD_MINUTES", "0"),
            ("NOTIFICATION_HEADCOUNT_THRESHOLD_MINUTES", "1441"),
            ("NOTIFICATION_BACKUP_ALERT_ENABLED", "yes"),
        ] {
            let mut pairs = base_pairs();
            pairs.push((name, value));
            let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
            assert!(error.contains(name), "{name}={value} gave {error:?}");
        }
    }

    #[test]
    fn captcha_provider_secret_is_optional_and_redacted() {
        // Unset is the supported no-provider state (feature
        // 102 fail-open), not a startup error.
        let config = AppConfig::from_lookup(lookup(&base_pairs())).unwrap();
        assert!(config.captcha_provider_secret.is_none());

        let mut pairs = base_pairs();
        pairs.push(("CAPTCHA_PROVIDER_SECRET", "test-captcha-secret-0123"));
        let config = AppConfig::from_lookup(lookup(&pairs)).unwrap();
        assert!(config.captcha_provider_secret.is_some());
        assert!(!format!("{config:?}").contains("test-captcha-secret"));

        let mut pairs = base_pairs();
        pairs.push(("CAPTCHA_PROVIDER_SECRET", "short"));
        let error = AppConfig::from_lookup(lookup(&pairs)).unwrap_err();
        assert!(error.contains("CAPTCHA_PROVIDER_SECRET"), "{error}");
    }
}
