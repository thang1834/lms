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
    fn parses_known_device_types() {
        assert_eq!(DeviceType::parse("mobile"), Some(DeviceType::Mobile));
        assert_eq!(DeviceType::parse("watch"), None);
    }
}
