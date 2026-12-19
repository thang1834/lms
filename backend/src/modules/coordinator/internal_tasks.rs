//! HTTP handlers for internal tasks & SLA (phase 5,
//! feature 54): staff work items of one center with an
//! assignee, a priority and an SLA deadline.
//!
//! Coordinators create and assign tasks; the assignee
//! moves their own task through
//! `open`/`in_progress`/`blocked`/`done`, and cancelling
//! is a manager decision. When no explicit due time is
//! given, the deadline derives from the priority
//! (urgent 4h, high 24h, normal 72h, low 168h — handler
//! constants, an assumption pending the owner's word,
//! because no per-center operations configuration table
//! exists yet). The summary counts open, overdue,
//! due-soon and late-finished work so SLA compliance is
//! a number, not an impression.
//!
//! Boundary: this slice stores and reports tasks only.
//! It sends no reminder or escalation through
//! Zalo/SMS/email/push (the phase-9 notification channel
//! owns delivery) and auto-creates nothing from the care
//! queue, incidents or churn radar, which keep their own
//! queues.
//!
//! RBAC: `internal-tasks:manage` (create/edit) goes to
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`; `internal-tasks:read` additionally
//! goes to `TEACHER` and `TA`, whom every handler scopes
//! to tasks assigned to or created by themselves (and
//! whose status updates are limited to their own tasks).
//! Every handler additionally requires a matrix role plus
//! a center scope, so a custom role holding the
//! permission alone and a platform-level account reach
//! nothing. Every query is scoped to the caller's
//! `center_id`; a task outside the scope answers
//! `INTERNAL_TASK_NOT_FOUND`, never leaking existence.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Task categories, in document order.
const CATEGORIES: [&str; 7] = [
    "operations",
    "academic",
    "admissions",
    "finance",
    "facility",
    "technical",
    "other",
];
/// Priorities, most urgent first.
const PRIORITIES: [&str; 4] = ["urgent", "high", "normal", "low"];
/// Lifecycle states.
const STATUSES: [&str; 5] = ["open", "in_progress", "blocked", "done", "cancelled"];
/// Roles that create, edit and cancel tasks center-wide.
const MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may read tasks (TEACHER/TA scoped to their own).
const READER_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
];
/// Work due within this many hours counts as due soon in
/// the summary. Assumption pending the owner's word.
const DUE_SOON_HOURS: i64 = 24;

/// SLA hours by priority when no explicit due time is
/// given. Assumption pending the owner's word.
fn sla_hours(priority: &str) -> i64 {
    match priority {
        "urgent" => 4,
        "high" => 24,
        "low" => 168,
        _ => 72,
    }
}

/// Whether a status move is allowed. `done` may reopen to
/// `in_progress` (the completion stamp clears);
/// `cancelled` is terminal; staying in place is allowed
/// so a note can be corrected.
fn transition_allowed(from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    matches!(
        (from, to),
        ("open", "in_progress" | "blocked" | "done" | "cancelled")
            | ("in_progress", "blocked" | "done" | "cancelled" | "open")
            | ("blocked", "in_progress" | "open" | "cancelled")
            | ("done", "in_progress")
    )
}

/// A task is overdue when it is still unfinished past its
/// SLA deadline; a finished task is late when it
/// completed after the deadline.
fn is_overdue(status: &str, seconds_until_due: i64) -> bool {
    !matches!(status, "done" | "cancelled") && seconds_until_due < 0
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create one internal task. `dueAt` is an optional
/// ISO-8601 timestamp with offset; without it the SLA
/// deadline derives from `priority`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateInternalTaskRequest {
    pub title: String,
    pub description: Option<String>,
    /// One of `operations`, `academic`, `admissions`,
    /// `finance`, `facility`, `technical`, `other`
    /// (default `operations`).
    pub category: Option<String>,
    /// One of `urgent`, `high`, `normal`, `low`
    /// (default `normal`).
    pub priority: Option<String>,
    /// Staff account of the same center.
    pub assignee_user_id: String,
    /// Optional explicit SLA deadline, ISO-8601 with offset.
    pub due_at: Option<String>,
}

/// Edit one internal task (full replacement of the
/// editable fields; status moves through the status
/// endpoint).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInternalTaskRequest {
    pub title: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub priority: Option<String>,
    pub assignee_user_id: String,
    /// Explicit SLA deadline, ISO-8601 with offset.
    pub due_at: String,
}

/// Move one internal task to a new status, with an
/// optional completion note (required shape only: a note
/// may be sent with any move and is stored).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInternalTaskStatusRequest {
    /// One of `open`, `in_progress`, `blocked`, `done`,
    /// `cancelled`.
    pub status: String,
    pub completion_note: Option<String>,
}

/// One internal task.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct InternalTask {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub category: String,
    pub priority: String,
    pub status: String,
    pub assignee_user_id: String,
    pub assignee_name: String,
    /// SLA deadline.
    pub due_at: String,
    /// True when unfinished past the deadline.
    pub overdue: bool,
    pub completed_at: Option<String>,
    pub completion_note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListInternalTasksQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub priority: Option<String>,
    pub category: Option<String>,
    /// Manager scope only; ignored narrowing for
    /// TEACHER/TA, who always see only their own tasks.
    pub assignee_user_id: Option<String>,
    /// `true` keeps only unfinished tasks past deadline.
    pub overdue_only: Option<bool>,
}

/// One status bucket of the SLA summary.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct InternalTaskStatusCount {
    pub status: String,
    pub count: i64,
}

/// SLA summary of the caller's visible tasks.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct InternalTaskSummary {
    pub total: i64,
    /// `open` + `in_progress` + `blocked`.
    pub unfinished: i64,
    /// Unfinished past the SLA deadline.
    pub overdue: i64,
    /// Unfinished due within 24 hours (not yet overdue).
    pub due_soon: i64,
    /// Finished after the SLA deadline.
    pub completed_late: i64,
    /// Finished on or before the deadline.
    pub completed_on_time: i64,
    pub by_status: Vec<InternalTaskStatusCount>,
    pub generated_at: String,
}

// ---------------------------------------------------------------------
// Validation (pure, unit-tested without a database)
// ---------------------------------------------------------------------

fn validate_choice(
    message: &'static str,
    raw: Option<String>,
    allowed: &[&str],
    default: &str,
) -> Result<String, ApiError> {
    let Some(value) = raw else {
        return Ok(default.to_string());
    };
    let value = value.trim();
    if allowed.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

fn validate_required_text(
    message: &'static str,
    raw: &str,
    max_chars: usize,
) -> Result<String, ApiError> {
    let value = raw.trim();
    if value.is_empty() || value.chars().count() > max_chars {
        return Err(ApiError::validation(message));
    }
    Ok(value.to_string())
}

fn validate_optional_text(
    message: &'static str,
    raw: Option<String>,
    max_chars: usize,
) -> Result<Option<String>, ApiError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let value = value.trim().to_string();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > max_chars {
        return Err(ApiError::validation(message));
    }
    Ok(Some(value))
}

/// ISO-8601 timestamp with an explicit offset
/// (`YYYY-MM-DDTHH:MM[:SS](Z|±HH:MM)`), shape-checked here
/// so a malformed value is a validation error, never a
/// database cast failure.
fn validate_due_at(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    let invalid =
        || ApiError::validation("dueAt must be an ISO-8601 timestamp with an explicit offset.");
    let bytes = value.as_bytes();
    // Shortest accepted form: 2026-12-19T08:00Z (17 chars).
    if bytes.len() < 17
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
    {
        return Err(invalid());
    }
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    if !digits(0..4) || !digits(5..7) || !digits(8..10) || !digits(11..13) || !digits(14..16) {
        return Err(invalid());
    }
    let month: u32 = value[5..7].parse().unwrap_or(0);
    let day: u32 = value[8..10].parse().unwrap_or(0);
    let hour: u32 = value[11..13].parse().unwrap_or(99);
    let minute: u32 = value[14..16].parse().unwrap_or(99);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return Err(invalid());
    }
    let rest = &value[16..];
    let offset_ok = |offset: &str| {
        offset == "Z"
            || (offset.len() == 6
                && (offset.starts_with('+') || offset.starts_with('-'))
                && offset.as_bytes()[3] == b':'
                && offset[1..3].bytes().all(|b| b.is_ascii_digit())
                && offset[4..6].bytes().all(|b| b.is_ascii_digit()))
    };
    let shape_ok = offset_ok(rest)
        || (rest.len() > 3
            && rest.starts_with(':')
            && rest[1..3].bytes().all(|b| b.is_ascii_digit())
            && offset_ok(&rest[3..]));
    if shape_ok {
        Ok(value.to_string())
    } else {
        Err(invalid())
    }
}

fn validate_uuid(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

struct ValidatedTask {
    title: String,
    description: Option<String>,
    category: String,
    priority: String,
    assignee_user_id: String,
    due_at: Option<String>,
}

fn validate_create(request: CreateInternalTaskRequest) -> Result<ValidatedTask, ApiError> {
    Ok(ValidatedTask {
        title: validate_required_text("title must be 1-200 characters.", &request.title, 200)?,
        description: validate_optional_text(
            "description must be at most 4000 characters.",
            request.description,
            4000,
        )?,
        category: validate_choice(
            "category must be one of operations, academic, admissions, finance, \
             facility, technical, other.",
            request.category,
            &CATEGORIES,
            "operations",
        )?,
        priority: validate_choice(
            "priority must be one of urgent, high, normal, low.",
            request.priority,
            &PRIORITIES,
            "normal",
        )?,
        assignee_user_id: validate_uuid(
            "assigneeUserId must be a user id.",
            &request.assignee_user_id,
        )?,
        due_at: request.due_at.as_deref().map(validate_due_at).transpose()?,
    })
}

fn validate_update(request: UpdateInternalTaskRequest) -> Result<ValidatedTask, ApiError> {
    Ok(ValidatedTask {
        title: validate_required_text("title must be 1-200 characters.", &request.title, 200)?,
        description: validate_optional_text(
            "description must be at most 4000 characters.",
            request.description,
            4000,
        )?,
        category: validate_choice(
            "category must be one of operations, academic, admissions, finance, \
             facility, technical, other.",
            request.category,
            &CATEGORIES,
            "operations",
        )?,
        priority: validate_choice(
            "priority must be one of urgent, high, normal, low.",
            request.priority,
            &PRIORITIES,
            "normal",
        )?,
        assignee_user_id: validate_uuid(
            "assigneeUserId must be a user id.",
            &request.assignee_user_id,
        )?,
        due_at: Some(validate_due_at(&request.due_at)?),
    })
}

/// Builds the summary from raw counts, zero-filling every
/// status bucket in lifecycle order.
fn summarize(
    by_status: &[(String, i64)],
    overdue: i64,
    due_soon: i64,
    completed_late: i64,
    completed_on_time: i64,
    generated_at: String,
) -> InternalTaskSummary {
    let buckets: Vec<InternalTaskStatusCount> = STATUSES
        .iter()
        .map(|status| InternalTaskStatusCount {
            status: status.to_string(),
            count: by_status
                .iter()
                .find(|(name, _)| name == status)
                .map_or(0, |(_, count)| *count),
        })
        .collect();
    InternalTaskSummary {
        total: buckets.iter().map(|bucket| bucket.count).sum(),
        unfinished: buckets
            .iter()
            .filter(|bucket| bucket.status != "done" && bucket.status != "cancelled")
            .map(|bucket| bucket.count)
            .sum(),
        overdue,
        due_soon,
        completed_late,
        completed_on_time,
        by_status: buckets,
        generated_at,
    }
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn task_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "INTERNAL_TASK_NOT_FOUND",
        "Internal task not found.",
    )
}

struct Caller {
    authorized: Authorized,
    center_id: String,
    is_manager: bool,
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<Caller, ApiError> {
    let authorized = rbac::require_permission(state, headers, permission).await?;
    let center_id = authorized
        .center_id()
        .map(str::to_string)
        .ok_or_else(permission_denied)?;
    let roles = sqlx::query_scalar::<_, String>(
        "SELECT r.code FROM user_roles ur \
         JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1::uuid",
    )
    .bind(authorized.user_id())
    .fetch_all(&state.pool)
    .await?;
    if !roles
        .iter()
        .any(|role| allowed_roles.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    let is_manager = roles
        .iter()
        .any(|role| MANAGER_ROLES.contains(&role.as_str()));
    Ok(Caller {
        authorized,
        center_id,
        is_manager,
    })
}

/// Audit row inside the caller's transaction, so a task
/// change and its audit entry commit or roll back together.
async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    action: &str,
    entity_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, $3, 'internal_task', $4)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(entity_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The assignee must be an active staff account of the
/// same center holding a reader role; anything else is a
/// validation error that leaks nothing about other
/// centers' accounts.
async fn require_assignee(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    assignee_user_id: &str,
) -> Result<(), ApiError> {
    let ok = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS ( \
             SELECT 1 FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id \
             WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
               AND u.status = 'active' \
               AND r.code = ANY($3))",
    )
    .bind(assignee_user_id)
    .bind(center_id)
    .bind(READER_ROLES.as_slice())
    .fetch_one(&mut **tx)
    .await?;
    if ok {
        Ok(())
    } else {
        Err(ApiError::validation(
            "assigneeUserId must be an active staff account of this center.",
        ))
    }
}

type TaskRow = (
    String,
    String,
    Option<String>,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    Option<String>,
    Option<String>,
    String,
    String,
);

const TASK_SELECT: &str = "SELECT t.id::text, t.title, t.description, \
    t.category, t.priority, t.status, t.assignee_user_id::text, \
    u.full_name, t.due_at::text, \
    floor(extract(epoch FROM (t.due_at - now())))::bigint, \
    t.completed_at::text, t.completion_note, \
    t.created_at::text, t.updated_at::text \
    FROM internal_tasks t JOIN users u ON u.id = t.assignee_user_id";

fn to_task(row: TaskRow) -> InternalTask {
    InternalTask {
        overdue: is_overdue(&row.5, row.9),
        id: row.0,
        title: row.1,
        description: row.2,
        category: row.3,
        priority: row.4,
        status: row.5,
        assignee_user_id: row.6,
        assignee_name: row.7,
        due_at: row.8,
        completed_at: row.10,
        completion_note: row.11,
        created_at: row.12,
        updated_at: row.13,
    }
}

async fn fetch_task(
    pool: &sqlx::PgPool,
    center_id: &str,
    task_id: &str,
) -> Result<InternalTask, ApiError> {
    let row = sqlx::query_as::<_, TaskRow>(sqlx::AssertSqlSafe(format!(
        "{TASK_SELECT} WHERE t.id = $1::uuid AND t.center_id = $2::uuid \
         AND t.deleted_at IS NULL"
    )))
    .bind(task_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.map(to_task).ok_or_else(task_not_found)
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/coordinator/internal-tasks` — creates and
/// assigns one internal task.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/internal-tasks",
    tag = "coordinator",
    description = "Create one internal staff task of the caller's center (feature 54): title 1-200 characters, optional description up to 4000, category operations/academic/admissions/finance/facility/technical/other (default operations), priority urgent/high/normal/low (default normal), assigneeUserId of an active staff account of the same center, optional dueAt ISO-8601 with offset; without dueAt the SLA deadline derives from the priority (urgent 4h, high 24h, normal 72h, low 168h). The task starts open. No reminder is sent in this slice. Requires permission internal-tasks:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = CreateInternalTaskRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created internal task", body = Envelope<InternalTask>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_internal_task(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateInternalTaskRequest>,
) -> Result<(StatusCode, Json<Envelope<InternalTask>>), ApiError> {
    let caller = authorize(&state, &headers, "internal-tasks:manage", &MANAGER_ROLES).await?;
    let task = validate_create(request)?;

    let mut tx = state.pool.begin().await?;
    require_assignee(&mut tx, &caller.center_id, &task.assignee_user_id).await?;
    let task_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO internal_tasks \
             (center_id, title, description, category, priority, \
              assignee_user_id, due_at, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6::uuid, \
              COALESCE($7::timestamptz, now() + make_interval(hours => $8)), \
              $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&task.title)
    .bind(task.description.as_deref())
    .bind(&task.category)
    .bind(&task.priority)
    .bind(&task.assignee_user_id)
    .bind(task.due_at.as_deref())
    .bind(i32::try_from(sla_hours(&task.priority)).unwrap_or(72))
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "coordinator.internal_task_created",
        &task_id,
    )
    .await?;
    tx.commit().await?;

    let created = fetch_task(&state.pool, &caller.center_id, &task_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/coordinator/internal-tasks` — visible
/// tasks, overdue first then nearest deadline.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/internal-tasks",
    tag = "coordinator",
    description = "List internal tasks of the caller's center only (feature 54), unfinished overdue first then nearest SLA deadline, paginated (page/perPage, default 20, max 100), optionally filtered by status, priority, category, assigneeUserId and overdueOnly. Managers see the whole center; TEACHER/TA only tasks assigned to or created by themselves. Requires permission internal-tasks:read.",
    params(ListInternalTasksQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of internal tasks with meta", body = Envelope<Vec<InternalTask>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_internal_tasks(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListInternalTasksQuery>,
) -> Result<Json<Envelope<Vec<InternalTask>>>, ApiError> {
    let caller = authorize(&state, &headers, "internal-tasks:read", &READER_ROLES).await?;
    let status = query
        .status
        .map(|value| {
            validate_choice(
                "status must be one of open, in_progress, blocked, done, cancelled.",
                Some(value),
                &STATUSES,
                "open",
            )
        })
        .transpose()?;
    let priority = query
        .priority
        .map(|value| {
            validate_choice(
                "priority must be one of urgent, high, normal, low.",
                Some(value),
                &PRIORITIES,
                "normal",
            )
        })
        .transpose()?;
    let category = query
        .category
        .map(|value| {
            validate_choice(
                "category must be one of operations, academic, admissions, finance, \
                 facility, technical, other.",
                Some(value),
                &CATEGORIES,
                "operations",
            )
        })
        .transpose()?;
    let assignee = query
        .assignee_user_id
        .as_deref()
        .map(|value| validate_uuid("assigneeUserId must be a user id.", value))
        .transpose()?;
    let overdue_only = query.overdue_only.unwrap_or(false);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    // Non-managers are pinned to their own tasks whatever
    // filter they send.
    let own_only = !caller.is_manager;

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM internal_tasks t \
         WHERE t.center_id = $1::uuid AND t.deleted_at IS NULL \
           AND ($2::text IS NULL OR t.status = $2) \
           AND ($3::text IS NULL OR t.priority = $3) \
           AND ($4::text IS NULL OR t.category = $4) \
           AND ($5::uuid IS NULL OR t.assignee_user_id = $5::uuid) \
           AND (NOT $6 OR (t.status NOT IN ('done', 'cancelled') \
                            AND t.due_at < now())) \
           AND (NOT $7 OR t.assignee_user_id = $8::uuid \
                       OR t.created_by = $8::uuid)",
    )
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(priority.as_deref())
    .bind(category.as_deref())
    .bind(assignee.as_deref())
    .bind(overdue_only)
    .bind(own_only)
    .bind(caller.authorized.user_id())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query_as::<_, TaskRow>(sqlx::AssertSqlSafe(format!(
        "{TASK_SELECT} WHERE t.center_id = $1::uuid AND t.deleted_at IS NULL \
           AND ($2::text IS NULL OR t.status = $2) \
           AND ($3::text IS NULL OR t.priority = $3) \
           AND ($4::text IS NULL OR t.category = $4) \
           AND ($5::uuid IS NULL OR t.assignee_user_id = $5::uuid) \
           AND (NOT $6 OR (t.status NOT IN ('done', 'cancelled') \
                            AND t.due_at < now())) \
           AND (NOT $7 OR t.assignee_user_id = $8::uuid \
                       OR t.created_by = $8::uuid) \
         ORDER BY (t.status NOT IN ('done', 'cancelled') \
                   AND t.due_at < now()) DESC, \
                  t.due_at ASC, t.created_at ASC \
         LIMIT $9 OFFSET $10"
    )))
    .bind(&caller.center_id)
    .bind(status.as_deref())
    .bind(priority.as_deref())
    .bind(category.as_deref())
    .bind(assignee.as_deref())
    .bind(overdue_only)
    .bind(own_only)
    .bind(caller.authorized.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.into_iter().map(to_task).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/coordinator/internal-tasks/summary` — SLA
/// counts over the caller's visible tasks.
#[utoipa::path(
    get,
    path = "/api/v1/coordinator/internal-tasks/summary",
    tag = "coordinator",
    description = "SLA summary of the caller's visible internal tasks (feature 54): total, unfinished (open/in_progress/blocked), overdue (unfinished past deadline), dueSoon (unfinished due within 24 hours, not yet overdue), completedLate and completedOnTime against the deadline, and zero-filled counts per status. Managers see the whole center; TEACHER/TA only their own tasks. Requires permission internal-tasks:read.",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Internal task SLA summary", body = Envelope<InternalTaskSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn internal_task_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<InternalTaskSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "internal-tasks:read", &READER_ROLES).await?;
    let own_only = !caller.is_manager;

    let by_status = sqlx::query_as::<_, (String, i64)>(
        "SELECT status, count(*) FROM internal_tasks \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND (NOT $2 OR assignee_user_id = $3::uuid \
                       OR created_by = $3::uuid) \
         GROUP BY status",
    )
    .bind(&caller.center_id)
    .bind(own_only)
    .bind(caller.authorized.user_id())
    .fetch_all(&state.pool)
    .await?;
    let (overdue, due_soon, completed_late, completed_on_time) =
        sqlx::query_as::<_, (i64, i64, i64, i64)>(
            "SELECT \
               count(*) FILTER (WHERE status NOT IN ('done', 'cancelled') \
                                   AND due_at < now()), \
               count(*) FILTER (WHERE status NOT IN ('done', 'cancelled') \
                                   AND due_at >= now() \
                                   AND due_at < now() \
                                       + make_interval(hours => $4)), \
               count(*) FILTER (WHERE status = 'done' \
                                   AND completed_at > due_at), \
               count(*) FILTER (WHERE status = 'done' \
                                   AND completed_at <= due_at) \
             FROM internal_tasks \
             WHERE center_id = $1::uuid AND deleted_at IS NULL \
               AND (NOT $2 OR assignee_user_id = $3::uuid \
                           OR created_by = $3::uuid)",
        )
        .bind(&caller.center_id)
        .bind(own_only)
        .bind(caller.authorized.user_id())
        .bind(i32::try_from(DUE_SOON_HOURS).unwrap_or(24))
        .fetch_one(&state.pool)
        .await?;
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(summarize(
        &by_status,
        overdue,
        due_soon,
        completed_late,
        completed_on_time,
        generated_at,
    )))
}

