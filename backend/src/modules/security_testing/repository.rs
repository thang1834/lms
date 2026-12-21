//! SQL repository for the security testing
//! and recovery-drill registry (feature 84):
//! every query is scoped by the caller's
//! `center_id`, and writes run inside the
//! service transaction together with their
//! audit rows. Overdue flags are computed in
//! SQL against the server clock so every
//! reader sees the same answer.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

/// One security test campaign of a center,
/// with its finding rollups.
#[derive(Debug, Clone)]
pub struct CampaignRow {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: String,
    pub target_kind: String,
    pub environment: String,
    pub status: String,
    pub critical_sla_days: i32,
    pub high_sla_days: i32,
    pub medium_sla_days: i32,
    pub low_sla_days: i32,
    pub planned_at: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub findings_total: i64,
    pub findings_open: i64,
    pub findings_overdue: i64,
    pub findings_resolved: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One finding of a campaign, with its
/// remediation deadline and overdue flag.
#[derive(Debug, Clone)]
pub struct FindingRow {
    pub id: String,
    pub campaign_id: String,
    pub campaign_slug: Option<String>,
    pub campaign_name: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub category: String,
    pub severity: String,
    pub status: String,
    pub sla_days: i32,
    pub discovered_at: String,
    pub due_at: String,
    pub resolved_at: Option<String>,
    pub overdue: bool,
    pub days_overdue: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One center-level recovery exercise.
#[derive(Debug, Clone)]
pub struct DrillRow {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: String,
    pub environment: String,
    pub status: String,
    pub rto_target_minutes: i32,
    pub cadence_days: i32,
    pub planned_at: Option<String>,
    pub completed_at: Option<String>,
    pub actual_minutes: Option<i32>,
    pub outcome: Option<String>,
    pub within_rto: Option<bool>,
    pub next_due_at: Option<String>,
    pub overdue: bool,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Registry counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub campaigns_total: i64,
    pub campaigns_planned: i64,
    pub campaigns_in_progress: i64,
    pub campaigns_completed: i64,
    pub findings_total: i64,
    pub findings_open: i64,
    pub findings_in_remediation: i64,
    pub findings_overdue: i64,
    pub findings_overdue_critical_high: i64,
    pub findings_resolved: i64,
    pub drills_total: i64,
    pub drills_planned: i64,
    pub drills_overdue: i64,
    pub drills_passed: i64,
    pub drills_failed: i64,
    pub latest_drill_at: Option<String>,
    pub next_drill_due_at: Option<String>,
}

const OPEN_FINDING: &str = "f.status IN ('open', 'in_remediation')";

const CAMPAIGN_COLUMNS: &str = "c.id::text AS id, c.slug, c.name, \
    c.description, c.kind, c.target_kind, \
    c.environment, c.status, \
    c.critical_sla_days, c.high_sla_days, \
    c.medium_sla_days, c.low_sla_days, \
    c.planned_at::text AS planned_at, \
    c.started_at::text AS started_at, \
    c.completed_at::text AS completed_at, \
    (SELECT count(*) FROM security_findings f \
     WHERE f.campaign_id = c.id) AS findings_total, \
    (SELECT count(*) FROM security_findings f \
     WHERE f.campaign_id = c.id \
       AND f.status IN ('open', 'in_remediation')) \
        AS findings_open, \
    (SELECT count(*) FROM security_findings f \
     WHERE f.campaign_id = c.id \
       AND f.status IN ('open', 'in_remediation') \
       AND f.due_at < now()) AS findings_overdue, \
    (SELECT count(*) FROM security_findings f \
     WHERE f.campaign_id = c.id \
       AND f.status = 'resolved') AS findings_resolved, \
    u.full_name AS created_by_name, \
    c.created_at::text AS created_at, \
    c.updated_at::text AS updated_at";

const CAMPAIGN_FROM: &str = "FROM security_test_campaigns c \
    LEFT JOIN users u ON u.id = c.created_by";

const FINDING_COLUMNS: &str = "f.id::text AS id, \
    f.campaign_id::text AS campaign_id, \
    c.slug AS campaign_slug, c.name AS campaign_name, \
    f.title, f.description, f.category, \
    f.severity, f.status, f.sla_days, \
    f.discovered_at::text AS discovered_at, \
    f.due_at::text AS due_at, \
    f.resolved_at::text AS resolved_at, \
    (f.status IN ('open', 'in_remediation') \
     AND f.due_at < now()) AS overdue, \
    CASE WHEN f.status IN ('open', 'in_remediation') \
              AND f.due_at < now() \
         THEN floor(extract(epoch FROM (now() - f.due_at)) \
                    / 86400)::bigint \
         ELSE 0 END AS days_overdue, \
    u.full_name AS created_by_name, \
    f.created_at::text AS created_at, \
    f.updated_at::text AS updated_at";

const FINDING_FROM: &str = "FROM security_findings f \
    LEFT JOIN security_test_campaigns c \
      ON c.id = f.campaign_id \
    LEFT JOIN users u ON u.id = f.created_by";

const DRILL_COLUMNS: &str = "d.id::text AS id, d.slug, d.name, \
    d.description, d.kind, d.environment, \
    d.status, d.rto_target_minutes, \
    d.cadence_days, \
    d.planned_at::text AS planned_at, \
    d.completed_at::text AS completed_at, \
    d.actual_minutes, d.outcome, \
    CASE WHEN d.actual_minutes IS NULL THEN NULL \
         ELSE d.actual_minutes <= d.rto_target_minutes \
    END AS within_rto, \
    d.next_due_at::text AS next_due_at, \
    (d.status = 'planned' AND d.planned_at IS NOT NULL \
     AND d.planned_at < now()) AS overdue, \
    u.full_name AS created_by_name, \
    d.created_at::text AS created_at, \
    d.updated_at::text AS updated_at";

const DRILL_FROM: &str = "FROM recovery_drills d \
    LEFT JOIN users u ON u.id = d.created_by";

fn campaign_from_row(row: &sqlx::postgres::PgRow) -> Result<CampaignRow, ApiError> {
    Ok(CampaignRow {
        id: row.try_get("id")?,
        slug: row.try_get("slug")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        kind: row.try_get("kind")?,
        target_kind: row.try_get("target_kind")?,
        environment: row.try_get("environment")?,
        status: row.try_get("status")?,
        critical_sla_days: row.try_get("critical_sla_days")?,
        high_sla_days: row.try_get("high_sla_days")?,
        medium_sla_days: row.try_get("medium_sla_days")?,
        low_sla_days: row.try_get("low_sla_days")?,
        planned_at: row.try_get("planned_at")?,
        started_at: row.try_get("started_at")?,
        completed_at: row.try_get("completed_at")?,
        findings_total: row.try_get("findings_total")?,
        findings_open: row.try_get("findings_open")?,
        findings_overdue: row.try_get("findings_overdue")?,
        findings_resolved: row.try_get("findings_resolved")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn finding_from_row(row: &sqlx::postgres::PgRow) -> Result<FindingRow, ApiError> {
    Ok(FindingRow {
        id: row.try_get("id")?,
        campaign_id: row.try_get("campaign_id")?,
        campaign_slug: row.try_get("campaign_slug")?,
        campaign_name: row.try_get("campaign_name")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        category: row.try_get("category")?,
        severity: row.try_get("severity")?,
        status: row.try_get("status")?,
        sla_days: row.try_get("sla_days")?,
        discovered_at: row.try_get("discovered_at")?,
        due_at: row.try_get("due_at")?,
        resolved_at: row.try_get("resolved_at")?,
        overdue: row.try_get("overdue")?,
        days_overdue: row.try_get("days_overdue")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn drill_from_row(row: &sqlx::postgres::PgRow) -> Result<DrillRow, ApiError> {
    Ok(DrillRow {
        id: row.try_get("id")?,
        slug: row.try_get("slug")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        kind: row.try_get("kind")?,
        environment: row.try_get("environment")?,
        status: row.try_get("status")?,
        rto_target_minutes: row.try_get("rto_target_minutes")?,
        cadence_days: row.try_get("cadence_days")?,
        planned_at: row.try_get("planned_at")?,
        completed_at: row.try_get("completed_at")?,
        actual_minutes: row.try_get("actual_minutes")?,
        outcome: row.try_get("outcome")?,
        within_rto: row.try_get("within_rto")?,
        next_due_at: row.try_get("next_due_at")?,
        overdue: row.try_get("overdue")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

// ---------------------------------------------------------------------
// Campaigns
// ---------------------------------------------------------------------

/// Whether another live campaign of this center
/// already uses the slug.
pub async fn campaign_slug_taken(
    pool: &PgPool,
    center_id: &str,
    slug: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM security_test_campaigns \
         WHERE center_id = $1::uuid AND slug = $2 \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR id <> $3::uuid)",
    )
    .bind(center_id)
    .bind(slug)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_campaigns(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<CampaignRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM security_test_campaigns \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR kind = $3)",
    )
    .bind(center_id)
    .bind(status)
    .bind(kind)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CAMPAIGN_COLUMNS} {CAMPAIGN_FROM} \
         WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
           AND ($2::text IS NULL OR c.status = $2) \
           AND ($3::text IS NULL OR c.kind = $3) \
         ORDER BY CASE c.status \
                    WHEN 'in_progress' THEN 0 \
                    WHEN 'planned' THEN 1 \
                    WHEN 'completed' THEN 2 ELSE 3 END, \
                  c.slug ASC, c.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(status)
    .bind(kind)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut campaigns = Vec::with_capacity(rows.len());
    for row in &rows {
        campaigns.push(campaign_from_row(row)?);
    }
    Ok((campaigns, total))
}

pub async fn get_campaign(
    pool: &PgPool,
    center_id: &str,
    campaign_id: &str,
) -> Result<Option<CampaignRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CAMPAIGN_COLUMNS} {CAMPAIGN_FROM} \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL"
    )))
    .bind(campaign_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(campaign_from_row).transpose()
}

/// Validated campaign fields ready to persist.
/// `planned_at_epoch` is epoch seconds.
pub struct CampaignFields {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: String,
    pub target_kind: String,
    pub environment: String,
    pub critical_sla_days: i32,
    pub high_sla_days: i32,
    pub medium_sla_days: i32,
    pub low_sla_days: i32,
    pub planned_at_epoch: Option<i64>,
}

pub async fn insert_campaign_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &CampaignFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO security_test_campaigns \
             (center_id, slug, name, description, kind, \
              target_kind, environment, \
              critical_sla_days, high_sla_days, \
              medium_sla_days, low_sla_days, \
              planned_at, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, \
                 $8, $9, $10, $11, \
                 CASE WHEN $12::bigint IS NULL THEN NULL \
                      ELSE to_timestamp($12::double precision) END, \
                 $13::uuid, $13::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.slug)
    .bind(&fields.name)
    .bind(&fields.description)
    .bind(&fields.kind)
    .bind(&fields.target_kind)
    .bind(&fields.environment)
    .bind(fields.critical_sla_days)
    .bind(fields.high_sla_days)
    .bind(fields.medium_sla_days)
    .bind(fields.low_sla_days)
    .bind(fields.planned_at_epoch)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_campaign_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    campaign_id: &str,
    fields: &CampaignFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE security_test_campaigns SET \
             slug = $3, name = $4, description = $5, \
             kind = $6, target_kind = $7, \
             environment = $8, \
             critical_sla_days = $9, high_sla_days = $10, \
             medium_sla_days = $11, low_sla_days = $12, \
             planned_at = CASE WHEN $13::bigint IS NULL \
                               THEN NULL \
                               ELSE to_timestamp($13::double precision) END, \
             updated_at = now(), updated_by = $14::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(campaign_id)
    .bind(center_id)
    .bind(&fields.slug)
    .bind(&fields.name)
    .bind(&fields.description)
    .bind(&fields.kind)
    .bind(&fields.target_kind)
    .bind(&fields.environment)
    .bind(fields.critical_sla_days)
    .bind(fields.high_sla_days)
    .bind(fields.medium_sla_days)
    .bind(fields.low_sla_days)
    .bind(fields.planned_at_epoch)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one campaign row and returns its status
/// plus SLA settings, so lifecycle moves and
/// finding recording serialize per campaign.
pub struct LockedCampaign {
    pub status: String,
    pub kind: String,
    pub environment: String,
    pub critical_sla_days: i32,
    pub high_sla_days: i32,
    pub medium_sla_days: i32,
    pub low_sla_days: i32,
}

pub async fn lock_campaign_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    campaign_id: &str,
) -> Result<Option<LockedCampaign>, ApiError> {
    let row = sqlx::query(
        "SELECT status, kind, environment, \
                critical_sla_days, high_sla_days, \
                medium_sla_days, low_sla_days \
         FROM security_test_campaigns \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(campaign_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedCampaign {
            status: row.try_get("status")?,
            kind: row.try_get("kind")?,
            environment: row.try_get("environment")?,
            critical_sla_days: row.try_get("critical_sla_days")?,
            high_sla_days: row.try_get("high_sla_days")?,
            medium_sla_days: row.try_get("medium_sla_days")?,
            low_sla_days: row.try_get("low_sla_days")?,
        })
    })
    .transpose()
}

