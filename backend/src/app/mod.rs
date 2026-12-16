//! HTTP router assembly: health/readiness probes and domain routes as each
//! phase lands (auth first, in GĐ1).

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Serialize;
use sqlx::PgPool;

use crate::config::AppConfig;
use crate::db;
use crate::modules::admin::handler as admin_handler;
use crate::modules::auth::handler as auth_handler;

/// Shared state handed to every handler: the connection pool and the
/// validated runtime configuration (including auth secrets).
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<AppConfig>,
}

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
async fn ready(State(state): State<AppState>) -> (StatusCode, Json<HealthResponse>) {
    match db::ping(&state.pool).await {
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

/// Builds the application router with the shared state.
pub fn router(pool: PgPool, config: AppConfig) -> Router {
    let state = AppState {
        pool,
        config: Arc::new(config),
    };
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .route("/api/v1/auth/login", post(auth_handler::login))
        .route("/api/v1/auth/activate", post(auth_handler::activate))
        .route(
            "/api/v1/auth/forgot-password",
            post(auth_handler::forgot_password),
        )
        .route(
            "/api/v1/auth/reset-password",
            post(auth_handler::reset_password),
        )
        .route("/api/v1/auth/refresh", post(auth_handler::refresh))
        .route("/api/v1/auth/logout", post(auth_handler::logout))
        .route(
            "/api/v1/auth/change-password",
            post(auth_handler::change_password),
        )
        .route(
            "/api/v1/auth/me",
            get(auth_handler::me).put(auth_handler::update_me),
        )
        .route(
            "/api/v1/auth/sessions/{id}",
            delete(auth_handler::revoke_session),
        )
        .route(
            "/api/v1/admin/users",
            get(admin_handler::list_users).post(admin_handler::create_user),
        )
        .route(
            "/api/v1/admin/users/{id}/roles",
            put(admin_handler::update_user_roles),
        )
        .route(
            "/api/v1/admin/users/{id}/status",
            put(admin_handler::update_user_status),
        )
        .route(
            "/api/v1/admin/users/{id}/reset-password",
            post(admin_handler::reset_user_password),
        )
        .route(
            "/api/v1/admin/users/{id}/invite",
            post(admin_handler::invite_user),
        )
        .route(
            "/api/v1/admin/users/{id}/sessions",
            get(admin_handler::list_user_sessions),
        )
        .route(
            "/api/v1/admin/audit-logs",
            get(admin_handler::list_audit_logs),
        )
        .route(
            "/api/v1/admin/students",
            post(admin_handler::create_student),
        )
        .route(
            "/api/v1/admin/students/bulk-import",
            post(admin_handler::bulk_import_students),
        )
        .route(
            "/api/v1/admin/parents/link-student",
            post(admin_handler::link_parent_student),
        )
        .with_state(state)
}