/// `PUT /api/v1/coordinator/internal-tasks/{id}` — edits
/// the editable fields of one task.
#[utoipa::path(
    put,
    path = "/api/v1/coordinator/internal-tasks/{id}",
    tag = "coordinator",
    description = "Edit one internal task of the caller's center (feature 54, full replacement of title, description, category, priority, assigneeUserId and the explicit dueAt deadline; status moves through the status endpoint). A missing or other-center task answers INTERNAL_TASK_NOT_FOUND; a done or cancelled task answers INVALID_STATE_TRANSITION. Requires permission internal-tasks:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "Internal task id")),
    request_body = UpdateInternalTaskRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The task after the edit", body = Envelope<InternalTask>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_internal_task(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Json(request): Json<UpdateInternalTaskRequest>,
) -> Result<Json<Envelope<InternalTask>>, ApiError> {
    let caller = authorize(&state, &headers, "internal-tasks:manage", &MANAGER_ROLES).await?;
    let task_id = validate_uuid("id must be a task id.", &task_id).map_err(|_| task_not_found())?;
    let task = validate_update(request)?;
    let due_at = task.due_at.clone().unwrap_or_default();

    let mut tx = state.pool.begin().await?;
    let current_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM internal_tasks \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&task_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(current_status) = current_status else {
        return Err(task_not_found());
    };
    if matches!(current_status.as_str(), "done" | "cancelled") {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "INVALID_STATE_TRANSITION",
            "A finished internal task cannot be edited.",
        ));
    }
    require_assignee(&mut tx, &caller.center_id, &task.assignee_user_id).await?;
    sqlx::query(
        "UPDATE internal_tasks SET title = $3, description = $4, \
             category = $5, priority = $6, \
             assignee_user_id = $7::uuid, due_at = $8::timestamptz, \
             updated_at = now(), updated_by = $9::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&task_id)
    .bind(&caller.center_id)
    .bind(&task.title)
    .bind(task.description.as_deref())
    .bind(&task.category)
    .bind(&task.priority)
    .bind(&task.assignee_user_id)
    .bind(&due_at)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "coordinator.internal_task_updated",
        &task_id,
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_task(&state.pool, &caller.center_id, &task_id).await?;
    Ok(Envelope::ok(updated))
}