/// Moves one campaign to the target status,
/// stamping started/completed times.
pub async fn set_campaign_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    campaign_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE security_test_campaigns SET \
             status = $3, \
             started_at = CASE WHEN $3 = 'in_progress' \
                               THEN now() ELSE started_at END, \
             completed_at = CASE WHEN $3 = 'completed' \
                                 THEN now() ELSE completed_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(campaign_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_campaign_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    campaign_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE security_test_campaigns \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(campaign_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Findings
// ---------------------------------------------------------------------

pub async fn list_campaign_findings(
    pool: &PgPool,
    center_id: &str,
    campaign_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<FindingRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM security_findings \
         WHERE center_id = $1::uuid AND campaign_id = $2::uuid",
    )
    .bind(center_id)
    .bind(campaign_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FINDING_COLUMNS} {FINDING_FROM} \
         WHERE f.center_id = $1::uuid \
           AND f.campaign_id = $2::uuid \
         ORDER BY ({OPEN_FINDING} AND f.due_at < now()) DESC, \
                  CASE f.severity \
                    WHEN 'critical' THEN 0 WHEN 'high' THEN 1 \
                    WHEN 'medium' THEN 2 WHEN 'low' THEN 3 \
                    ELSE 4 END, \
                  f.due_at ASC, f.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(campaign_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut findings = Vec::with_capacity(rows.len());
    for row in &rows {
        findings.push(finding_from_row(row)?);
    }
    Ok((findings, total))
}

pub async fn list_findings(
    pool: &PgPool,
    center_id: &str,
    severity: Option<&str>,
    status: Option<&str>,
    overdue: Option<bool>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<FindingRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM security_findings f \
         WHERE f.center_id = $1::uuid \
           AND ($2::text IS NULL OR f.severity = $2) \
           AND ($3::text IS NULL OR f.status = $3) \
           AND ($4::boolean IS NULL OR \
                (f.status IN ('open', 'in_remediation') \
                 AND f.due_at < now()) = $4)",
    )
    .bind(center_id)
    .bind(severity)
    .bind(status)
    .bind(overdue)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FINDING_COLUMNS} {FINDING_FROM} \
         WHERE f.center_id = $1::uuid \
           AND ($2::text IS NULL OR f.severity = $2) \
           AND ($3::text IS NULL OR f.status = $3) \
           AND ($4::boolean IS NULL OR \
                ({OPEN_FINDING} AND f.due_at < now()) = $4) \
         ORDER BY ({OPEN_FINDING} AND f.due_at < now()) DESC, \
                  CASE f.severity \
                    WHEN 'critical' THEN 0 WHEN 'high' THEN 1 \
                    WHEN 'medium' THEN 2 WHEN 'low' THEN 3 \
                    ELSE 4 END, \
                  f.due_at ASC, f.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(center_id)
    .bind(severity)
    .bind(status)
    .bind(overdue)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut findings = Vec::with_capacity(rows.len());
    for row in &rows {
        findings.push(finding_from_row(row)?);
    }
    Ok((findings, total))
}

