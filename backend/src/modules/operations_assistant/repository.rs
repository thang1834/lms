//! SQL repository for the operations
//! assistant suggestion ledger (feature 51):
//! every query is scoped by the caller's
//! `center_id`, and writes run inside the
//! service transaction together with their
//! audit rows. Generation reads counts from
//! classes, enrollments, sessions, internal
//! tasks, CRM leads and tuition invoices and
//! writes nothing back into those tables; a
//! suggestion is a proposal for a human
//! decision, never an applied change.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

/// One deterministic rule of a center, with
/// its suggestion rollups.
#[derive(Debug, Clone)]
pub struct RuleRow {
    pub id: String,
    pub code: String,
    pub display_name: String,
    pub rule_kind: String,
    pub is_enabled: bool,
    pub threshold_percent: Option<i32>,
    pub threshold_count: Option<i32>,
    pub window_days: Option<i32>,
    pub priority: String,
    pub description: Option<String>,
    pub suggestions_total: i64,
    pub suggestions_pending: i64,
    pub last_run_at: Option<String>,
    pub last_suggestions_created: Option<i32>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One suggestion in the ledger, with the
/// names of the people who proposed, decided
/// and recorded it.
#[derive(Debug, Clone)]
pub struct SuggestionRow {
    pub id: String,
    pub rule_id: Option<String>,
    pub rule_code: Option<String>,
    pub rule_display_name: Option<String>,
    pub source: String,
    pub kind: String,
    pub title: String,
    pub detail: Option<String>,
    pub priority: String,
    pub status: String,
    pub subject_kind: String,
    pub subject_id: Option<String>,
    pub subject_label: Option<String>,
    pub observed_value: Option<i64>,
    pub threshold_value: Option<i64>,
    pub metric_unit: Option<String>,
    pub decided_by_name: Option<String>,
    pub decided_at: Option<String>,
    pub rejection_reason: Option<String>,
    pub applied_by_name: Option<String>,
    pub applied_at: Option<String>,
    pub applied_note: Option<String>,
    pub created_by_id: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One generation run. A NULL rule means the
/// run evaluated every enabled rule.
#[derive(Debug, Clone)]
pub struct RunRow {
    pub id: String,
    pub rule_id: Option<String>,
    pub rule_code: Option<String>,
    pub rule_display_name: Option<String>,
    pub rules_evaluated: i32,
    pub findings_total: i32,
    pub suggestions_created: i32,
    pub suggestions_skipped: i32,
    pub evaluated_at: String,
    pub created_by_name: Option<String>,
    pub created_at: String,
}

/// Ledger counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub rules_total: i64,
    pub rules_enabled: i64,
    pub suggestions_total: i64,
    pub suggestions_pending: i64,
    pub suggestions_approved: i64,
    pub suggestions_rejected: i64,
    pub suggestions_applied: i64,
    pub suggestions_pending_high_priority: i64,
    pub runs_total: i64,
    pub last_run_at: Option<String>,
}

const RULE_COLUMNS: &str = "r.id::text AS id, r.code, \
    r.display_name, r.rule_kind, r.is_enabled, \
    r.threshold_percent, r.threshold_count, \
    r.window_days, r.priority, r.description, \
    (SELECT count(*) \
     FROM operations_assistant_suggestions s \
     WHERE s.rule_id = r.id \
       AND s.deleted_at IS NULL) AS suggestions_total, \
    (SELECT count(*) \
     FROM operations_assistant_suggestions s \
     WHERE s.rule_id = r.id \
       AND s.deleted_at IS NULL \
       AND s.status = 'pending') AS suggestions_pending, \
    r.last_run_at::text AS last_run_at, \
    r.last_suggestions_created, \
    u.full_name AS created_by_name, \
    r.created_at::text AS created_at, \
    r.updated_at::text AS updated_at";

const RULE_FROM: &str = "FROM operations_assistant_rules r \
    LEFT JOIN users u ON u.id = r.created_by";

const SUGGESTION_COLUMNS: &str = "s.id::text AS id, \
    s.rule_id::text AS rule_id, \
    r.code AS rule_code, \
    r.display_name AS rule_display_name, \
    s.source, s.kind, s.title, s.detail, \
    s.priority, s.status, s.subject_kind, \
    s.subject_id::text AS subject_id, \
    s.subject_label, s.observed_value, \
    s.threshold_value, s.metric_unit, \
    du.full_name AS decided_by_name, \
    s.decided_at::text AS decided_at, \
    s.rejection_reason, \
    au.full_name AS applied_by_name, \
    s.applied_at::text AS applied_at, \
    s.applied_note, \
    s.created_by::text AS created_by_id, \
    cu.full_name AS created_by_name, \
    s.created_at::text AS created_at, \
    s.updated_at::text AS updated_at";

const SUGGESTION_FROM: &str = "FROM operations_assistant_suggestions s \
    LEFT JOIN operations_assistant_rules r \
        ON r.id = s.rule_id \
    LEFT JOIN users cu ON cu.id = s.created_by \
    LEFT JOIN users du ON du.id = s.decided_by \
    LEFT JOIN users au ON au.id = s.applied_by";

const RUN_COLUMNS: &str = "g.id::text AS id, \
    g.rule_id::text AS rule_id, \
    r.code AS rule_code, \
    r.display_name AS rule_display_name, \
    g.rules_evaluated, g.findings_total, \
    g.suggestions_created, g.suggestions_skipped, \
    g.evaluated_at::text AS evaluated_at, \
    u.full_name AS created_by_name, \
    g.created_at::text AS created_at";

const RUN_FROM: &str = "FROM operations_assistant_runs g \
    LEFT JOIN operations_assistant_rules r \
        ON r.id = g.rule_id \
    LEFT JOIN users u ON u.id = g.created_by";

fn rule_from_row(row: &sqlx::postgres::PgRow) -> Result<RuleRow, ApiError> {
    Ok(RuleRow {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        display_name: row.try_get("display_name")?,
        rule_kind: row.try_get("rule_kind")?,
        is_enabled: row.try_get("is_enabled")?,
        threshold_percent: row.try_get("threshold_percent")?,
        threshold_count: row.try_get("threshold_count")?,
        window_days: row.try_get("window_days")?,
        priority: row.try_get("priority")?,
        description: row.try_get("description")?,
        suggestions_total: row.try_get("suggestions_total")?,
        suggestions_pending: row.try_get("suggestions_pending")?,
        last_run_at: row.try_get("last_run_at")?,
        last_suggestions_created: row.try_get("last_suggestions_created")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn suggestion_from_row(row: &sqlx::postgres::PgRow) -> Result<SuggestionRow, ApiError> {
    Ok(SuggestionRow {
        id: row.try_get("id")?,
        rule_id: row.try_get("rule_id")?,
        rule_code: row.try_get("rule_code")?,
        rule_display_name: row.try_get("rule_display_name")?,
        source: row.try_get("source")?,
        kind: row.try_get("kind")?,
        title: row.try_get("title")?,
        detail: row.try_get("detail")?,
        priority: row.try_get("priority")?,
        status: row.try_get("status")?,
        subject_kind: row.try_get("subject_kind")?,
        subject_id: row.try_get("subject_id")?,
        subject_label: row.try_get("subject_label")?,
        observed_value: row.try_get("observed_value")?,
        threshold_value: row.try_get("threshold_value")?,
        metric_unit: row.try_get("metric_unit")?,
        decided_by_name: row.try_get("decided_by_name")?,
        decided_at: row.try_get("decided_at")?,
        rejection_reason: row.try_get("rejection_reason")?,
        applied_by_name: row.try_get("applied_by_name")?,
        applied_at: row.try_get("applied_at")?,
        applied_note: row.try_get("applied_note")?,
        created_by_id: row.try_get("created_by_id")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn run_from_row(row: &sqlx::postgres::PgRow) -> Result<RunRow, ApiError> {
    Ok(RunRow {
        id: row.try_get("id")?,
        rule_id: row.try_get("rule_id")?,
        rule_code: row.try_get("rule_code")?,
        rule_display_name: row.try_get("rule_display_name")?,
        rules_evaluated: row.try_get("rules_evaluated")?,
        findings_total: row.try_get("findings_total")?,
        suggestions_created: row.try_get("suggestions_created")?,
        suggestions_skipped: row.try_get("suggestions_skipped")?,
        evaluated_at: row.try_get("evaluated_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
    })
}

// ---------------------------------------------------------------------
// Rules
// ---------------------------------------------------------------------

/// Whether another live rule of this center
/// already uses the code.
pub async fn code_taken(
    pool: &PgPool,
    center_id: &str,
    code: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM operations_assistant_rules \
         WHERE center_id = $1::uuid AND code = $2 \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR id <> $3::uuid)",
    )
    .bind(center_id)
    .bind(code)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_rules(
    pool: &PgPool,
    center_id: &str,
    rule_kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RuleRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM operations_assistant_rules \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR rule_kind = $2)",
    )
    .bind(center_id)
    .bind(rule_kind)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RULE_COLUMNS} {RULE_FROM} \
         WHERE r.center_id = $1::uuid \
           AND r.deleted_at IS NULL \
           AND ($2::text IS NULL OR r.rule_kind = $2) \
         ORDER BY r.is_enabled DESC, r.rule_kind ASC, \
                  r.code ASC, r.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(rule_kind)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut rules = Vec::with_capacity(rows.len());
    for row in &rows {
        rules.push(rule_from_row(row)?);
    }
    Ok((rules, total))
}

pub async fn get_rule(
    pool: &PgPool,
    center_id: &str,
    rule_id: &str,
) -> Result<Option<RuleRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RULE_COLUMNS} {RULE_FROM} \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL"
    )))
    .bind(rule_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(rule_from_row).transpose()
}

