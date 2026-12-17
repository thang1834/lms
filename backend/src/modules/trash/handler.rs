//! HTTP handlers for the trash and restore of soft-deleted
//! records (phase 9, feature 97, issue #169).
//!
//! Supported domains are the master-data and question-bank
//! records whose restore is safe to automate: campuses,
//! rooms, subjects, courses, classes, bank questions,
//! quizzes, exam matrix templates, bank folders and bank
//! tags. Every other soft-deleted table (enrollments,
//! attendance, submissions, quiz attempts, orders,
//! contracts, payroll, notifications, care logs, ...) is
//! deliberately not listed in this slice: those rows are
//! learning/financial history, and restoring or purging
//! them needs an owner decision per domain instead of a
//! generic switch. They stay soft-deleted and untouched.
//!
//! Listing and restoring go to `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER` of the caller's center (the issue
//! roles, recorded as an assumption for the owner);
//! permanent purge is `SUPER_ADMIN` only, requires the
//! record code/name typed back exactly, is blocked while
//! any row still references the record (live references are
//! named first, soft-deleted references also block because
//! the foreign key would), and writes an audit entry with
//! a snapshot of the destroyed record in the same
//! transaction. Restoring one record never revives its
//! soft-deleted children; a record whose parent (campus,
//! subject, course, class, folder) is itself deleted is
//! refused with `TRASH_PARENT_DELETED` so the parent is
//! restored first, and a live record that reused the code
//! or name meanwhile refuses with `TRASH_RESTORE_CONFLICT`.
//!
//! Retention is an assumed 90 days: the list shows the
//! projected expiry date (`deletedAt + 90 days`) and flags
//! overdue records, but no destructive auto-purge job runs
//! in this slice and an overdue record can still be
//! restored or purged by hand until the owner configures
//! real retention. Cross-center records answer the same
//! `TRASH_ITEM_NOT_FOUND` as missing ones (ADR-0011), and
//! `PLATFORM_ADMIN` receives none of these permissions.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::teacher::handler::{caller_roles, has_role, permission_denied, require_center};

/// Roles that list and restore trash records (issue roles).
const RESTORE_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Permanent purge stays with the center owner role.
const PURGE_ROLES: [&str; 1] = ["SUPER_ADMIN"];
/// Assumed retention window in days. Display-only in this
/// slice: no auto-purge job destroys records at expiry.
const RETENTION_DAYS: i64 = 90;
/// Longest accepted free-text search, mirroring other lists.
const MAX_SEARCH_CHARS: usize = 200;
/// Longest accepted typed confirmation (a name or a UUID).
const MAX_CONFIRM_CHARS: usize = 500;

/// One supported trash domain. The SQL fragments are static
/// per domain (never built from client input); `t` is the
/// record alias every fragment is written against.
struct Domain {
    /// Public type token used in paths and the `type` filter.
    kind: &'static str,
    /// Backing table (also the audit entity).
    table: &'static str,
    /// SQL expression for the unique code, or `NULL::text`.
    code_expr: &'static str,
    /// SQL expression for the display name.
    name_expr: &'static str,
    /// Whether the table carries `deleted_by`.
    has_deleted_by: bool,
    /// `bank_shares.target_type` for this domain, when the
    /// polymorphic share table can reference it.
    share_target: Option<&'static str>,
    /// Boolean SQL (`$1` id, `$2` center) that is true when a
    /// live record already holds this record's code/name.
    conflict_sql: Option<&'static str>,
    /// Boolean SQL (`$1` id, `$2` center) that is true when
    /// every parent of this record is live.
    parent_live_sql: Option<&'static str>,
}

