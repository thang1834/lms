//! LMS Center Platform backend entry point.
//!
//! Modular monolith built with Axum and Tokio. Domain modules are added
//! under `modules/` as each phase lands; this skeleton only exposes health
//! and readiness endpoints so CI and deployment can be verified end to end.

mod modules;

use axum::{routing::get, Json, Router};
use serde::Serialize;
use std::net::SocketAddr;

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    service: &'static str,
}

/// Liveness probe: the process is up and able to answer HTTP requests.
async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        service: "lms-backend",
    })
}

/// Readiness probe: dependencies are reachable. Database checks join here
/// once the first migration lands.
async fn ready() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ready",
        service: "lms-backend",
    })
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt().json().init();
    let app = Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready));
    let addr = SocketAddr::from(([0, 0, 0, 0], 8080));
    tracing::info!(%addr, "starting lms-backend");
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("bind listener");
    axum::serve(listener, app).await.expect("serve http");
}
