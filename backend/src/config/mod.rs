//! Runtime configuration loaded from environment variables.
//!
//! Required settings fail fast at startup so a misconfigured deployment
//! never serves traffic with silent defaults.

use std::env;

/// Application configuration.
#[derive(Debug, Clone)]
pub struct AppConfig {
    /// PostgreSQL connection string.
    pub database_url: String,
    /// HTTP bind port (`APP_PORT`, falling back to the conventional `PORT`).
    pub port: u16,
    /// Maximum number of pooled PostgreSQL connections.
    pub database_pool_max_connections: u32,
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
        Ok(Self {
            database_url,
            port,
            database_pool_max_connections,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn requires_database_url() {
        let error = AppConfig::from_lookup(lookup(&[])).unwrap_err();
        assert_eq!(error, "DATABASE_URL is required");
    }

    #[test]
    fn applies_defaults_and_prefers_app_port() {
        let config = AppConfig::from_lookup(lookup(&[
            ("DATABASE_URL", "postgres://localhost/lms"),
            ("APP_PORT", "9090"),
            ("PORT", "8080"),
        ]))
        .unwrap();
        assert_eq!(config.port, 9090);
        assert_eq!(config.database_pool_max_connections, 10);
    }

    #[test]
    fn rejects_zero_pool_size() {
        let error = AppConfig::from_lookup(lookup(&[
            ("DATABASE_URL", "postgres://localhost/lms"),
            ("DATABASE_POOL_MAX_CONNECTIONS", "0"),
        ]))
        .unwrap_err();
        assert!(error.contains("DATABASE_POOL_MAX_CONNECTIONS"));
    }
}
