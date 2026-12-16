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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_known_device_types() {
        assert_eq!(DeviceType::parse("mobile"), Some(DeviceType::Mobile));
        assert_eq!(DeviceType::parse("watch"), None);
    }
}