const DOMAINS: [Domain; 10] = [
    Domain {
        kind: "campus",
        table: "campuses",
        code_expr: "t.code",
        name_expr: "t.name",
        has_deleted_by: false,
        share_target: None,
        conflict_sql: Some(
            "EXISTS (SELECT 1 FROM campuses live \
             JOIN campuses target ON target.id = $1::uuid \
             WHERE live.center_id = $2::uuid \
               AND live.deleted_at IS NULL \
               AND live.id <> target.id AND live.code = target.code)",
        ),
        parent_live_sql: None,
    },
    Domain {
        kind: "room",
        table: "rooms",
        code_expr: "t.code",
        name_expr: "t.name",
        has_deleted_by: false,
        share_target: None,
        conflict_sql: Some(
            "EXISTS (SELECT 1 FROM rooms live \
             JOIN rooms target ON target.id = $1::uuid \
             WHERE live.center_id = $2::uuid \
               AND live.deleted_at IS NULL \
               AND live.id <> target.id \
               AND live.campus_id = target.campus_id \
               AND live.code = target.code)",
        ),
        parent_live_sql: Some(
            "EXISTS (SELECT 1 FROM rooms target \
             JOIN campuses parent ON parent.id = target.campus_id \
             WHERE target.id = $1::uuid \
               AND target.center_id = $2::uuid \
               AND parent.deleted_at IS NULL)",
        ),
    },
    Domain {
        kind: "subject",
        table: "subjects",
        code_expr: "t.code",
        name_expr: "t.name",
        has_deleted_by: false,
        share_target: None,
        conflict_sql: Some(
            "EXISTS (SELECT 1 FROM subjects live \
             JOIN subjects target ON target.id = $1::uuid \
             WHERE live.center_id = $2::uuid \
               AND live.deleted_at IS NULL \
               AND live.id <> target.id AND live.code = target.code)",
        ),
        parent_live_sql: None,
    },
    Domain {
        kind: "course",
        table: "courses",
        code_expr: "t.code",
        name_expr: "t.name",
        has_deleted_by: false,
        share_target: None,
        conflict_sql: Some(
            "EXISTS (SELECT 1 FROM courses live \
             JOIN courses target ON target.id = $1::uuid \
             WHERE live.center_id = $2::uuid \
               AND live.deleted_at IS NULL \
               AND live.id <> target.id AND live.code = target.code)",
        ),
        parent_live_sql: Some(
            "EXISTS (SELECT 1 FROM courses target \
             JOIN subjects parent ON parent.id = target.subject_id \
             WHERE target.id = $1::uuid \
               AND target.center_id = $2::uuid \
               AND parent.deleted_at IS NULL)",
        ),
    },
    Domain {
        kind: "class",
        table: "classes",
        code_expr: "t.code",
        name_expr: "t.name",
        has_deleted_by: false,
        share_target: None,
        conflict_sql: Some(
            "EXISTS (SELECT 1 FROM classes live \
             JOIN classes target ON target.id = $1::uuid \
             WHERE live.center_id = $2::uuid \
               AND live.deleted_at IS NULL \
               AND live.id <> target.id AND live.code = target.code)",
        ),
        parent_live_sql: Some(
            "EXISTS (SELECT 1 FROM classes target \
             JOIN courses course ON course.id = target.course_id \
             JOIN campuses campus ON campus.id = target.campus_id \
             WHERE target.id = $1::uuid \
               AND target.center_id = $2::uuid \
               AND course.deleted_at IS NULL \
               AND campus.deleted_at IS NULL)",
        ),
    },
    Domain {
        kind: "question",
        table: "question_bank_questions",
        code_expr: "NULL::text",
        name_expr: "left(t.content, 120)",
        has_deleted_by: true,
        share_target: Some("question"),
        conflict_sql: None,
        parent_live_sql: Some(
            "EXISTS (SELECT 1 FROM question_bank_questions target \
             JOIN subjects parent ON parent.id = target.subject_id \
             LEFT JOIN bank_folders folder \
               ON folder.id = target.folder_id \
             WHERE target.id = $1::uuid \
               AND target.center_id = $2::uuid \
               AND parent.deleted_at IS NULL \
               AND (target.folder_id IS NULL \
                    OR folder.deleted_at IS NULL))",
        ),
    },
    Domain {
        kind: "quiz",
        table: "quizzes",
        code_expr: "NULL::text",
        name_expr: "t.title",
        has_deleted_by: true,
        share_target: Some("quiz"),
        conflict_sql: None,
        parent_live_sql: Some(
            "EXISTS (SELECT 1 FROM quizzes target \
             JOIN classes class ON class.id = target.class_id \
             JOIN subjects parent ON parent.id = target.subject_id \
             LEFT JOIN bank_folders folder \
               ON folder.id = target.folder_id \
             WHERE target.id = $1::uuid \
               AND target.center_id = $2::uuid \
               AND class.deleted_at IS NULL \
               AND parent.deleted_at IS NULL \
               AND (target.folder_id IS NULL \
                    OR folder.deleted_at IS NULL))",
        ),
    },
    Domain {
        kind: "exam-matrix",
        table: "exam_matrix_templates",
        code_expr: "NULL::text",
        name_expr: "t.name",
        has_deleted_by: true,
        share_target: Some("matrix"),
        conflict_sql: None,
        parent_live_sql: Some(
            "EXISTS (SELECT 1 FROM exam_matrix_templates target \
             JOIN subjects parent ON parent.id = target.subject_id \
             LEFT JOIN courses course ON course.id = target.course_id \
             LEFT JOIN bank_folders folder \
               ON folder.id = target.folder_id \
             WHERE target.id = $1::uuid \
               AND target.center_id = $2::uuid \
               AND parent.deleted_at IS NULL \
               AND (target.course_id IS NULL \
                    OR course.deleted_at IS NULL) \
               AND (target.folder_id IS NULL \
                    OR folder.deleted_at IS NULL))",
        ),
    },
    Domain {
        kind: "bank-folder",
        table: "bank_folders",
        code_expr: "NULL::text",
        name_expr: "t.name",
        has_deleted_by: true,
        share_target: Some("folder"),
        conflict_sql: Some(
            "EXISTS (SELECT 1 FROM bank_folders live \
             JOIN bank_folders target ON target.id = $1::uuid \
             WHERE live.center_id = $2::uuid \
               AND live.deleted_at IS NULL \
               AND live.id <> target.id \
               AND live.kind = target.kind \
               AND COALESCE(live.parent_id::text, '') \
                   = COALESCE(target.parent_id::text, '') \
               AND lower(live.name) = lower(target.name))",
        ),
        parent_live_sql: Some(
            "EXISTS (SELECT 1 FROM bank_folders target \
             LEFT JOIN bank_folders parent \
               ON parent.id = target.parent_id \
             WHERE target.id = $1::uuid \
               AND target.center_id = $2::uuid \
               AND (target.parent_id IS NULL \
                    OR parent.deleted_at IS NULL))",
        ),
    },
    Domain {
        kind: "bank-tag",
        table: "bank_tags",
        code_expr: "NULL::text",
        name_expr: "t.name",
        has_deleted_by: true,
        share_target: None,
        conflict_sql: Some(
            "EXISTS (SELECT 1 FROM bank_tags live \
             JOIN bank_tags target ON target.id = $1::uuid \
             WHERE live.center_id = $2::uuid \
               AND live.deleted_at IS NULL \
               AND live.id <> target.id \
               AND lower(live.name) = lower(target.name))",
        ),
        parent_live_sql: None,
    },
];

