//! SQL repository for release management and
//! rollback (phase 9, feature 87): every query is
//! scoped by the caller's `center_id`, release writes
//! run inside the service transaction together with
//! their minute and audit rows, and gate-check
//! aggregates are computed from the live checks so
//! the approval gate always reads the same numbers
//! the list shows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// One release record with its gate-check totals.
#[derive(Debug)]
pub struct ReleaseRow {
    pub id: String,
    pub code: String,
    pub version_label: String,
    pub title: String,
    pub environment: String,
    pub status: String,
    pub planned_release_date: Option<String>,
    pub previous_version_label: Option<String>,
    pub rollback_plan: Option<String>,
    pub note: Option<String>,
    pub submitted_at: Option<String>,
    pub approved_by_name: Option<String>,
    pub approved_at: Option<String>,
    pub released_by_name: Option<String>,
    pub released_at: Option<String>,
    pub rolled_back_by_name: Option<String>,
    pub rolled_back_at: Option<String>,
    pub rollback_reason: Option<String>,
    pub created_by: Option<String>,
    pub created_by_name: Option<String>,
    pub check_count: i64,
    pub passed_checks: i64,
    pub blocking_checks: i64,
    pub waived_checks: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// One pre-release gate check.
#[derive(Debug)]
pub struct CheckRow {
    pub id: String,
    pub release_id: String,
    pub check_code: String,
    pub status: String,
    pub evidence_note: Option<String>,
    pub explanation: Option<String>,
    pub updated_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One immutable minute (review, approval, release,
/// rollback or free note).
#[derive(Debug)]
pub struct MinuteRow {
    pub id: String,
    pub release_id: String,
    pub kind: String,
    pub title: String,
    pub content: String,
    pub outcome: String,
    pub created_by_name: Option<String>,
    pub created_at: String,
}

/// Release counts by status plus blocking gate-check
/// pressure across the center.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub total: i64,
    pub draft: i64,
    pub in_review: i64,
    pub approved: i64,
    pub released: i64,
    pub rolled_back: i64,
    pub cancelled: i64,
    pub blocking_checks: i64,
}

/// Facts the service needs under the row lock:
/// status, creator, who recorded the release and
/// whether a rollback plan is written.
pub struct LockedRelease {
    pub status: String,
    pub created_by: Option<String>,
    pub released_by: Option<String>,
    pub has_rollback_plan: bool,
}

const RELEASE_COLUMNS: &str = "r.id::text AS id, r.code, \
     r.version_label, r.title, r.environment, r.status, \
     r.planned_release_date::text AS planned_release_date, \
     r.previous_version_label, r.rollback_plan, r.note, \
     r.submitted_at::text AS submitted_at, \
     approver.full_name AS approved_by_name, \
     r.approved_at::text AS approved_at, \
     releaser.full_name AS released_by_name, \
     r.released_at::text AS released_at, \
     roller.full_name AS rolled_back_by_name, \
     r.rolled_back_at::text AS rolled_back_at, \
     r.rollback_reason, r.created_by::text AS created_by, \
     creator.full_name AS created_by_name, \
     (SELECT count(*) FROM release_gate_checks c \
      WHERE c.release_id = r.id AND c.deleted_at IS NULL) \
         AS check_count, \
     (SELECT count(*) FROM release_gate_checks c \
      WHERE c.release_id = r.id AND c.deleted_at IS NULL \
        AND c.status = 'passed') \
         AS passed_checks, \
     (SELECT count(*) FROM release_gate_checks c \
      WHERE c.release_id = r.id AND c.deleted_at IS NULL \
        AND c.status IN ('pending', 'failed')) \
         AS blocking_checks, \
     (SELECT count(*) FROM release_gate_checks c \
      WHERE c.release_id = r.id AND c.deleted_at IS NULL \
        AND c.status = 'waived') \
         AS waived_checks, \
     r.created_at::text AS created_at, \
     r.updated_at::text AS updated_at";

const RELEASE_FROM: &str = "FROM release_records r \
     LEFT JOIN users creator ON creator.id = r.created_by \
     LEFT JOIN users approver ON approver.id = r.approved_by \
     LEFT JOIN users releaser ON releaser.id = r.released_by \
     LEFT JOIN users roller ON roller.id = r.rolled_back_by";

fn release_from_row(row: &sqlx::postgres::PgRow) -> Result<ReleaseRow, ApiError> {
    Ok(ReleaseRow {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        version_label: row.try_get("version_label")?,
        title: row.try_get("title")?,
        environment: row.try_get("environment")?,
        status: row.try_get("status")?,
        planned_release_date: row.try_get("planned_release_date")?,
        previous_version_label: row.try_get("previous_version_label")?,
        rollback_plan: row.try_get("rollback_plan")?,
        note: row.try_get("note")?,
        submitted_at: row.try_get("submitted_at")?,
        approved_by_name: row.try_get("approved_by_name")?,
        approved_at: row.try_get("approved_at")?,
        released_by_name: row.try_get("released_by_name")?,
        released_at: row.try_get("released_at")?,
        rolled_back_by_name: row.try_get("rolled_back_by_name")?,
        rolled_back_at: row.try_get("rolled_back_at")?,
        rollback_reason: row.try_get("rollback_reason")?,
        created_by: row.try_get("created_by")?,
        created_by_name: row.try_get("created_by_name")?,
        check_count: row.try_get("check_count")?,
        passed_checks: row.try_get("passed_checks")?,
        blocking_checks: row.try_get("blocking_checks")?,
        waived_checks: row.try_get("waived_checks")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const CHECK_COLUMNS: &str = "c.id::text AS id, \
     c.release_id::text AS release_id, c.check_code, \
     c.status, c.evidence_note, c.explanation, \
     updater.full_name AS updated_by_name, \
     c.created_at::text AS created_at, \
     c.updated_at::text AS updated_at";

const CHECK_FROM: &str = "FROM release_gate_checks c \
     LEFT JOIN users updater ON updater.id = c.updated_by";

fn check_from_row(row: &sqlx::postgres::PgRow) -> Result<CheckRow, ApiError> {
    Ok(CheckRow {
        id: row.try_get("id")?,
        release_id: row.try_get("release_id")?,
        check_code: row.try_get("check_code")?,
        status: row.try_get("status")?,
        evidence_note: row.try_get("evidence_note")?,
        explanation: row.try_get("explanation")?,
        updated_by_name: row.try_get("updated_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

const MINUTE_COLUMNS: &str = "m.id::text AS id, \
     m.release_id::text AS release_id, m.kind, m.title, \
     m.content, m.outcome, \
     author.full_name AS created_by_name, \
     m.created_at::text AS created_at";

const MINUTE_FROM: &str = "FROM release_minutes m \
     LEFT JOIN users author ON author.id = m.created_by";

fn minute_from_row(row: &sqlx::postgres::PgRow) -> Result<MinuteRow, ApiError> {
    Ok(MinuteRow {
        id: row.try_get("id")?,
        release_id: row.try_get("release_id")?,
        kind: row.try_get("kind")?,
        title: row.try_get("title")?,
        content: row.try_get("content")?,
        outcome: row.try_get("outcome")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
    })
}

/// Escapes LIKE wildcards in a search keyword.
pub fn escape_like(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// One page of releases of the center, newest first,
/// optionally filtered by status and searched by
/// code, version or title. Returns rows plus total.
pub async fn list_releases(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    search: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ReleaseRow>, i64), ApiError> {
    let pattern = search.map(|raw| format!("%{}%", escape_like(raw.trim())));
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM release_records r \
         WHERE r.center_id = $1::uuid AND r.deleted_at IS NULL \
           AND ($2::text IS NULL OR r.status = $2) \
           AND ($3::text IS NULL \
                OR r.code ILIKE $3 ESCAPE '\\' \
                OR r.version_label ILIKE $3 ESCAPE '\\' \
                OR r.title ILIKE $3 ESCAPE '\\')",
    )
    .bind(center_id)
    .bind(status)
    .bind(pattern.as_deref())
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RELEASE_COLUMNS} {RELEASE_FROM} \
         WHERE r.center_id = $1::uuid AND r.deleted_at IS NULL \
           AND ($2::text IS NULL OR r.status = $2) \
           AND ($3::text IS NULL \
                OR r.code ILIKE $3 ESCAPE '\\' \
                OR r.version_label ILIKE $3 ESCAPE '\\' \
                OR r.title ILIKE $3 ESCAPE '\\') \
         ORDER BY r.created_at DESC, r.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(status)
    .bind(pattern.as_deref())
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let releases = rows
        .iter()
        .map(release_from_row)
        .collect::<Result<_, _>>()?;
    Ok((releases, total))
}

/// One live release of the center, if it exists there.
pub async fn fetch_release(
    pool: &PgPool,
    center_id: &str,
    release_id: &str,
) -> Result<Option<ReleaseRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RELEASE_COLUMNS} {RELEASE_FROM} \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL"
    )))
    .bind(release_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(release_from_row).transpose()
}

/// Locks one live release row inside a transaction so
/// concurrent transitions serialize on the row.
pub async fn lock_release(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    release_id: &str,
) -> Result<Option<LockedRelease>, ApiError> {
    let row = sqlx::query(
        "SELECT status, created_by::text AS created_by, \
                released_by::text AS released_by, \
                (rollback_plan IS NOT NULL \
                 AND btrim(rollback_plan) <> '') \
                    AS has_rollback_plan \
         FROM release_records \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(release_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedRelease {
            status: row.try_get("status")?,
            created_by: row.try_get("created_by")?,
            released_by: row.try_get("released_by")?,
            has_rollback_plan: row.try_get("has_rollback_plan")?,
        })),
        None => Ok(None),
    }
}

/// Gate-check totals of one release, read inside the
/// approval transaction after the row lock.
pub async fn check_totals(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    release_id: &str,
) -> Result<(i64, i64), ApiError> {
    let row = sqlx::query(
        "SELECT count(*) AS check_count, \
                count(*) FILTER ( \
                    WHERE status IN ('pending', 'failed')) \
                    AS blocking \
         FROM release_gate_checks \
         WHERE release_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(release_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok((row.try_get("check_count")?, row.try_get("blocking")?))
}

/// Validated release fields, ready to bind.
pub struct ReleaseFields<'a> {
    pub code: &'a str,
    pub version_label: &'a str,
    pub title: &'a str,
    pub environment: &'a str,
    pub planned_release_date: Option<&'a str>,
    pub previous_version_label: Option<&'a str>,
    pub rollback_plan: Option<&'a str>,
    pub note: Option<&'a str>,
}

pub async fn insert_release(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &ReleaseFields<'_>,
) -> Result<String, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        "INSERT INTO release_records \
             (center_id, code, version_label, title, \
              environment, planned_release_date, \
              previous_version_label, rollback_plan, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6::date, $7, \
                 $8, $9, $10::uuid, $10::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.code)
    .bind(fields.version_label)
    .bind(fields.title)
    .bind(fields.environment)
    .bind(fields.planned_release_date)
    .bind(fields.previous_version_label)
    .bind(fields.rollback_plan)
    .bind(fields.note)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await
}