/// Validated rule fields ready to persist.
/// Only the parameters the kind uses are set.
pub struct RuleFields {
    pub code: String,
    pub display_name: String,
    pub rule_kind: String,
    pub is_enabled: bool,
    pub threshold_percent: Option<i32>,
    pub threshold_count: Option<i32>,
    pub window_days: Option<i32>,
    pub priority: String,
    pub description: Option<String>,
}

pub async fn insert_rule_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &RuleFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO operations_assistant_rules \
             (center_id, code, display_name, rule_kind, \
              is_enabled, threshold_percent, \
              threshold_count, window_days, priority, \
              description, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, \
                 $9, $10, $11::uuid, $11::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.code)
    .bind(&fields.display_name)
    .bind(&fields.rule_kind)
    .bind(fields.is_enabled)
    .bind(fields.threshold_percent)
    .bind(fields.threshold_count)
    .bind(fields.window_days)
    .bind(&fields.priority)
    .bind(&fields.description)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_rule_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    rule_id: &str,
    fields: &RuleFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE operations_assistant_rules SET \
             code = $3, display_name = $4, \
             rule_kind = $5, is_enabled = $6, \
             threshold_percent = $7, \
             threshold_count = $8, window_days = $9, \
             priority = $10, description = $11, \
             updated_at = now(), updated_by = $12::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(rule_id)
    .bind(center_id)
    .bind(&fields.code)
    .bind(&fields.display_name)
    .bind(&fields.rule_kind)
    .bind(fields.is_enabled)
    .bind(fields.threshold_percent)
    .bind(fields.threshold_count)
    .bind(fields.window_days)
    .bind(&fields.priority)
    .bind(&fields.description)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Soft-deletes one rule. Suggestions it
