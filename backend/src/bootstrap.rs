//! First-run bootstrap and opt-in demo seed data.
//!
//! A fresh deployment has roles, permissions and the four sample service
//! plans from migrations, but nobody who can sign in: the platform API
//! deliberately cannot create the first `PLATFORM_ADMIN`. This module
//! closes that gap at startup, driven only by environment configuration:
//!
//! * When `BOOTSTRAP_PLATFORM_ADMIN_EMAIL` and
//!   `BOOTSTRAP_PLATFORM_ADMIN_PASSWORD` are set and no platform admin
//!   exists yet, the first one is created with a temporary password that
//!   must be changed at first sign-in. Once any platform admin exists the
//!   variables are ignored, so leaving them set across restarts (or
//!   removing them after first boot, the recommended hygiene) is safe.
//!   There is no default account and no guessable password.
//! * When `SEED_DEMO_DATA=true`, a fictional demo center ("Trung tâm
//!   Ánh Dương") with one sample account per in-center role is seeded
//!   idempotently for sales demos and local development. It is off by
//!   default and needs `SEED_DEMO_PASSWORD`; sample accounts also must
//!   change their temporary password at first sign-in.
//!
//! Both steps run in a transaction under an advisory lock so concurrent
//! replicas cannot race, and neither logs nor audits the passwords.

use sqlx::PgPool;

use crate::config::AppConfig;
use crate::modules::auth::password::{hash_password, validate_new_password};

/// Advisory-lock keys serializing the startup seed steps across replicas.
const BOOTSTRAP_LOCK_KEY: i64 = 8_641_001;
const DEMO_SEED_LOCK_KEY: i64 = 8_641_002;

/// Fictional demo center seeded only when `SEED_DEMO_DATA=true`.
pub const DEMO_CENTER_SLUG: &str = "anh-duong";
/// Display name of the fictional demo center.
pub const DEMO_CENTER_NAME: &str = "Trung tâm Ánh Dương";

/// One sample account of the demo seed: system role code, fictional
/// email and display name. Emails use the reserved `example.com` domain
/// so demo data can never collide with a real person's mailbox.
pub struct DemoAccount {
    pub role_code: &'static str,
    pub email: &'static str,
    pub full_name: &'static str,
}

/// Sample accounts covering the eight in-center roles. The demo center
/// has no campus rows yet: the campus domain is a later phase, so the
/// two-campus shape from the sales-demo docs arrives with that domain.
pub const DEMO_ACCOUNTS: &[DemoAccount] = &[
    DemoAccount {
        role_code: "SUPER_ADMIN",
        email: "admin@anh-duong.example.com",
        full_name: "Quản trị Ánh Dương",
    },
    DemoAccount {
        role_code: "ACADEMIC_MANAGER",
        email: "manager@anh-duong.example.com",
        full_name: "Quản lý đào tạo Ánh Dương",
    },
    DemoAccount {
        role_code: "CLASS_COORDINATOR",
        email: "coordinator@anh-duong.example.com",
        full_name: "Điều phối lớp Ánh Dương",
    },
    DemoAccount {
        role_code: "TEACHER",
        email: "teacher@anh-duong.example.com",
        full_name: "Giáo viên Ánh Dương",
    },
    DemoAccount {
        role_code: "TA",
        email: "ta@anh-duong.example.com",
        full_name: "Trợ giảng Ánh Dương",
    },
    DemoAccount {
        role_code: "EXAMINER",
        email: "examiner@anh-duong.example.com",
        full_name: "Giám khảo Ánh Dương",
    },
    DemoAccount {
        role_code: "STUDENT",
        email: "student@anh-duong.example.com",
        full_name: "Học viên Ánh Dương",
    },
    DemoAccount {
        role_code: "PARENT",
        email: "parent@anh-duong.example.com",
        full_name: "Phụ huynh Ánh Dương",
    },
];

/// What the bootstrap step decided, kept pure so the rules are testable
/// without a database.
#[derive(Debug, PartialEq, Eq)]
pub enum BootstrapDecision {
    /// No bootstrap variables configured; startup continues without one.
    NotConfigured,
    /// A platform admin already exists; the variables are ignored.
    AlreadyBootstrapped,
    /// Create the first platform admin now.
    Create,
}

/// Decides the bootstrap action from configuration presence and the
/// current platform-admin count. Configuration alone never creates a
/// second admin, and an existing admin is never modified.
pub fn bootstrap_decision(configured: bool, existing_platform_admins: i64) -> BootstrapDecision {
    if !configured {
        BootstrapDecision::NotConfigured
    } else if existing_platform_admins > 0 {
        BootstrapDecision::AlreadyBootstrapped
    } else {
        BootstrapDecision::Create
    }
}

/// Summary of the startup seed steps, for the startup log line.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SeedReport {
    pub platform_admin_created: bool,
    pub demo_center_created: bool,
    pub demo_accounts_created: usize,
}

