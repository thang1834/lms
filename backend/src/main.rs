//! LMS Center Platform backend entry point.
//!
//! Modular monolith built with Axum and Tokio. Startup fails fast when
//! required configuration is missing or PostgreSQL is unreachable, so a
//! misconfigured deployment never serves traffic.

use std::net::SocketAddr;
use std::process::ExitCode;

use lms_backend::{app, config::AppConfig, db};

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt().json().init();

    let config = match AppConfig::from_env() {
        Ok(config) => config,
        Err(error) => {
            tracing::error!(%error, "invalid configuration");
            return ExitCode::FAILURE;
        }
    };

    let pool = match db::connect(&config).await {
        Ok(pool) => pool,
        Err(error) => {
            tracing::error!(%error, "cannot connect to database or run migrations");
            return ExitCode::FAILURE;
        }
    };

    let addr = SocketAddr::from(([0, 0, 0, 0], config.port));
    tracing::info!(%addr, "starting lms-backend");
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(error) => {
            tracing::error!(%error, %addr, "cannot bind listener");
            return ExitCode::FAILURE;
        }
    };
    // `with_connect_info` exposes the real TCP peer address to the
    // auth rate limiter; without it every request would share the
    // limiter's `unknown` bucket.
    let service = app::router(pool, config).into_make_service_with_connect_info::<SocketAddr>();
    match axum::serve(listener, service).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "http server failed");
            ExitCode::FAILURE
        }
    }
}