/// raised stay in the ledger as history and
/// keep pointing at it.
pub async fn delete_rule_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    rule_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE operations_assistant_rules SET \
             deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(rule_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The rule fields a generation run decides
/// on, locked so a concurrent edit or run
/// serializes per rule.
pub struct LockedRule {
    pub id: String,
    pub code: String,
    pub rule_kind: String,
    pub is_enabled: bool,
    pub threshold_percent: Option<i32>,
    pub threshold_count: Option<i32>,
    pub window_days: Option<i32>,
    pub priority: String,
}

fn locked_rule_from_row(row: &sqlx::postgres::PgRow) -> Result<LockedRule, ApiError> {
    Ok(LockedRule {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        rule_kind: row.try_get("rule_kind")?,
        is_enabled: row.try_get("is_enabled")?,
        threshold_percent: row.try_get("threshold_percent")?,
        threshold_count: row.try_get("threshold_count")?,
        window_days: row.try_get("window_days")?,
        priority: row.try_get("priority")?,
    })
}

pub async fn lock_rule_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    rule_id: &str,
) -> Result<Option<LockedRule>, ApiError> {
    let row = sqlx::query(
        "SELECT id::text AS id, code, rule_kind, is_enabled, \
                threshold_percent, threshold_count, \
                window_days, priority \
         FROM operations_assistant_rules \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(rule_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.as_ref().map(locked_rule_from_row).transpose()
}

/// Every enabled live rule of the center,
/// locked in code order for one run.
pub async fn lock_enabled_rules_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
) -> Result<Vec<LockedRule>, ApiError> {
    let rows = sqlx::query(
        "SELECT id::text AS id, code, rule_kind, is_enabled, \
                threshold_percent, threshold_count, \
                window_days, priority \
         FROM operations_assistant_rules \
         WHERE center_id = $1::uuid AND is_enabled \
           AND deleted_at IS NULL \
         ORDER BY code ASC, id ASC FOR UPDATE",
    )
    .bind(center_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut rules = Vec::with_capacity(rows.len());
    for row in &rows {
        rules.push(locked_rule_from_row(row)?);
    }
    Ok(rules)
}

pub async fn stamp_rule_run_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    rule_id: &str,
    suggestions_created: i32,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE operations_assistant_rules SET \
             last_run_at = now(), \
             last_suggestions_created = $3, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(rule_id)
    .bind(center_id)
    .bind(suggestions_created)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Findings over the center's own data
// ---------------------------------------------------------------------

/// One class whose fill rate crossed a rule
/// threshold. Percent is the floored share
/// of active enrollments over capacity.
pub struct ClassFillFinding {
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub capacity: i32,
    pub active_enrollments: i64,
    pub fill_percent: i64,
}

/// Planned or ongoing classes below
/// (`underfilled`) or at/above the fill-rate
/// threshold, worst first, capped so one run
/// stays bounded.
pub async fn class_fill_findings_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    rule_kind: &str,
    threshold_percent: i32,
    cap: i64,
) -> Result<Vec<ClassFillFinding>, ApiError> {
    let (comparison, order) = if rule_kind == "class_underfilled" {
        ("<", "ASC")
    } else {
        (">=", "DESC")
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT c.id::text AS class_id, c.code AS class_code, \
                c.name AS class_name, c.capacity, \
                count(e.id) AS active_enrollments, \
                (100 * count(e.id)) / c.capacity \
                    AS fill_percent \
         FROM classes c \
         LEFT JOIN enrollments e \
           ON e.class_id = c.id \
          AND e.center_id = c.center_id \
          AND e.status = 'active' \
          AND e.deleted_at IS NULL \
         WHERE c.center_id = $1::uuid \
           AND c.deleted_at IS NULL \
           AND c.status IN ('planned', 'ongoing') \
         GROUP BY c.id, c.code, c.name, c.capacity \
         HAVING (100 * count(e.id)) / c.capacity \
                {comparison} $2 \
         ORDER BY fill_percent {order}, c.code ASC \
         LIMIT $3"
    )))
    .bind(center_id)
    .bind(i64::from(threshold_percent))
    .bind(cap)
    .fetch_all(&mut **tx)
    .await?;
    let mut findings = Vec::with_capacity(rows.len());
    for row in &rows {
        findings.push(ClassFillFinding {
            class_id: row.try_get("class_id")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            capacity: row.try_get("capacity")?,
            active_enrollments: row.try_get("active_enrollments")?,
            fill_percent: row.try_get("fill_percent")?,
        });
    }
    Ok(findings)
}