/// Runs the configured startup seed steps after migrations. Missing
/// bootstrap configuration only logs a warning (a deployment that
/// already has its admin must keep starting); a configured step that
/// fails is a startup error, so a half-seeded system never serves
/// traffic silently.
pub async fn run_startup_seeds(pool: &PgPool, config: &AppConfig) -> Result<SeedReport, String> {
    let mut report = SeedReport {
        platform_admin_created: bootstrap_platform_admin(pool, config).await?,
        ..SeedReport::default()
    };
    if config.seed_demo_data {
        let (center_created, accounts_created) = seed_demo_data(pool, config).await?;
        report.demo_center_created = center_created;
        report.demo_accounts_created = accounts_created;
    }
    Ok(report)
}

/// Creates the first `PLATFORM_ADMIN` account from environment
/// configuration when none exists yet. Returns whether it created one.
async fn bootstrap_platform_admin(pool: &PgPool, config: &AppConfig) -> Result<bool, String> {
    let Some(bootstrap) = &config.bootstrap_platform_admin else {
        tracing::warn!(
            "BOOTSTRAP_PLATFORM_ADMIN_EMAIL/PASSWORD not set; skipping first \
             platform admin bootstrap (expected once an admin exists)"
        );
        return Ok(false);
    };
    validate_new_password(&bootstrap.password, &bootstrap.email, &bootstrap.full_name)
        .map_err(|reason| format!("BOOTSTRAP_PLATFORM_ADMIN_PASSWORD is too weak: {reason}"))?;
    let password_hash = hash_password(&bootstrap.password)?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("bootstrap transaction failed: {error}"))?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(BOOTSTRAP_LOCK_KEY)
        .execute(&mut *tx)
        .await
        .map_err(|error| format!("bootstrap lock failed: {error}"))?;

    let existing: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id \
         WHERE r.code = 'PLATFORM_ADMIN' AND r.center_id IS NULL \
           AND u.center_id IS NULL",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("bootstrap check failed: {error}"))?;

    match bootstrap_decision(true, existing) {
        BootstrapDecision::AlreadyBootstrapped => {
            tracing::info!(
                "platform admin already exists; ignoring BOOTSTRAP_PLATFORM_ADMIN_* \
                 (remove them from the environment)"
            );
            return Ok(false);
        }
        BootstrapDecision::Create => {}
        BootstrapDecision::NotConfigured => unreachable!("configuration checked above"),
    }

    // A center-less account with this email but without the role is an
    // operator mistake to surface, not an account to silently promote.
    let email_taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users WHERE center_id IS NULL AND email = $1)",
    )
    .bind(&bootstrap.email)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("bootstrap check failed: {error}"))?;
    if email_taken {
        return Err(
            "BOOTSTRAP_PLATFORM_ADMIN_EMAIL already belongs to a center-less \
             account without the PLATFORM_ADMIN role; resolve it manually"
                .to_string(),
        );
    }

    let user_id: String = sqlx::query_scalar(
        "INSERT INTO users (center_id, email, password_hash, full_name, \
                            status, must_change_password) \
         VALUES (NULL, $1, $2, $3, 'active', true) RETURNING id::text",
    )
    .bind(&bootstrap.email)
    .bind(&password_hash)
    .bind(&bootstrap.full_name)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("bootstrap insert failed: {error}"))?;
    assign_system_role(&mut tx, &user_id, "PLATFORM_ADMIN").await?;
    insert_audit(
        &mut tx,
        None,
        "platform_admin.bootstrapped",
        "user",
        &user_id,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| format!("bootstrap commit failed: {error}"))?;
    tracing::info!(
        "bootstrapped the first platform admin from environment configuration; \
         the temporary password must be changed at first sign-in and the \
         BOOTSTRAP_PLATFORM_ADMIN_* variables should now be removed"
    );
    Ok(true)
}

