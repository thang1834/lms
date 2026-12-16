//! PostgreSQL connection pool and schema migrations.
//!
//! PostgreSQL is the source of truth (backend rules, section 1), so the
//! process connects and applies pending sqlx migrations before it starts
//! serving traffic; a database that cannot be reached fails startup fast
//! instead of surfacing as request errors later.

use std::time::Duration;

use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

use crate::config::AppConfig;

/// Creates the connection pool and applies pending migrations.
///
/// The pool size is bounded by configuration
/// (`DATABASE_POOL_MAX_CONNECTIONS`) and acquiring a connection times out
/// after five seconds so a saturated pool fails visibly instead of hanging
/// requests indefinitely.
pub async fn connect(config: &AppConfig) -> Result<PgPool, sqlx::Error> {
    let pool = PgPoolOptions::new()
        .max_connections(config.database_pool_max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&config.database_url)
        .await?;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .map_err(sqlx::Error::from)?;
    Ok(pool)
}

/// Checks that the database answers a trivial query; used by the readiness
/// probe so it reflects real dependency health, not just process liveness.
pub async fn ping(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(pool)
        .await?;
    Ok(())
}