/// Scheduled sessions starting inside the
/// window with no teacher assigned yet.
pub async fn count_sessions_without_teacher_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    window_days: i32,
) -> Result<i64, ApiError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id \
         WHERE s.center_id = $1::uuid \
           AND s.deleted_at IS NULL \
           AND s.status = 'scheduled' \
           AND s.teacher_id IS NULL \
           AND s.starts_at > now() \
           AND s.starts_at <= now() \
               + make_interval(days => $2) \
           AND c.deleted_at IS NULL \
           AND c.status IN ('planned', 'ongoing')",
    )
    .bind(center_id)
    .bind(window_days)
    .fetch_one(&mut **tx)
    .await?;
    Ok(count)
}

/// Open internal tasks already past their SLA
/// deadline (feature 54 owns the tasks; this
/// only counts them).
pub async fn count_overdue_internal_tasks_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
) -> Result<i64, ApiError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM internal_tasks \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND status IN ('open', 'in_progress', 'blocked') \
           AND due_at < now()",
    )
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(count)
}

/// Admissions leads whose next follow-up is
/// overdue by at least the window.
pub async fn count_stale_crm_leads_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    window_days: i32,
) -> Result<i64, ApiError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM crm_leads \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND status IN ('new', 'contacted') \
           AND next_follow_up_at IS NOT NULL \
           AND next_follow_up_at < now() \
               - make_interval(days => $2)",
    )
    .bind(center_id)
    .bind(window_days)
    .fetch_one(&mut **tx)
    .await?;
    Ok(count)
}