pub async fn update_release_fields(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    release_id: &str,
    user_id: &str,
    fields: &ReleaseFields<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE release_records \
         SET code = $3, version_label = $4, title = $5, \
             environment = $6, \
             planned_release_date = $7::date, \
             previous_version_label = $8, \
             rollback_plan = $9, note = $10, \
             updated_at = now(), updated_by = $11::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(release_id)
    .bind(center_id)
    .bind(fields.code)
    .bind(fields.version_label)
    .bind(fields.title)
    .bind(fields.environment)
    .bind(fields.planned_release_date)
    .bind(fields.previous_version_label)
    .bind(fields.rollback_plan)
    .bind(fields.note)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn soft_delete_release(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    release_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE release_records \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(release_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Applies one lifecycle transition. `stamp` selects
/// the extra columns the transition closes:
/// `submitted`, `returned`, `approved`, `released`,
/// `rolled_back` or `none` (cancel). The caller has
/// already locked the row and validated the move.
pub async fn apply_transition(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    release_id: &str,
    user_id: &str,
    status: &str,
    stamp: &str,
    rollback_reason: Option<&str>,
) -> Result<(), ApiError> {
    let stamp_sql = match stamp {
        "submitted" => ", submitted_at = now()",
        "returned" => ", submitted_at = NULL",
        "approved" => ", approved_by = $4::uuid, approved_at = now()",
        "released" => ", released_by = $4::uuid, released_at = now()",
        "rolled_back" => {
            ", rolled_back_by = $4::uuid, rolled_back_at = now(), \
              rollback_reason = $5"
        }
        _ => "",
    };
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE release_records \
         SET status = $3, updated_at = now(), \
             updated_by = $4::uuid{stamp_sql} \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL"
    )))
    .bind(release_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .bind(rollback_reason)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// All live gate checks of one release, ordered by
/// check code.
pub async fn list_checks(
    pool: &PgPool,
    center_id: &str,
    release_id: &str,
) -> Result<Vec<CheckRow>, ApiError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CHECK_COLUMNS} {CHECK_FROM} \
         WHERE c.release_id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL \
         ORDER BY c.check_code"
    )))
    .bind(release_id)
    .bind(center_id)
    .fetch_all(pool)
    .await?;
    rows.iter().map(check_from_row).collect()
}