pub async fn get_finding(
    pool: &PgPool,
    center_id: &str,
    finding_id: &str,
) -> Result<Option<FindingRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FINDING_COLUMNS} {FINDING_FROM} \
         WHERE f.id = $1::uuid AND f.center_id = $2::uuid"
    )))
    .bind(finding_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(finding_from_row).transpose()
}

/// Validated finding fields with the SLA the
/// server derived from the campaign settings.
pub struct FindingFields {
    pub title: String,
    pub description: Option<String>,
    pub category: String,
    pub severity: String,
    pub sla_days: i32,
}

pub async fn insert_finding_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    campaign_id: &str,
    fields: &FindingFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO security_findings \
             (center_id, campaign_id, title, description, \
              category, severity, sla_days, due_at, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, \
                 now() + make_interval(days => $7), \
                 $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(campaign_id)
    .bind(&fields.title)
    .bind(&fields.description)
    .bind(&fields.category)
    .bind(&fields.severity)
    .bind(fields.sla_days)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Locks one finding row and returns its status
/// and severity for the transition check.
pub struct LockedFinding {
    pub status: String,
    pub severity: String,
    pub category: String,
}

pub async fn lock_finding_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    finding_id: &str,
) -> Result<Option<LockedFinding>, ApiError> {
    let row = sqlx::query(
        "SELECT status, severity, category \
         FROM security_findings \
         WHERE id = $1::uuid AND center_id = $2::uuid \
         FOR UPDATE",
    )
    .bind(finding_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedFinding {
            status: row.try_get("status")?,
            severity: row.try_get("severity")?,
            category: row.try_get("category")?,
        })
    })
    .transpose()
}