/// Tuition invoices still owed past their due
/// date by at least the window: how many, and
/// the aggregate amount still outstanding.
/// No student is named anywhere.
pub struct OverdueInvoices {
    pub count: i64,
    pub outstanding_vnd: i64,
}

pub async fn overdue_tuition_invoices_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    window_days: i32,
) -> Result<OverdueInvoices, ApiError> {
    let row = sqlx::query(
        "SELECT count(*) AS invoice_count, \
                COALESCE(sum(total_amount_vnd \
                             - paid_amount_vnd), 0)::bigint \
                    AS outstanding_vnd \
         FROM tuition_invoices \
         WHERE center_id = $1::uuid \
           AND deleted_at IS NULL \
           AND status IN ('unpaid', 'partially_paid') \
           AND due_date < (now() \
               AT TIME ZONE 'Asia/Ho_Chi_Minh')::date \
               - $2::integer",
    )
    .bind(center_id)
    .bind(window_days)
    .fetch_one(&mut **tx)
    .await?;
    Ok(OverdueInvoices {
        count: row.try_get("invoice_count")?,
        outstanding_vnd: row.try_get("outstanding_vnd")?,
    })
}

// ---------------------------------------------------------------------
// Suggestions
// ---------------------------------------------------------------------

/// Validated suggestion fields ready to
/// persist, from a rule finding or stated by
/// staff.
pub struct SuggestionFields {
    pub rule_id: Option<String>,
    pub source: String,
    pub kind: String,
    pub title: String,
    pub detail: Option<String>,
    pub priority: String,
    pub subject_kind: String,
    pub subject_id: Option<String>,
    pub subject_label: Option<String>,
    pub observed_value: Option<i64>,
    pub threshold_value: Option<i64>,
    pub metric_unit: Option<String>,
    pub fingerprint: Option<String>,
}