/// Inserts or replaces the live check of one code in
/// the release (the partial unique index is the
/// conflict target), returning the check id.
#[expect(
    clippy::too_many_arguments,
    reason = "one bind per check column plus the transaction scope"
)]
pub async fn upsert_check(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    release_id: &str,
    user_id: &str,
    check_code: &str,
    status: &str,
    evidence_note: Option<&str>,
    explanation: Option<&str>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO release_gate_checks \
             (center_id, release_id, check_code, status, \
              evidence_note, explanation, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7::uuid, $7::uuid) \
         ON CONFLICT (release_id, check_code) \
             WHERE deleted_at IS NULL \
         DO UPDATE SET status = EXCLUDED.status, \
             evidence_note = EXCLUDED.evidence_note, \
             explanation = EXCLUDED.explanation, \
             updated_at = now(), updated_by = EXCLUDED.updated_by \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(release_id)
    .bind(check_code)
    .bind(status)
    .bind(evidence_note)
    .bind(explanation)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn soft_delete_check(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    release_id: &str,
    check_id: &str,
    user_id: &str,
) -> Result<bool, ApiError> {
    let result = sqlx::query(
        "UPDATE release_gate_checks \
         SET deleted_at = now(), deleted_by = $4::uuid, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND release_id = $2::uuid \
           AND center_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(check_id)
    .bind(release_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// One page of minutes of one release, newest first.
pub async fn list_minutes(
    pool: &PgPool,
    center_id: &str,
    release_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MinuteRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM release_minutes \
         WHERE release_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(release_id)
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {MINUTE_COLUMNS} {MINUTE_FROM} \
         WHERE m.release_id = $1::uuid AND m.center_id = $2::uuid \
           AND m.deleted_at IS NULL \
         ORDER BY m.created_at DESC, m.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(release_id)
    .bind(center_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let minutes = rows.iter().map(minute_from_row).collect::<Result<_, _>>()?;
    Ok((minutes, total))
}

#[expect(
    clippy::too_many_arguments,
    reason = "one bind per minute column plus the transaction scope"
)]
pub async fn insert_minute(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    release_id: &str,
    user_id: &str,
    kind: &str,
    title: &str,
    content: &str,
    outcome: &str,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO release_minutes \
             (center_id, release_id, kind, title, content, \
              outcome, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(release_id)
    .bind(kind)
    .bind(title)
    .bind(content)
    .bind(outcome)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Center summary: releases by status and blocking
/// gate checks on releases still being prepared.
pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT count(*) AS total, \
                count(*) FILTER (WHERE status = 'draft') AS draft, \
                count(*) FILTER (WHERE status = 'in_review') \
                    AS in_review, \
                count(*) FILTER (WHERE status = 'approved') \
                    AS approved, \
                count(*) FILTER (WHERE status = 'released') \
                    AS released, \
                count(*) FILTER (WHERE status = 'rolled_back') \
                    AS rolled_back, \
                count(*) FILTER (WHERE status = 'cancelled') \
                    AS cancelled, \
                (SELECT count(*) \
                 FROM release_gate_checks c \
                 JOIN release_records open_release \
                   ON open_release.id = c.release_id \
                 WHERE c.center_id = $1::uuid \
                   AND c.deleted_at IS NULL \
                   AND open_release.deleted_at IS NULL \
                   AND open_release.status IN \
                       ('draft', 'in_review') \
                   AND c.status IN ('pending', 'failed')) \
                    AS blocking_checks \
         FROM release_records \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        total: row.try_get("total")?,
        draft: row.try_get("draft")?,
        in_review: row.try_get("in_review")?,
        approved: row.try_get("approved")?,
        released: row.try_get("released")?,
        rolled_back: row.try_get("rolled_back")?,
        cancelled: row.try_get("cancelled")?,
        blocking_checks: row.try_get("blocking_checks")?,
    })
}

/// Audit one write inside its transaction. Metadata
/// is code/status/counts only -- never the title,
/// note, rollback plan, evidence, explanation or
/// minute content.
pub async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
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
