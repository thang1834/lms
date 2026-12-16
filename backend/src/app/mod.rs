//! HTTP router assembly: health and readiness probes for now, domain
//! routes join here as each phase lands.

use axum::{extract::State, http::StatusCode, routing::get, Json, Router};
use serde::Serialize;
use sqlx::PgPool;

use crate::db;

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

/// Readiness probe: the database is reachable. Migrations already ran at
/// startup before the server binds, so a successful ping also means the
/// schema is at the version this binary expects.
async fn ready(State(pool): State<PgPool>) -> (StatusCode, Json<HealthResponse>) {
    match db::ping(&pool).await {
        Ok(()) => (
            StatusCode::OK,
            Json(HealthResponse {
                status: "ready",
                service: "lms-backend",
            }),
        ),
        Err(error) => {
            tracing::error!(%error, "readiness check failed: database unreachable");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(HealthResponse {
                    status: "not_ready",
                    service: "lms-backend",
                }),
            )
        }
    }
}

/// Builds the application router with the shared connection pool as state.
pub fn router(pool: PgPool) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .with_state(pool)
}