/// Resolves a public type token to its domain; unknown
/// tokens answer the same not-found as a missing record so
/// probing reveals nothing about supported domains.
fn domain_for(kind: &str) -> Result<&'static Domain, ApiError> {
    DOMAINS
        .iter()
        .find(|domain| domain.kind == kind)
        .ok_or_else(trash_item_not_found)
}

fn trash_item_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "TRASH_ITEM_NOT_FOUND",
        "Soft-deleted record not found in the trash of this center.",
    )
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One soft-deleted record in the center trash.
/// `confirmationText` is what a permanent purge must type
/// back exactly: the code when the domain has one, else the
/// name/title, else (bank questions) the record id.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TrashItem {
    /// `campus`/`room`/`subject`/`course`/`class`/`question`/
    /// `quiz`/`exam-matrix`/`bank-folder`/`bank-tag`.
    #[serde(rename = "type")]
    pub item_type: String,
    pub id: String,
    /// Unique code of the domain, when it has one.
    pub code: Option<String>,
    pub name: String,
    pub deleted_at: String,
    /// Who deleted it, when the domain records `deleted_by`.
    pub deleted_by_name: Option<String>,
    /// Projected retention expiry (`deletedAt` + 90 days).
    /// Display-only: nothing auto-purges at this date yet.
    pub expires_at: String,
    /// True once the projected expiry has passed.
    pub is_expired: bool,
    pub retention_days: i64,
    pub confirmation_text: String,
}

