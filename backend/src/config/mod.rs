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
    /// HTTP bind port.
    pub port: u16,
}

impl AppConfig {
    /// Loads configuration from the environment.
    pub fn from_env() -> Result<Self, String> {
        let database_url =
            env::var("DATABASE_URL").map_err(|_| "DATABASE_URL is required".to_string())?;
        let port = env::var("PORT")
            .unwrap_or_else(|_| "8080".to_string())
            .parse::<u16>()
            .map_err(|_| "PORT must be a valid port number".to_string())?;
        Ok(Self {
            database_url,
            port,
        })
    }
}