/// Seeds the fictional demo center and its sample accounts. Idempotent:
/// existing rows are left untouched, so restarts and operator edits to
/// the demo center survive. Returns (center created, accounts created).
async fn seed_demo_data(pool: &PgPool, config: &AppConfig) -> Result<(bool, usize), String> {
    let password = config
        .seed_demo_password
        .as_deref()
        .ok_or_else(|| "SEED_DEMO_PASSWORD is required when SEED_DEMO_DATA=true".to_string())?;
    let password_hash = hash_password(password)?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("demo seed transaction failed: {error}"))?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(DEMO_SEED_LOCK_KEY)
        .execute(&mut *tx)
        .await
        .map_err(|error| format!("demo seed lock failed: {error}"))?;

    // Attach the growth sample plan when the migration seed is present;
    // the demo still works if an operator removed it.
    let center_id: Option<String> = sqlx::query_scalar(
        "INSERT INTO centers (name, slug, status, service_plan_id) \
         VALUES ($1, $2, 'active', \
                 (SELECT id FROM service_plans WHERE code = 'growth')) \
         ON CONFLICT (slug) DO NOTHING RETURNING id::text",
    )
    .bind(DEMO_CENTER_NAME)
    .bind(DEMO_CENTER_SLUG)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("demo center seed failed: {error}"))?;
    let center_created = center_id.is_some();
    let center_id = match center_id {
        Some(id) => id,
        None => sqlx::query_scalar("SELECT id::text FROM centers WHERE slug = $1")
            .bind(DEMO_CENTER_SLUG)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| format!("demo center lookup failed: {error}"))?,
    };

    let mut accounts_created = 0usize;
    for account in DEMO_ACCOUNTS {
        let user_id: Option<String> = sqlx::query_scalar(
            "INSERT INTO users (center_id, email, password_hash, full_name, \
                                status, must_change_password) \
             VALUES ($1::uuid, $2, $3, $4, 'active', true) \
             ON CONFLICT (center_id, email) DO NOTHING RETURNING id::text",
        )
        .bind(&center_id)
        .bind(account.email)
        .bind(&password_hash)
        .bind(account.full_name)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("demo account seed failed: {error}"))?;
        let user_id = match user_id {
            Some(id) => {
                accounts_created += 1;
                id
            }
            None => sqlx::query_scalar(
                "SELECT id::text FROM users WHERE center_id = $1::uuid AND email = $2",
            )
            .bind(&center_id)
            .bind(account.email)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| format!("demo account lookup failed: {error}"))?,
        };
        // Role assignment is also idempotent, so an account created by
        // an earlier partial run still ends up with its sample role.
        assign_system_role(&mut tx, &user_id, account.role_code).await?;
    }

    if center_created || accounts_created > 0 {
        insert_audit(
            &mut tx,
            Some(&center_id),
            "demo_data.seeded",
            "center",
            &center_id,
        )
        .await?;
    }
    tx.commit()
        .await
        .map_err(|error| format!("demo seed commit failed: {error}"))?;
    tracing::info!(
        center_created,
        accounts_created,
        "demo seed data ensured (fictional center, sample accounts must \
         change their temporary password at first sign-in)"
    );
    Ok((center_created, accounts_created))
}

/// Grants a system role (`center_id IS NULL`) to a user, idempotently.
async fn assign_system_role(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: &str,
    role_code: &str,
) -> Result<(), String> {
    let inserted = sqlx::query(
        "INSERT INTO user_roles (user_id, role_id) \
         SELECT $1::uuid, r.id FROM roles r \
         WHERE r.code = $2 AND r.center_id IS NULL \
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(role_code)
    .execute(&mut **tx)
    .await
    .map_err(|error| format!("role assignment failed: {error}"))?;
    // Zero rows can mean "already assigned" or "role missing"; only the
    // latter is an error, and the seeded roles must always exist.
    if inserted.rows_affected() == 0 {
        let assigned: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM user_roles ur \
             JOIN roles r ON r.id = ur.role_id \
             WHERE ur.user_id = $1::uuid AND r.code = $2 AND r.center_id IS NULL)",
        )
        .bind(user_id)
        .bind(role_code)
        .fetch_one(&mut **tx)
        .await
        .map_err(|error| format!("role assignment check failed: {error}"))?;
        if !assigned {
            return Err(format!("system role {role_code} is not seeded"));
        }
    }
    Ok(())
}

/// Writes an audit row for a seed step. Metadata stays empty: the action
/// name is the record, and no email or password material is copied in.
async fn insert_audit(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: Option<&str>,
    action: &str,
    entity: &str,
    entity_id: &str,
) -> Result<(), String> {
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, NULL, $2, $3, $4)",
    )
    .bind(center_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .execute(&mut **tx)
    .await
    .map_err(|error| format!("seed audit failed: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn bootstrap_only_creates_the_first_platform_admin() {
        assert_eq!(
            bootstrap_decision(false, 0),
            BootstrapDecision::NotConfigured
        );
        assert_eq!(bootstrap_decision(true, 0), BootstrapDecision::Create);
        assert_eq!(
            bootstrap_decision(true, 1),
            BootstrapDecision::AlreadyBootstrapped
        );
        assert_eq!(
            bootstrap_decision(true, 3),
            BootstrapDecision::AlreadyBootstrapped
        );
    }

    #[test]
    fn demo_seed_covers_every_in_center_role_once() {
        let roles: HashSet<&str> = DEMO_ACCOUNTS.iter().map(|a| a.role_code).collect();
        assert_eq!(
            roles,
            HashSet::from([
                "SUPER_ADMIN",
                "ACADEMIC_MANAGER",
                "CLASS_COORDINATOR",
                "TEACHER",
                "TA",
                "EXAMINER",
                "STUDENT",
                "PARENT",
            ])
        );
        let emails: HashSet<&str> = DEMO_ACCOUNTS.iter().map(|a| a.email).collect();
        assert_eq!(
            emails.len(),
            DEMO_ACCOUNTS.len(),
            "demo emails must be unique"
        );
        assert!(
            DEMO_ACCOUNTS
                .iter()
                .all(|a| a.email.ends_with("@anh-duong.example.com")),
            "demo accounts stay on the reserved fictional domain"
        );
    }
}
