//! LMS Center Platform backend entry point.
//!
//! Modular monolith built with Axum and Tokio. Startup fails fast when
//! required configuration is missing or PostgreSQL is unreachable, so a
//! misconfigured deployment never serves traffic.

use std::net::SocketAddr;
use std::process::ExitCode;

use lms_backend::modules::notifications::scheduler;
use lms_backend::{app, bootstrap, config::AppConfig, db, shutdown};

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

    // First-run bootstrap (first platform admin) and opt-in demo seed,
    // after migrations and before serving traffic. A configured step
    // that fails stops startup; unconfigured bootstrap only warns.
    match bootstrap::run_startup_seeds(&pool, &config).await {
        Ok(report) => {
            if report.platform_admin_created
                || report.demo_center_created
                || report.demo_accounts_created > 0
            {
                tracing::info!(?report, "startup seed steps completed");
            }
        }
        Err(error) => {
            tracing::error!(%error, "startup bootstrap/seed failed");
            return ExitCode::FAILURE;
        }
    }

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
    // Background notification scheduler (session reminders,
    // late-teacher alerts) shares the application state so
    // its WebSocket pushes reach the same hub as request
    // traffic. It is a detached worker: a scan failure is
    // logged and retried next interval, never fatal here.
    let state = app::build_state(pool, config);
    scheduler::spawn_notification_scheduler(state.clone());
    let service = app::router_with_state(state).into_make_service_with_connect_info::<SocketAddr>();
    // Graceful shutdown: on SIGINT (Ctrl+C) or SIGTERM (Docker/systemd
    // stop) Axum stops accepting new connections and waits for in-flight
    // requests to finish before this future resolves, so a deploy or
    // restart does not drop requests mid-flight.
    let shutdown_future = async {
        let signal = shutdown::shutdown_signal().await;
        tracing::info!(
            %signal,
            "shutdown signal received; draining in-flight requests"
        );
    };
    match axum::serve(listener, service)
        .with_graceful_shutdown(shutdown_future)
        .await
    {
        Ok(()) => {
            tracing::info!("lms-backend shut down gracefully");
            ExitCode::SUCCESS
        }
        Err(error) => {
            tracing::error!(%error, "http server failed");
            ExitCode::FAILURE
        }
    }
}