/// Trash list filters. `type` narrows to one domain,
/// `q` searches code and name.
#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct TrashQuery {
    #[serde(rename = "type")]
    pub item_type: Option<String>,
    pub q: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// Permanent purge confirmation: the record code/name (or
/// id for bank questions) typed back exactly.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PurgeTrashRequest {
    pub confirm_code: String,
}

/// Outcome of a restore or a permanent purge.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TrashActionResult {
    #[serde(rename = "type")]
    pub item_type: String,
    pub id: String,
    pub code: Option<String>,
    pub name: String,
    /// `restored` or `purged`.
    pub action: String,
}

// ---------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------

/// Requires the given trash permission, a center scope and
/// one of the allowed matrix roles, so a custom permission
/// grant alone never widens who can restore or purge.
async fn require_trash(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<(Authorized, String), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_role(&roles, allowed_roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id))
}

/// The text a purge must type back for one record.
fn confirmation_text(code: Option<&str>, name: &str, id: &str, kind: &str) -> String {
    if let Some(code) = code {
        return code.to_string();
    }
    if kind == "question" {
        return id.to_string();
    }
    name.to_string()
}

/// Whether a typed confirmation matches exactly (after
/// trimming surrounding whitespace; case-sensitive, like
/// the codes themselves).
fn confirmation_matches(typed: &str, expected: &str) -> bool {
    typed.trim() == expected
}

/// One trash row as loaded for restore/purge, locked inside
/// the caller's transaction.
struct LoadedItem {
    code: Option<String>,
    name: String,
    deleted_at: String,
}

/// Loads one soft-deleted record of the center `FOR UPDATE`
/// so restore/purge serialize against concurrent edits. A
/// live, missing or other-center record answers
/// `TRASH_ITEM_NOT_FOUND`.
async fn load_deleted_item(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    domain: &Domain,
    center_id: &str,
    item_id: &str,
) -> Result<LoadedItem, ApiError> {
    if uuid::Uuid::parse_str(item_id).is_err() {
        return Err(trash_item_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {code} AS code, {name} AS name, \
             t.deleted_at::text AS deleted_at \
         FROM {table} t \
         WHERE t.id = $1::uuid AND t.center_id = $2::uuid \
           AND t.deleted_at IS NOT NULL \
         FOR UPDATE OF t",
        code = domain.code_expr,
        name = domain.name_expr,
        table = domain.table,
    )))
    .bind(item_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Err(trash_item_not_found());
    };
    Ok(LoadedItem {
        code: row.try_get("code")?,
        name: row.try_get("name")?,
        deleted_at: row.try_get("deleted_at")?,
    })
}

/// Runs one of the domain's static boolean guard queries.
async fn guard_holds(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    sql: &str,
    center_id: &str,
    item_id: &str,
) -> Result<bool, ApiError> {
    let holds: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
        .bind(item_id)
        .bind(center_id)
        .fetch_one(&mut **tx)
        .await?;
    Ok(holds)
}