/// Moves one finding to the target status,
/// stamping or clearing the resolved time.
pub async fn set_finding_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    finding_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE security_findings SET \
             status = $3, \
             resolved_at = CASE WHEN $3 = 'resolved' \
                                THEN now() \
                                WHEN $3 = 'open' THEN NULL \
                                ELSE resolved_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(finding_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Recovery drills
// ---------------------------------------------------------------------

/// Whether another live drill of this center
/// already uses the slug.
pub async fn drill_slug_taken(
    pool: &PgPool,
    center_id: &str,
    slug: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM recovery_drills \
         WHERE center_id = $1::uuid AND slug = $2 \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR id <> $3::uuid)",
    )
    .bind(center_id)
    .bind(slug)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_drills(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<DrillRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM recovery_drills \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR kind = $3)",
    )
    .bind(center_id)
    .bind(status)
    .bind(kind)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {DRILL_COLUMNS} {DRILL_FROM} \
         WHERE d.center_id = $1::uuid AND d.deleted_at IS NULL \
           AND ($2::text IS NULL OR d.status = $2) \
           AND ($3::text IS NULL OR d.kind = $3) \
         ORDER BY (d.status = 'planned' \
                   AND d.planned_at IS NOT NULL \
                   AND d.planned_at < now()) DESC, \
                  CASE d.status \
                    WHEN 'planned' THEN 0 \
                    WHEN 'failed' THEN 1 \
                    WHEN 'completed' THEN 2 ELSE 3 END, \
                  d.planned_at ASC NULLS LAST, d.slug ASC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(status)
    .bind(kind)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut drills = Vec::with_capacity(rows.len());
    for row in &rows {
        drills.push(drill_from_row(row)?);
    }
    Ok((drills, total))
}