/// `POST /api/v1/coordinator/internal-tasks/{id}/status` —
/// moves one task through its lifecycle.
#[utoipa::path(
    post,
    path = "/api/v1/coordinator/internal-tasks/{id}/status",
    tag = "coordinator",
    description = "Move one internal task to a new status (feature 54): open to in_progress/blocked/done/cancelled, in_progress to blocked/done/cancelled/open, blocked to in_progress/open/cancelled, done reopening to in_progress clears the completion stamp, cancelled is terminal, staying in place only corrects the note; anything else answers INVALID_STATE_TRANSITION. Completing stamps completedAt/completedBy; an optional completionNote up to 2000 characters is stored. Managers move any task of the center; TEACHER/TA only tasks assigned to themselves, and cancelling is a manager decision. A missing, other-center or out-of-scope task answers INTERNAL_TASK_NOT_FOUND. Requires permission internal-tasks:read.",
    params(("id" = String, Path, description = "Internal task id")),
    request_body = UpdateInternalTaskStatusRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The task after the status move", body = Envelope<InternalTask>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_internal_task_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Json(request): Json<UpdateInternalTaskStatusRequest>,
) -> Result<Json<Envelope<InternalTask>>, ApiError> {
    let caller = authorize(&state, &headers, "internal-tasks:read", &READER_ROLES).await?;
    let task_id = validate_uuid("id must be a task id.", &task_id).map_err(|_| task_not_found())?;
    let next_status = validate_choice(
        "status must be one of open, in_progress, blocked, done, cancelled.",
        Some(request.status),
        &STATUSES,
        "open",
    )?;
    let completion_note = validate_optional_text(
        "completionNote must be at most 2000 characters.",
        request.completion_note,
        2000,
    )?;
    if next_status == "cancelled" && !caller.is_manager {
        return Err(permission_denied());
    }

    let mut tx = state.pool.begin().await?;
    let current = sqlx::query_as::<_, (String, String)>(
        "SELECT status, assignee_user_id::text FROM internal_tasks \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&task_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((current_status, assignee_user_id)) = current else {
        return Err(task_not_found());
    };
    if !caller.is_manager && assignee_user_id != caller.authorized.user_id() {
        return Err(task_not_found());
    }
    if !transition_allowed(&current_status, &next_status) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "INVALID_STATE_TRANSITION",
            "This internal task status move is not allowed.",
        ));
    }
    sqlx::query(
        "UPDATE internal_tasks SET status = $3, \
             completed_at = CASE WHEN $3 = 'done' \
                 THEN COALESCE(completed_at, now()) ELSE NULL END, \
             completed_by = CASE WHEN $3 = 'done' \
                 THEN COALESCE(completed_by, $5::uuid) ELSE NULL END, \
             completion_note = COALESCE($4, completion_note), \
             updated_at = now(), updated_by = $5::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&task_id)
    .bind(&caller.center_id)
    .bind(&next_status)
    .bind(completion_note.as_deref())
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "coordinator.internal_task_status_changed",
        &task_id,
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_task(&state.pool, &caller.center_id, &task_id).await?;
    Ok(Envelope::ok(updated))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_request() -> CreateInternalTaskRequest {
        CreateInternalTaskRequest {
            title: "Kiểm tra phòng lab".to_string(),
            description: None,
            category: None,
            priority: None,
            assignee_user_id: "11111111-1111-1111-1111-111111111111".to_string(),
            due_at: None,
        }
    }

    #[test]
    fn sla_hours_follow_priority() {
        assert_eq!(sla_hours("urgent"), 4);
        assert_eq!(sla_hours("high"), 24);
        assert_eq!(sla_hours("normal"), 72);
        assert_eq!(sla_hours("low"), 168);
    }

    #[test]
    fn create_validation_defaults_and_rejects_bad_input() {
        let validated = validate_create(create_request()).expect("valid task");
        assert_eq!(validated.category, "operations");
        assert_eq!(validated.priority, "normal");
        assert_eq!(validated.due_at, None);

        let mut blank_title = create_request();
        blank_title.title = "   ".to_string();
        assert!(validate_create(blank_title).is_err());

        let mut bad_priority = create_request();
        bad_priority.priority = Some("critical".to_string());
        assert!(validate_create(bad_priority).is_err());

        let mut bad_assignee = create_request();
        bad_assignee.assignee_user_id = "not-a-uuid".to_string();
        assert!(validate_create(bad_assignee).is_err());
    }

    #[test]
    fn due_at_requires_iso8601_with_offset() {
        for valid in [
            "2026-12-20T08:00+07:00",
            "2026-12-20T08:00:30Z",
            "2026-12-20T08:00Z",
            "2026-12-20T08:00:30-05:00",
        ] {
            assert!(validate_due_at(valid).is_ok(), "{valid}");
        }
        for invalid in [
            "2026-12-20 08:00",
            "2026-12-20T08:00",
            "2026-13-20T08:00Z",
            "2026-12-20T25:00Z",
            "20/12/2026",
            "",
        ] {
            assert!(validate_due_at(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn transitions_follow_the_lifecycle() {
        assert!(transition_allowed("open", "in_progress"));
        assert!(transition_allowed("open", "done"));
        assert!(transition_allowed("in_progress", "blocked"));
        assert!(transition_allowed("blocked", "in_progress"));
        assert!(transition_allowed("done", "in_progress"));
        assert!(transition_allowed("open", "open"));
        assert!(!transition_allowed("blocked", "done"));
        assert!(!transition_allowed("done", "cancelled"));
        assert!(!transition_allowed("cancelled", "open"));
        assert!(!transition_allowed("cancelled", "in_progress"));
    }

    #[test]
    fn overdue_stops_at_done_and_cancelled() {
        assert!(is_overdue("open", -1));
        assert!(is_overdue("blocked", -3_600));
        assert!(!is_overdue("open", 0));
        assert!(!is_overdue("done", -3_600));
        assert!(!is_overdue("cancelled", -3_600));
    }

    #[test]
    fn summary_zero_fills_statuses_and_totals() {
        let by_status = vec![("open".to_string(), 3), ("done".to_string(), 2)];
        let summary = summarize(&by_status, 1, 1, 1, 1, "now".to_string());
        assert_eq!(summary.total, 5);
        assert_eq!(summary.unfinished, 3);
        assert_eq!(summary.by_status.len(), STATUSES.len());
        assert_eq!(summary.by_status[2].status, "blocked");
        assert_eq!(summary.by_status[2].count, 0);
    }
}