/// Writes the trash audit entry with a snapshot of the
/// record, in the same transaction as the restore/purge.
async fn audit_trash(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    action: &str,
    domain: &Domain,
    item_id: &str,
    item: &LoadedItem,
) -> Result<(), ApiError> {
    let metadata = serde_json::json!({
        "type": domain.kind,
        "code": item.code,
        "name": item.name,
        "deletedAt": item.deleted_at,
        "retentionDays": RETENTION_DAYS,
    })
    .to_string();
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::jsonb)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(domain.table)
    .bind(item_id)
    .bind(&metadata)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// One table still referencing a record slated for purge.
struct ReferenceCount {
    table: String,
    live: i64,
    deleted: i64,
}

/// Counts every row that still references the record,
/// discovered from the foreign-key catalog so a referencing
/// table added by a later slice blocks purge automatically
/// instead of failing the delete. The polymorphic
/// `bank_shares` target is counted by hand. Live references
/// are reported separately from soft-deleted ones, but both
/// block: the foreign key does not distinguish them.
async fn reference_counts(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    domain: &Domain,
    item_id: &str,
) -> Result<Vec<ReferenceCount>, ApiError> {
    let fk_rows = sqlx::query(
        "SELECT c.relname AS table_name, a.attname AS column_name, \
             EXISTS (SELECT 1 FROM pg_attribute d \
                     WHERE d.attrelid = c.oid \
                       AND d.attname = 'deleted_at' \
                       AND NOT d.attisdropped) AS has_deleted_at \
         FROM pg_constraint con \
         JOIN pg_class c ON c.oid = con.conrelid \
         JOIN unnest(con.conkey, con.confkey) AS k(attnum, refattnum) \
           ON true \
         JOIN pg_attribute a \
           ON a.attrelid = c.oid AND a.attnum = k.attnum \
         JOIN pg_attribute ra \
           ON ra.attrelid = con.confrelid AND ra.attnum = k.refattnum \
         WHERE con.contype = 'f' \
           AND con.confrelid = $1::regclass \
           AND ra.attname = 'id'",
    )
    .bind(domain.table)
    .fetch_all(&mut **tx)
    .await?;
    let mut counts = Vec::new();
    for row in &fk_rows {
        let table: String = row.try_get("table_name")?;
        let column: String = row.try_get("column_name")?;
        let has_deleted_at: bool = row.try_get("has_deleted_at")?;
        // Identifiers come from the catalog, never the client;
        // quote them anyway so a future odd name stays safe.
        let quoted_table = format!("\"{}\"", table.replace('"', "\"\""));
        let quoted_column = format!("\"{}\"", column.replace('"', "\"\""));
        let live_expr = if has_deleted_at {
            "count(*) FILTER (WHERE deleted_at IS NULL)"
        } else {
            "count(*)"
        };
        let counts_row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT count(*) AS total, {live_expr} AS live \
             FROM {quoted_table} WHERE {quoted_column} = $1::uuid"
        )))
        .bind(item_id)
        .fetch_one(&mut **tx)
        .await?;
        let total: i64 = counts_row.try_get("total")?;
        if total > 0 {
            let live: i64 = counts_row.try_get("live")?;
            counts.push(ReferenceCount {
                table,
                live,
                deleted: total - live,
            });
        }
    }
    if let Some(share_target) = domain.share_target {
        let row = sqlx::query(
            "SELECT count(*) AS total, \
                 count(*) FILTER (WHERE deleted_at IS NULL) AS live \
             FROM bank_shares \
             WHERE target_type = $1 AND target_id = $2::uuid",
        )
        .bind(share_target)
        .bind(item_id)
        .fetch_one(&mut **tx)
        .await?;
        let total: i64 = row.try_get("total")?;
        if total > 0 {
            let live: i64 = row.try_get("live")?;
            counts.push(ReferenceCount {
                table: "bank_shares".to_string(),
                live,
                deleted: total - live,
            });
        }
    }
    counts.sort_by(|a, b| a.table.cmp(&b.table));
    Ok(counts)
}