pub async fn get_drill(
    pool: &PgPool,
    center_id: &str,
    drill_id: &str,
) -> Result<Option<DrillRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {DRILL_COLUMNS} {DRILL_FROM} \
         WHERE d.id = $1::uuid AND d.center_id = $2::uuid \
           AND d.deleted_at IS NULL"
    )))
    .bind(drill_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(drill_from_row).transpose()
}

/// Validated drill fields ready to persist.
/// `planned_at_epoch` is epoch seconds.
pub struct DrillFields {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: String,
    pub environment: String,
    pub rto_target_minutes: i32,
    pub cadence_days: i32,
    pub planned_at_epoch: Option<i64>,
}

pub async fn insert_drill_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &DrillFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO recovery_drills \
             (center_id, slug, name, description, kind, \
              environment, rto_target_minutes, \
              cadence_days, planned_at, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, \
                 CASE WHEN $9::bigint IS NULL THEN NULL \
                      ELSE to_timestamp($9::double precision) END, \
                 $10::uuid, $10::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.slug)
    .bind(&fields.name)
    .bind(&fields.description)
    .bind(&fields.kind)
    .bind(&fields.environment)
    .bind(fields.rto_target_minutes)
    .bind(fields.cadence_days)
    .bind(fields.planned_at_epoch)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_drill_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    drill_id: &str,
    fields: &DrillFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE recovery_drills SET \
             slug = $3, name = $4, description = $5, \
             kind = $6, environment = $7, \
             rto_target_minutes = $8, cadence_days = $9, \
             planned_at = CASE WHEN $10::bigint IS NULL \
                               THEN NULL \
                               ELSE to_timestamp($10::double precision) END, \
             updated_at = now(), updated_by = $11::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(drill_id)
    .bind(center_id)
    .bind(&fields.slug)
    .bind(&fields.name)
    .bind(&fields.description)
    .bind(&fields.kind)
    .bind(&fields.environment)
    .bind(fields.rto_target_minutes)
    .bind(fields.cadence_days)
    .bind(fields.planned_at_epoch)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one drill row and returns its status