/// Inserts one suggestion. A rule finding
/// whose fingerprint already has a pending
/// or approved suggestion is skipped
/// (`Ok(None)`) instead of duplicated, which
/// is what makes re-running safe.
pub async fn insert_suggestion_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &SuggestionFields,
) -> Result<Option<String>, ApiError> {
    let id: Option<String> = sqlx::query_scalar(
        "INSERT INTO operations_assistant_suggestions \
             (center_id, rule_id, source, kind, title, \
              detail, priority, subject_kind, \
              subject_id, subject_label, \
              observed_value, threshold_value, \
              metric_unit, fingerprint, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, \
                 $8, $9::uuid, $10, $11, $12, $13, $14, \
                 $15::uuid, $15::uuid) \
         ON CONFLICT (center_id, fingerprint) \
             WHERE deleted_at IS NULL \
               AND fingerprint IS NOT NULL \
               AND status IN ('pending', 'approved') \
             DO NOTHING \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.rule_id)
    .bind(&fields.source)
    .bind(&fields.kind)
    .bind(&fields.title)
    .bind(&fields.detail)
    .bind(&fields.priority)
    .bind(&fields.subject_kind)
    .bind(&fields.subject_id)
    .bind(&fields.subject_label)
    .bind(fields.observed_value)
    .bind(fields.threshold_value)
    .bind(&fields.metric_unit)
    .bind(&fields.fingerprint)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(id)
}

#[expect(
    clippy::too_many_arguments,
    reason = "one bind per list filter plus pagination, mirroring the query parameters"
)]
pub async fn list_suggestions(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    kind: Option<&str>,
    priority: Option<&str>,
    source: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SuggestionRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) \
         FROM operations_assistant_suggestions \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR kind = $3) \
           AND ($4::text IS NULL OR priority = $4) \
           AND ($5::text IS NULL OR source = $5)",
    )
    .bind(center_id)
    .bind(status)
    .bind(kind)
    .bind(priority)
    .bind(source)
    .fetch_one(pool)
    .await?;
    // Pending first, then approved (waiting to
    // be recorded applied), decided history
    // last; inside a status, urgent first.
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SUGGESTION_COLUMNS} {SUGGESTION_FROM} \
         WHERE s.center_id = $1::uuid \
           AND s.deleted_at IS NULL \
           AND ($2::text IS NULL OR s.status = $2) \
           AND ($3::text IS NULL OR s.kind = $3) \
           AND ($4::text IS NULL OR s.priority = $4) \
           AND ($5::text IS NULL OR s.source = $5) \
         ORDER BY CASE s.status \
                    WHEN 'pending' THEN 0 \
                    WHEN 'approved' THEN 1 \
                    WHEN 'applied' THEN 2 \
                    ELSE 3 END ASC, \
                  CASE s.priority \
                    WHEN 'urgent' THEN 0 \
                    WHEN 'high' THEN 1 \
                    WHEN 'normal' THEN 2 \
                    ELSE 3 END ASC, \
                  s.created_at DESC, s.id DESC \
         LIMIT $6 OFFSET $7"
    )))
    .bind(center_id)
    .bind(status)
    .bind(kind)
    .bind(priority)
    .bind(source)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut suggestions = Vec::with_capacity(rows.len());
    for row in &rows {
        suggestions.push(suggestion_from_row(row)?);
    }
    Ok((suggestions, total))
}

pub async fn get_suggestion(
    pool: &PgPool,
    center_id: &str,
    suggestion_id: &str,
) -> Result<Option<SuggestionRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SUGGESTION_COLUMNS} {SUGGESTION_FROM} \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL"
    )))
    .bind(suggestion_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(suggestion_from_row).transpose()
}

/// Locks one suggestion row and returns the
/// fields the lifecycle transitions decide
/// on, so concurrent decisions serialize.
pub struct LockedSuggestion {
    pub source: String,
    pub kind: String,
    pub priority: String,
    pub status: String,
    pub created_by_id: Option<String>,
}

pub async fn lock_suggestion_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    suggestion_id: &str,
) -> Result<Option<LockedSuggestion>, ApiError> {
    let row = sqlx::query(
        "SELECT source, kind, priority, status, \
                created_by::text AS created_by_id \
         FROM operations_assistant_suggestions \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(suggestion_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedSuggestion {
            source: row.try_get("source")?,
            kind: row.try_get("kind")?,
            priority: row.try_get("priority")?,
            status: row.try_get("status")?,
            created_by_id: row.try_get("created_by_id")?,
        })
    })
    .transpose()
}