/// Builds the `TRASH_PURGE_BLOCKED` error naming every
/// referencing table with its live/deleted counts in
/// `details.references`, so the client can tell the user
/// exactly what must go first.
fn purge_blocked(counts: &[ReferenceCount]) -> ApiError {
    let references: Vec<serde_json::Value> = counts
        .iter()
        .map(|count| {
            serde_json::json!({
                "table": count.table,
                "liveCount": count.live,
                "deletedCount": count.deleted,
            })
        })
        .collect();
    let mut error = ApiError::new(
        StatusCode::CONFLICT,
        "TRASH_PURGE_BLOCKED",
        "Other records still reference this record; remove or purge them first.",
    );
    error.details = Some(serde_json::json!({ "references": references }));
    error
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

#[utoipa::path(
    get,
    path = "/api/v1/trash",
    tag = "trash",
    description = "List soft-deleted records of the caller's center (campuses, rooms, subjects, courses, classes, bank questions, quizzes, exam matrices, bank folders, bank tags), newest deletion first, with the projected 90-day retention expiry. Optional type filter and code/name search. Requires permission trash:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(TrashQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of trash records", body = Envelope<Vec<TrashItem>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_trash(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TrashQuery>,
) -> Result<Json<Envelope<Vec<TrashItem>>>, ApiError> {
    let (_caller, center_id) =
        require_trash(&state, &headers, "trash:read", &RESTORE_ROLES).await?;
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if search
        .as_ref()
        .is_some_and(|value| value.chars().count() > MAX_SEARCH_CHARS)
    {
        return Err(ApiError::validation("q must be at most 200 characters."));
    }
    let selected: Vec<&Domain> = match query.item_type.as_deref().map(str::trim) {
        None | Some("") => DOMAINS.iter().collect(),
        Some(kind) => vec![domain_for(kind)?],
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    // One UNION ALL branch per selected domain; every
    // fragment is static, the center and search stay bound.
    let mut branches = Vec::with_capacity(selected.len());
    for domain in &selected {
        let deleted_by = if domain.has_deleted_by {
            "(SELECT u.full_name FROM users u WHERE u.id = t.deleted_by)"
        } else {
            "NULL::text"
        };
        branches.push(format!(
            "SELECT '{kind}' AS item_type, t.id::text AS id, \
                 {code} AS code, {name} AS name, \
                 t.deleted_at AS deleted_at, \
                 {deleted_by} AS deleted_by_name \
             FROM {table} t \
             WHERE t.center_id = $1::uuid AND t.deleted_at IS NOT NULL \
               AND ($2::text IS NULL \
                    OR {name} ILIKE '%' || $2 || '%' \
                    OR COALESCE({code}, '') ILIKE '%' || $2 || '%')",
            kind = domain.kind,
            code = domain.code_expr,
            name = domain.name_expr,
            table = domain.table,
        ));
    }
    let union = branches.join(" UNION ALL ");
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM ({union}) trash"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT item_type, id, code, name, \
             deleted_at::text AS deleted_at, deleted_by_name, \
             (deleted_at + make_interval(days => $5::int))::text \
                 AS expires_at, \
             deleted_at + make_interval(days => $5::int) < now() \
                 AS is_expired \
         FROM ({union}) trash \
         ORDER BY deleted_at DESC, item_type, id \
         LIMIT $3 OFFSET $4"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .bind(RETENTION_DAYS)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        let item_type: String = row.try_get("item_type")?;
        let id: String = row.try_get("id")?;
        let code: Option<String> = row.try_get("code")?;
        let name: String = row.try_get("name")?;
        items.push(TrashItem {
            confirmation_text: confirmation_text(code.as_deref(), &name, &id, &item_type),
            item_type,
            id,
            code,
            name,
            deleted_at: row.try_get("deleted_at")?,
            deleted_by_name: row.try_get("deleted_by_name")?,
            expires_at: row.try_get("expires_at")?,
            is_expired: row.try_get("is_expired")?,
            retention_days: RETENTION_DAYS,
        });
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

#[utoipa::path(
    post,
    path = "/api/v1/trash/{type}/{id}/restore",
    tag = "trash",
    description = "Restore one soft-deleted record of the caller's center. Only the record itself comes back, never its soft-deleted children. A live record that reused the code/name answers 409 TRASH_RESTORE_CONFLICT; a deleted parent (campus/subject/course/class/folder) answers 409 TRASH_PARENT_DELETED so it is restored first. Requires permission trash:restore (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("type" = String, Path, description = "campus/room/subject/course/class/question/quiz/exam-matrix/bank-folder/bank-tag"), ("id" = String, Path, description = "Record id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Restored record", body = Envelope<TrashActionResult>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn restore_trash_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((kind, item_id)): Path<(String, String)>,
) -> Result<Json<Envelope<TrashActionResult>>, ApiError> {
    let (caller, center_id) =
        require_trash(&state, &headers, "trash:restore", &RESTORE_ROLES).await?;
    let domain = domain_for(&kind)?;
    let mut tx = state.pool.begin().await?;
    let item = load_deleted_item(&mut tx, domain, &center_id, &item_id).await?;
    if let Some(parent_live_sql) = domain.parent_live_sql {
        if !guard_holds(&mut tx, parent_live_sql, &center_id, &item_id).await? {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "TRASH_PARENT_DELETED",
                "A parent record of this record is still deleted; restore it first.",
            ));
        }
    }
    if let Some(conflict_sql) = domain.conflict_sql {
        if guard_holds(&mut tx, conflict_sql, &center_id, &item_id).await? {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "TRASH_RESTORE_CONFLICT",
                "A live record already uses this code or name.",
            ));
        }
    }
    let clear_deleted_by = if domain.has_deleted_by {
        ", deleted_by = NULL"
    } else {
        ""
    };
    let updated = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE {table} SET deleted_at = NULL{clear_deleted_by}, \
             updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NOT NULL",
        table = domain.table,
    )))
    .bind(&item_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(trash_item_not_found());
    }
    audit_trash(
        &mut tx,
        &center_id,
        caller.user_id(),
        "trash.restored",
        domain,
        &item_id,
        &item,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(TrashActionResult {
        item_type: domain.kind.to_string(),
        id: item_id,
        code: item.code,
        name: item.name,
        action: "restored".to_string(),
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/trash/{type}/{id}/purge",
    tag = "trash",
    description = "Permanently delete one soft-deleted record of the caller's center. SUPER_ADMIN only; confirmCode must repeat the record code/name (the id for bank questions) exactly, else 422 TRASH_CONFIRMATION_MISMATCH. Any row still referencing the record blocks with 409 TRASH_PURGE_BLOCKED and details.references naming each table with live/deleted counts. The purge and its audit snapshot commit together. Requires permission trash:purge.",
    params(("type" = String, Path, description = "campus/room/subject/course/class/question/quiz/exam-matrix/bank-folder/bank-tag"), ("id" = String, Path, description = "Record id")),
    request_body = PurgeTrashRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Purged record", body = Envelope<TrashActionResult>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn purge_trash_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((kind, item_id)): Path<(String, String)>,
    Json(body): Json<PurgeTrashRequest>,
) -> Result<Json<Envelope<TrashActionResult>>, ApiError> {
    let (caller, center_id) = require_trash(&state, &headers, "trash:purge", &PURGE_ROLES).await?;
    let domain = domain_for(&kind)?;
    if body.confirm_code.chars().count() > MAX_CONFIRM_CHARS {
        return Err(ApiError::validation(
            "confirmCode must be at most 500 characters.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    let item = load_deleted_item(&mut tx, domain, &center_id, &item_id).await?;
    let expected = confirmation_text(item.code.as_deref(), &item.name, &item_id, domain.kind);
    if !confirmation_matches(&body.confirm_code, &expected) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "TRASH_CONFIRMATION_MISMATCH",
            "confirmCode does not match the record code or name.",
        ));
    }
    let counts = reference_counts(&mut tx, domain, &item_id).await?;
    if !counts.is_empty() {
        return Err(purge_blocked(&counts));
    }
    let deleted = sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM {table} \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NOT NULL",
        table = domain.table,
    )))
    .bind(&item_id)
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    if deleted.rows_affected() != 1 {
        return Err(trash_item_not_found());
    }
    audit_trash(
        &mut tx,
        &center_id,
        caller.user_id(),
        "trash.purged",
        domain,
        &item_id,
        &item,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(TrashActionResult {
        item_type: domain.kind.to_string(),
        id: item_id,
        code: item.code,
        name: item.name,
        action: "purged".to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domains_cover_the_supported_types_exactly_once() {
        let kinds: Vec<&str> = DOMAINS.iter().map(|domain| domain.kind).collect();
        assert_eq!(
            kinds,
            [
                "campus",
                "room",
                "subject",
                "course",
                "class",
                "question",
                "quiz",
                "exam-matrix",
                "bank-folder",
                "bank-tag",
            ],
            "supported trash domains in list order"
        );
        // History domains stay out of the trash on purpose.
        for history in ["enrollment", "attendance", "order", "contract"] {
            assert!(domain_for(history).is_err(), "{history} not supported");
        }
        assert!(domain_for("bogus").is_err(), "unknown type rejected");
    }

    #[test]
    fn purge_roles_are_super_admin_only() {
        assert_eq!(PURGE_ROLES, ["SUPER_ADMIN"]);
        assert!(has_role(&["ACADEMIC_MANAGER".to_string()], &RESTORE_ROLES));
        assert!(!has_role(&["ACADEMIC_MANAGER".to_string()], &PURGE_ROLES));
        assert!(!has_role(&["TEACHER".to_string()], &RESTORE_ROLES));
    }

    #[test]
    fn confirmation_text_prefers_code_then_name_then_id() {
        assert_eq!(
            confirmation_text(Some("CS1"), "Cơ sở 1", "id-1", "campus"),
            "CS1"
        );
        assert_eq!(
            confirmation_text(None, "Nhãn A", "id-2", "bank-tag"),
            "Nhãn A"
        );
        assert_eq!(
            confirmation_text(None, "Nội dung câu hỏi", "id-3", "question"),
            "id-3"
        );
    }

    #[test]
    fn confirmation_must_match_exactly() {
        assert!(confirmation_matches(" CS1 ", "CS1"));
        assert!(!confirmation_matches("cs1", "CS1"));
        assert!(!confirmation_matches("", "CS1"));
        assert!(!confirmation_matches("CS2", "CS1"));
    }

    #[test]
    fn purge_blocked_names_referencing_tables() {
        let error = purge_blocked(&[
            ReferenceCount {
                table: "rooms".to_string(),
                live: 2,
                deleted: 1,
            },
            ReferenceCount {
                table: "classes".to_string(),
                live: 0,
                deleted: 3,
            },
        ]);
        assert_eq!(error.code, "TRASH_PURGE_BLOCKED");
        assert_eq!(error.status, StatusCode::CONFLICT);
        let details = error.details.expect("references in details");
        assert_eq!(details["references"][0]["table"], "rooms");
        assert_eq!(details["references"][0]["liveCount"], 2);
        assert_eq!(details["references"][1]["deletedCount"], 3);
    }

    #[test]
    fn coded_domains_guard_live_code_conflicts() {
        for kind in ["campus", "room", "subject", "course", "class"] {
            let domain = domain_for(kind).expect("supported domain");
            assert!(
                domain.conflict_sql.is_some(),
                "{kind} checks live code reuse before restore"
            );
        }
        for kind in ["bank-folder", "bank-tag"] {
            let domain = domain_for(kind).expect("supported domain");
            assert!(
                domain.conflict_sql.is_some(),
                "{kind} checks live name reuse before restore"
            );
        }
    }
}