/// plus cadence for the completion stamp.
pub struct LockedDrill {
    pub status: String,
    pub kind: String,
    pub environment: String,
    pub cadence_days: i32,
    pub rto_target_minutes: i32,
}

pub async fn lock_drill_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    drill_id: &str,
) -> Result<Option<LockedDrill>, ApiError> {
    let row = sqlx::query(
        "SELECT status, kind, environment, \
                cadence_days, rto_target_minutes \
         FROM recovery_drills \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(drill_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedDrill {
            status: row.try_get("status")?,
            kind: row.try_get("kind")?,
            environment: row.try_get("environment")?,
            cadence_days: row.try_get("cadence_days")?,
            rto_target_minutes: row.try_get("rto_target_minutes")?,
        })
    })
    .transpose()
}

/// Records the outcome of one planned drill and
/// stamps the next cadence due time.
pub async fn complete_drill_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    drill_id: &str,
    outcome: &str,
    actual_minutes: i32,
    cadence_days: i32,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE recovery_drills SET \
             status = CASE WHEN $3 = 'passed' \
                           THEN 'completed' ELSE 'failed' END, \
             outcome = $3, actual_minutes = $4, \
             completed_at = now(), \
             next_due_at = now() + make_interval(days => $5), \
             updated_at = now(), updated_by = $6::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(drill_id)
    .bind(center_id)
    .bind(outcome)
    .bind(actual_minutes)
    .bind(cadence_days)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn cancel_drill_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    drill_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE recovery_drills SET status = 'cancelled', \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(drill_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_drill_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    drill_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE recovery_drills \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(drill_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Summary and audit
// ---------------------------------------------------------------------

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM security_test_campaigns \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS campaigns_total, \
           (SELECT count(*) FROM security_test_campaigns \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'planned') AS campaigns_planned, \
           (SELECT count(*) FROM security_test_campaigns \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'in_progress') \
               AS campaigns_in_progress, \
           (SELECT count(*) FROM security_test_campaigns \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'completed') AS campaigns_completed, \
           (SELECT count(*) FROM security_findings \
            WHERE center_id = $1::uuid) AS findings_total, \
           (SELECT count(*) FROM security_findings \
            WHERE center_id = $1::uuid \
              AND status = 'open') AS findings_open, \
           (SELECT count(*) FROM security_findings \
            WHERE center_id = $1::uuid \
              AND status = 'in_remediation') \
               AS findings_in_remediation, \
           (SELECT count(*) FROM security_findings \
            WHERE center_id = $1::uuid \
              AND status IN ('open', 'in_remediation') \
              AND due_at < now()) AS findings_overdue, \
           (SELECT count(*) FROM security_findings \
            WHERE center_id = $1::uuid \
              AND status IN ('open', 'in_remediation') \
              AND severity IN ('critical', 'high') \
              AND due_at < now()) \
               AS findings_overdue_critical_high, \
           (SELECT count(*) FROM security_findings \
            WHERE center_id = $1::uuid \
              AND status = 'resolved') AS findings_resolved, \
           (SELECT count(*) FROM recovery_drills \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS drills_total, \
           (SELECT count(*) FROM recovery_drills \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'planned') AS drills_planned, \
           (SELECT count(*) FROM recovery_drills \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'planned' \
              AND planned_at IS NOT NULL \
              AND planned_at < now()) AS drills_overdue, \
           (SELECT count(*) FROM recovery_drills \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND outcome = 'passed') AS drills_passed, \
           (SELECT count(*) FROM recovery_drills \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND outcome = 'failed') AS drills_failed, \
           (SELECT max(completed_at)::text \
            FROM recovery_drills \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS latest_drill_at, \
           (SELECT min(next_due_at)::text \
            FROM recovery_drills \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND next_due_at IS NOT NULL) \
               AS next_drill_due_at",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        campaigns_total: row.try_get("campaigns_total")?,
        campaigns_planned: row.try_get("campaigns_planned")?,
        campaigns_in_progress: row.try_get("campaigns_in_progress")?,
        campaigns_completed: row.try_get("campaigns_completed")?,
        findings_total: row.try_get("findings_total")?,
        findings_open: row.try_get("findings_open")?,
        findings_in_remediation: row.try_get("findings_in_remediation")?,
        findings_overdue: row.try_get("findings_overdue")?,
        findings_overdue_critical_high: row.try_get("findings_overdue_critical_high")?,
        findings_resolved: row.try_get("findings_resolved")?,
        drills_total: row.try_get("drills_total")?,
        drills_planned: row.try_get("drills_planned")?,
        drills_overdue: row.try_get("drills_overdue")?,
        drills_passed: row.try_get("drills_passed")?,
        drills_failed: row.try_get("drills_failed")?,
        latest_drill_at: row.try_get("latest_drill_at")?,
        next_drill_due_at: row.try_get("next_drill_due_at")?,
    })
}

pub async fn audit_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    action: &str,
    entity: &str,
    entity_id: &str,
    metadata: serde_json::Value,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::jsonb)",
    )
    .bind(center_id)
    .bind(user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}
