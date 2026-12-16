//! Authentication business rules, independent of HTTP and the database.

/// Device categories that each allow one concurrent session per account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceType {
    Mobile,
    Tablet,
    Pc,
}

impl DeviceType {
    /// Parses the device type sent by clients; unknown values are rejected.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "mobile" => Some(Self::Mobile),
            "tablet" => Some(Self::Tablet),
            "pc" => Some(Self::Pc),
            _ => None,
        }
    }

    /// The value stored in `sessions.device_type` (matches its CHECK).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mobile => "mobile",
            Self::Tablet => "tablet",
            Self::Pc => "pc",
        }
    }
}

/// Normalizes the optional center slug into the login-throttle key part:
/// trimmed, lowercased, empty when the client sent none. The same
/// normalization is applied to the user lookup so both agree on identity.
pub fn normalize_center_slug(raw: Option<&str>) -> String {
    raw.map(|slug| slug.trim().to_lowercase())
        .unwrap_or_default()
}

/// Whether a failure count has reached the configured lockout threshold.
/// The attempt that reaches the threshold still answers
/// `INVALID_CREDENTIALS`; the lock applies from the next attempt, which
/// answers `ACCOUNT_LOCKED` (429) until the lockout window passes.
pub fn lock_triggered(failed_attempts: i32, max_failed_attempts: u32) -> bool {
    failed_attempts >= 0 && (failed_attempts as u32) >= max_failed_attempts
}

/// Whether a public endpoint may issue a new one-time code (password
/// reset or registration OTP) for an account,
/// given how many codes were issued inside the trailing hour and how
/// long ago the latest one was issued (`None` when there is none).
///
/// Issuance is throttled per account (security rules, section 10) so the
/// endpoint cannot be used to spam the owner's mailbox or to keep
/// revoking a code the owner is about to use. The throttle is silent:
/// the endpoint answers the same generic success either way, because a
/// distinct "resend too soon" answer would reveal that the account
/// exists.
pub fn one_time_code_issue_allowed(
    issued_last_hour: i64,
    seconds_since_last_issue: Option<i64>,
    min_interval_seconds: i64,
    max_per_hour: i64,
) -> bool {
    if issued_last_hour >= max_per_hour {
        return false;
    }
    match seconds_since_last_issue {
        Some(seconds) => seconds >= min_interval_seconds,
        None => true,
    }
}

/// Role a self-registered account may receive. Registration is open to
/// students and parents only (API specification, section 2.1); staff
/// roles are assigned by an admin, never chosen by the client, so any
/// other value (including a privileged role code) is refused instead of
/// being silently downgraded. Absent or blank means the default,
/// `STUDENT`.
pub fn parse_self_service_role(raw: Option<&str>) -> Option<&'static str> {
    match raw.map(|role| role.trim().to_lowercase()).as_deref() {
        None | Some("") | Some("student") => Some("STUDENT"),
        Some("parent") => Some("PARENT"),
        _ => None,
    }
}

/// Whether a submitted registration code has the 6-digit OTP shape
/// (shared validation rules). A malformed code is answered exactly
/// like a wrong one, so this only saves a database lookup.
pub fn is_valid_otp_format(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit())
}

/// Whether the wrong guesses counted against one registration OTP have
/// reached the limit at which the code is revoked. A 6-digit code has
/// only a million possibilities, so guessing must stop long before the
/// code expires; the owner requests a fresh code by registering again.
pub fn otp_attempts_exhausted(attempt_count: i32, max_attempts: i32) -> bool {
    attempt_count >= max_attempts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_center_slug_for_throttle_key() {
        assert_eq!(normalize_center_slug(None), "");
        assert_eq!(normalize_center_slug(Some("  Anh-Duong ")), "anh-duong");
        assert_eq!(normalize_center_slug(Some("   ")), "");
    }

    #[test]
    fn lock_triggers_at_threshold() {
        assert!(!lock_triggered(4, 5));
        assert!(lock_triggered(5, 5));
        assert!(lock_triggered(6, 5));
        assert!(!lock_triggered(-1, 5));
    }

    #[test]
    fn one_time_code_issuance_is_throttled() {
        // First request for the account: always allowed.
        assert!(one_time_code_issue_allowed(0, None, 60, 5));
        // Resend inside the minimum interval: silently refused.
        assert!(!one_time_code_issue_allowed(1, Some(59), 60, 5));
        assert!(one_time_code_issue_allowed(1, Some(60), 60, 5));
        // Hourly cap reached: refused even after the interval.
        assert!(!one_time_code_issue_allowed(5, Some(3600), 60, 5));
        assert!(one_time_code_issue_allowed(4, Some(3600), 60, 5));
    }

    #[test]
    fn self_service_role_is_student_or_parent_only() {
        assert_eq!(parse_self_service_role(None), Some("STUDENT"));
        assert_eq!(parse_self_service_role(Some("  ")), Some("STUDENT"));
        assert_eq!(parse_self_service_role(Some("student")), Some("STUDENT"));
        assert_eq!(parse_self_service_role(Some(" Parent ")), Some("PARENT"));
        // Privileged or unknown roles are refused, never downgraded.
        assert_eq!(parse_self_service_role(Some("SUPER_ADMIN")), None);
        assert_eq!(parse_self_service_role(Some("teacher")), None);
    }

    #[test]
    fn otp_format_is_exactly_six_digits() {
        assert!(is_valid_otp_format("012345"));
        assert!(!is_valid_otp_format("12345"));
        assert!(!is_valid_otp_format("1234567"));
        assert!(!is_valid_otp_format("12345a"));
        assert!(!is_valid_otp_format(""));
    }

    #[test]
    fn otp_attempt_limit_revokes_at_the_threshold() {
        assert!(!otp_attempts_exhausted(4, 5));
        assert!(otp_attempts_exhausted(5, 5));
        assert!(otp_attempts_exhausted(6, 5));
    }

    #[test]
    fn parses_known_device_types() {
        assert_eq!(DeviceType::parse("mobile"), Some(DeviceType::Mobile));
        assert_eq!(DeviceType::parse("watch"), None);
    }
}