/// Replaces the stated fields of one manual
/// suggestion that is still pending.
#[expect(
    clippy::too_many_arguments,
    reason = "one bind per stated field plus the transaction scope"
)]
pub async fn update_manual_suggestion_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    suggestion_id: &str,
    kind: &str,
    title: &str,
    detail: Option<&str>,
    priority: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE operations_assistant_suggestions SET \
             kind = $3, title = $4, detail = $5, \
             priority = $6, updated_at = now(), \
             updated_by = $7::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(suggestion_id)
    .bind(center_id)
    .bind(kind)
    .bind(title)
    .bind(detail)
    .bind(priority)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn approve_suggestion_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    suggestion_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE operations_assistant_suggestions SET \
             status = 'approved', \
             decided_by = $3::uuid, decided_at = now(), \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(suggestion_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn reject_suggestion_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    suggestion_id: &str,
    reason: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE operations_assistant_suggestions SET \
             status = 'rejected', \
             decided_by = $3::uuid, decided_at = now(), \
             rejection_reason = $4, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(suggestion_id)
    .bind(center_id)
    .bind(user_id)
    .bind(reason)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Records that an approved suggestion was
/// carried out by hand in the owning module.
/// Nothing in that module is changed here.
pub async fn apply_suggestion_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    suggestion_id: &str,
    note: Option<&str>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE operations_assistant_suggestions SET \
             status = 'applied', \
             applied_by = $3::uuid, applied_at = now(), \
             applied_note = $4, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(suggestion_id)
    .bind(center_id)
    .bind(user_id)
    .bind(note)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_suggestion_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    suggestion_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE operations_assistant_suggestions SET \
             deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(suggestion_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Runs and summary
// ---------------------------------------------------------------------

/// Validated run counts ready to persist.
pub struct RunFields {
    pub rule_id: Option<String>,
    pub rules_evaluated: i32,
    pub findings_total: i32,
    pub suggestions_created: i32,
    pub suggestions_skipped: i32,
}

pub async fn insert_run_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &RunFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO operations_assistant_runs \
             (center_id, rule_id, rules_evaluated, \
              findings_total, suggestions_created, \
              suggestions_skipped, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.rule_id)
    .bind(fields.rules_evaluated)
    .bind(fields.findings_total)
    .bind(fields.suggestions_created)
    .bind(fields.suggestions_skipped)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn list_runs(
    pool: &PgPool,
    center_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RunRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM operations_assistant_runs \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} {RUN_FROM} \
         WHERE g.center_id = $1::uuid \
           AND g.deleted_at IS NULL \
         ORDER BY g.evaluated_at DESC, g.id DESC \
         LIMIT $2 OFFSET $3"
    )))
    .bind(center_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut runs = Vec::with_capacity(rows.len());
    for row in &rows {
        runs.push(run_from_row(row)?);
    }
    Ok((runs, total))
}

pub async fn get_run(
    pool: &PgPool,
    center_id: &str,
    run_id: &str,
) -> Result<Option<RunRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} {RUN_FROM} \
         WHERE g.id = $1::uuid AND g.center_id = $2::uuid \
           AND g.deleted_at IS NULL"
    )))
    .bind(run_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(run_from_row).transpose()
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM operations_assistant_rules \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS rules_total, \
           (SELECT count(*) FROM operations_assistant_rules \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND is_enabled) AS rules_enabled, \
           (SELECT count(*) \
            FROM operations_assistant_suggestions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) \
               AS suggestions_total, \
           (SELECT count(*) \
            FROM operations_assistant_suggestions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'pending') \
               AS suggestions_pending, \
           (SELECT count(*) \
            FROM operations_assistant_suggestions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'approved') \
               AS suggestions_approved, \
           (SELECT count(*) \
            FROM operations_assistant_suggestions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'rejected') \
               AS suggestions_rejected, \
           (SELECT count(*) \
            FROM operations_assistant_suggestions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'applied') \
               AS suggestions_applied, \
           (SELECT count(*) \
            FROM operations_assistant_suggestions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'pending' \
              AND priority IN ('urgent', 'high')) \
               AS suggestions_pending_high_priority, \
           (SELECT count(*) FROM operations_assistant_runs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS runs_total, \
           (SELECT max(evaluated_at)::text \
            FROM operations_assistant_runs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS last_run_at",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        rules_total: row.try_get("rules_total")?,
        rules_enabled: row.try_get("rules_enabled")?,
        suggestions_total: row.try_get("suggestions_total")?,
        suggestions_pending: row.try_get("suggestions_pending")?,
        suggestions_approved: row.try_get("suggestions_approved")?,
        suggestions_rejected: row.try_get("suggestions_rejected")?,
        suggestions_applied: row.try_get("suggestions_applied")?,
        suggestions_pending_high_priority: row.try_get("suggestions_pending_high_priority")?,
        runs_total: row.try_get("runs_total")?,
        last_run_at: row.try_get("last_run_at")?,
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
