//! HTTP handlers for user training, role guides and
//! in-app support (phase 9, feature 86, issue #52):
//! staff publish plain-text help articles for one
//! audience role (or everyone) through a
//! draft/published/archived lifecycle, and any center
//! account opens a support ticket for themselves, trades
//! messages with staff on its thread, and closes or
//! reopens it; staff assign tickets, move them through
//! `open`/`in_progress`/`waiting_requester`/`resolved`/`closed` and
//! keep internal notes the requester never sees.
//!
//! Boundary: in-app only. No email/Zalo/SMS notification
//! is sent, no attachment is stored, no SLA clock or
//! escalation runs, and articles are plain text (no
//! rich-text editor or media) in this slice.
//!
//! Assumptions pending the owner's word: the article and
//! ticket category lists, one audience role per article,
//! `CLASS_COORDINATOR` as front-line support next to
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER`, internal notes, the
//! status flow, and the automatic status moves on reply
//! (requester reply reopens a resolved ticket and moves
//! a waiting one back to in progress; a staff public
//! reply moves an open ticket to in progress).
//!
//! RBAC: `support:use` (published guides for the caller's
//! role, own tickets) goes to all eight center roles;
//! `support:manage` (write guides, every ticket of the
//! center, internal notes, summary) goes to
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and
//! `CLASS_COORDINATOR`. Every handler additionally
//! requires a matrix role plus a center scope, so a
//! custom role holding a permission alone and a
//! platform-level account reach nothing. A guide or
//! ticket outside the caller's scope answers
//! `HELP_ARTICLE_NOT_FOUND` / `SUPPORT_TICKET_NOT_FOUND`,
//! never leaking existence. Audit rows carry ids,
//! category and status only -- never titles, subjects or
//! message bodies.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Help article categories, in display order.
const ARTICLE_CATEGORIES: [&str; 6] = [
    "getting_started",
    "account",
    "classes",
    "learning",
    "payments",
    "other",
];
/// Support ticket categories, in display order.
const TICKET_CATEGORIES: [&str; 6] = [
    "account",
    "classes",
    "learning",
    "payments",
    "technical",
    "other",
];
/// Audience of one guide: everyone or one center role.
const AUDIENCE_ROLES: [&str; 9] = [
    "all",
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "EXAMINER",
    "STUDENT",
    "PARENT",
];
/// Guide lifecycle states.
const ARTICLE_STATUSES: [&str; 3] = ["draft", "published", "archived"];
/// Ticket lifecycle states.
const TICKET_STATUSES: [&str; 5] = [
    "open",
    "in_progress",
    "waiting_requester",
    "resolved",
    "closed",
];
/// Ticket priorities, lowest first.
const PRIORITIES: [&str; 4] = ["low", "normal", "high", "urgent"];
/// Roles that write guides and handle every ticket.
const MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that read guides and open their own tickets.
const USER_ROLES: [&str; 8] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "EXAMINER",
    "STUDENT",
    "PARENT",
];

/// Staff status moves; staying in place is allowed only
/// as an assignee change, handled by the caller.
fn staff_transition_allowed(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        (
            "open",
            "in_progress" | "waiting_requester" | "resolved" | "closed"
        ) | (
            "in_progress",
            "open" | "waiting_requester" | "resolved" | "closed"
        ) | ("waiting_requester", "in_progress" | "resolved" | "closed")
            | ("resolved", "open" | "closed")
            | ("closed", "open")
    )
}

/// The requester may only close their ticket or reopen
/// a resolved/closed one; staff drive the rest.
fn requester_transition_allowed(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        (
            "open" | "in_progress" | "waiting_requester" | "resolved",
            "closed"
        ) | ("resolved" | "closed", "open")
    )
}

/// Automatic status after a public reply, or `None` to
/// keep the current status. Internal notes never move a
/// ticket, and a closed ticket takes no reply at all.
enum ReplyKind {
    Requester,
    StaffPublic,
    InternalNote,
}

fn status_after_reply(status: &str, kind: &ReplyKind) -> Option<&'static str> {
    match (status, kind) {
        ("waiting_requester", ReplyKind::Requester) | ("open", ReplyKind::StaffPublic) => {
            Some("in_progress")
        }
        ("resolved", ReplyKind::Requester) => Some("open"),
        _ => None,
    }
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create or replace one help article.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SaveHelpArticleRequest {
    /// Stable kebab-case key, 3-80 characters, unique
    /// among live articles of the center.
    pub slug: String,
    /// Guide title, 1-200 characters.
    pub title: String,
    /// Plain-text guide body, 1-20000 characters.
    pub body: String,
    /// One of `getting_started`, `account`, `classes`,
    /// `learning`, `payments`, `other`.
    pub category: String,
    /// `all` or one center role code; defaults to `all`.
    pub audience_role: Option<String>,
    /// `draft`, `published` or `archived`; defaults to
    /// `draft` on create.
    pub status: Option<String>,
}

/// One help article.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct HelpArticle {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub body: String,
    pub category: String,
    pub audience_role: String,
    pub status: String,
    pub published_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListHelpArticlesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub category: Option<String>,
    pub audience_role: Option<String>,
    pub status: Option<String>,
}

/// Open one support ticket for the caller.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateSupportTicketRequest {
    /// One of `account`, `classes`, `learning`,
    /// `payments`, `technical`, `other`.
    pub category: String,
    /// `low`, `normal`, `high` or `urgent`; defaults to
    /// `normal`.
    pub priority: Option<String>,
    /// Short subject, 1-200 characters.
    pub subject: String,
    /// First message of the thread, 1-5000 characters.
    pub body: String,
}

/// Reply on one ticket thread.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateSupportTicketMessageRequest {
    /// Message text, 1-5000 characters.
    pub body: String,
    /// Staff-only note the requester never sees; only a
    /// support manager may set it. Defaults to false.
    pub internal_note: Option<bool>,
}

/// Move one ticket and/or change its assignee.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSupportTicketStatusRequest {
    /// Target status: `open`, `in_progress`,
    /// `waiting_requester`, `resolved` or `closed`.
    pub status: String,
    /// Staff account to assign (support managers only);
    /// must hold a manager role in this center.
    pub assignee_user_id: Option<String>,
    /// Clear the assignee instead of setting one.
    pub clear_assignee: Option<bool>,
}

/// One support ticket (thread messages only on detail).
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SupportTicket {
    pub id: String,
    pub requester_user_id: String,
    pub requester_name: String,
    pub assignee_user_id: Option<String>,
    pub assignee_name: Option<String>,
    pub category: String,
    pub priority: String,
    pub subject: String,
    pub status: String,
    pub message_count: i64,
    pub resolved_at: Option<String>,
    pub closed_at: Option<String>,
    pub last_message_at: String,
    pub created_at: String,
    pub updated_at: String,
}

/// One message on a ticket thread.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SupportTicketMessage {
    pub id: String,
    pub author_user_id: String,
    pub author_name: String,
    pub body: String,
    /// True only on staff internal notes, which are
    /// returned to support managers only.
    pub internal_note: bool,
    pub created_at: String,
}

/// One ticket with its visible thread, oldest first.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SupportTicketDetail {
    #[serde(flatten)]
    pub ticket: SupportTicket,
    pub messages: Vec<SupportTicketMessage>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListSupportTicketsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub category: Option<String>,
    pub priority: Option<String>,
    pub assignee_id: Option<String>,
}

/// Count of one status/priority/category bucket.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SupportCount {
    pub key: String,
    pub count: i64,
}

/// Center-wide support board counts for managers.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SupportSummary {
    /// Zero-filled ticket counts for all five statuses.
    pub by_status: Vec<SupportCount>,
    /// Zero-filled ticket counts for all four priorities.
    pub by_priority: Vec<SupportCount>,
    /// Zero-filled ticket counts for all six categories.
    pub by_category: Vec<SupportCount>,
    /// Tickets still being worked with no assignee.
    pub unassigned_active: i64,
    /// Zero-filled guide counts for draft/published/archived.
    pub articles_by_status: Vec<SupportCount>,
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

fn validate_uuid(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

/// Kebab-case slug: lowercase letters/digits joined by
/// single hyphens, 3-80 characters.
fn validate_slug(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    let valid = (3..=80).contains(&value.len())
        && !value.starts_with('-')
        && !value.ends_with('-')
        && !value.contains("--")
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if valid {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(
            "slug must be 3-80 characters of lowercase letters, digits and single hyphens.",
        ))
    }
}

struct ValidatedArticle {
    slug: String,
    title: String,
    body: String,
    category: String,
    audience_role: String,
    status: String,
}

fn validate_article(
    request: SaveHelpArticleRequest,
    default_status: &str,
) -> Result<ValidatedArticle, ApiError> {
    Ok(ValidatedArticle {
        slug: validate_slug(&request.slug)?,
        title: validate_required_text("title must be 1-200 characters.", &request.title, 200)?,
        body: validate_required_text("body must be 1-20000 characters.", &request.body, 20000)?,
        category: validate_choice(
            "category must be one of getting_started, account, classes, learning, payments, other.",
            Some(request.category),
            &ARTICLE_CATEGORIES,
            "other",
        )?,
        audience_role: validate_choice(
            "audienceRole must be all or one center role code.",
            request.audience_role,
            &AUDIENCE_ROLES,
            "all",
        )?,
        status: validate_choice(
            "status must be one of draft, published, archived.",
            request.status,
            &ARTICLE_STATUSES,
            default_status,
        )?,
    })
}

struct ValidatedTicket {
    category: String,
    priority: String,
    subject: String,
    body: String,
}

fn validate_ticket(request: CreateSupportTicketRequest) -> Result<ValidatedTicket, ApiError> {
    Ok(ValidatedTicket {
        category: validate_choice(
            "category must be one of account, classes, learning, payments, technical, other.",
            Some(request.category),
            &TICKET_CATEGORIES,
            "other",
        )?,
        priority: validate_choice(
            "priority must be one of low, normal, high, urgent.",
            request.priority,
            &PRIORITIES,
            "normal",
        )?,
        subject: validate_required_text(
            "subject must be 1-200 characters.",
            &request.subject,
            200,
        )?,
        body: validate_required_text("body must be 1-5000 characters.", &request.body, 5000)?,
    })
}

/// Builds the summary, zero-filling every bucket so the
/// board never has to guess a missing status.
fn summarize(
    by_status: &[(String, i64)],
    by_priority: &[(String, i64)],
    by_category: &[(String, i64)],
    unassigned_active: i64,
    articles_by_status: &[(String, i64)],
    generated_at: String,
) -> SupportSummary {
    let fill = |keys: &[&str], rows: &[(String, i64)]| {
        keys.iter()
            .map(|key| SupportCount {
                key: (*key).to_string(),
                count: rows
                    .iter()
                    .find(|(name, _)| name == key)
                    .map_or(0, |(_, count)| *count),
            })
            .collect()
    };
    SupportSummary {
        by_status: fill(&TICKET_STATUSES, by_status),
        by_priority: fill(&PRIORITIES, by_priority),
        by_category: fill(&TICKET_CATEGORIES, by_category),
        unassigned_active,
        articles_by_status: fill(&ARTICLE_STATUSES, articles_by_status),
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

fn article_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "HELP_ARTICLE_NOT_FOUND",
        "Help article not found.",
    )
}

fn ticket_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SUPPORT_TICKET_NOT_FOUND",
        "Support ticket not found.",
    )
}

fn slug_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "HELP_ARTICLE_SLUG_EXISTS",
        "A help article with this slug already exists in this center.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SUPPORT_TICKET_INVALID_TRANSITION",
        "This support ticket cannot move to that status.",
    )
}

/// Maps the live-slug unique-index race to the same 409
/// the pre-check returns.
fn map_article_write_error(error: sqlx::Error) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => slug_exists(),
        other => ApiError::from(other),
    }
}

struct Caller {
    authorized: Authorized,
    center_id: String,
    roles: Vec<String>,
    is_manager: bool,
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing. A
/// manager additionally holds `support:manage` with a
/// manager role, checked in the database so a manager
/// role stripped of the permission is a plain user.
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
    let has_manage = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS ( \
             SELECT 1 FROM user_roles ur \
             JOIN roles r ON r.id = ur.role_id \
             JOIN role_permissions rp ON rp.role_id = r.id \
             JOIN permissions p ON p.id = rp.permission_id \
             WHERE ur.user_id = $1::uuid \
               AND p.code = 'support:manage')",
    )
    .bind(authorized.user_id())
    .fetch_one(&state.pool)
    .await?;
    let is_manager = has_manage
        && roles
            .iter()
            .any(|role| MANAGER_ROLES.contains(&role.as_str()));
    Ok(Caller {
        authorized,
        center_id,
        roles,
        is_manager,
    })
}

/// Audit row inside the caller's transaction. Metadata
/// carries category/status only -- never titles,
/// subjects or message bodies.
async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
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
    .bind(actor_user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

const ARTICLE_SELECT: &str = "SELECT id::text AS id, slug, title, body, \
    category, audience_role, status, \
    published_at::text AS published_at, \
    created_at::text AS created_at, \
    updated_at::text AS updated_at \
    FROM help_articles";

fn article_from_row(row: &sqlx::postgres::PgRow) -> Result<HelpArticle, ApiError> {
    use sqlx::Row;
    Ok(HelpArticle {
        id: row.try_get("id")?,
        slug: row.try_get("slug")?,
        title: row.try_get("title")?,
        body: row.try_get("body")?,
        category: row.try_get("category")?,
        audience_role: row.try_get("audience_role")?,
        status: row.try_get("status")?,
        published_at: row.try_get("published_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_article(
    pool: &sqlx::PgPool,
    center_id: &str,
    article_id: &str,
) -> Result<HelpArticle, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{ARTICLE_SELECT} WHERE id = $1::uuid \
           AND center_id = $2::uuid AND deleted_at IS NULL"
    )))
    .bind(article_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => article_from_row(&row),
        None => Err(article_not_found()),
    }
}

const TICKET_SELECT: &str = "SELECT t.id::text AS id, \
    t.requester_user_id::text AS requester_user_id, \
    requester.full_name AS requester_name, \
    t.assignee_user_id::text AS assignee_user_id, \
    assignee.full_name AS assignee_name, \
    t.category, t.priority, t.subject, t.status, \
    (SELECT count(*) FROM support_ticket_messages m \
      WHERE m.ticket_id = t.id AND m.deleted_at IS NULL \
        AND (NOT m.is_internal_note OR $3)) AS message_count, \
    t.resolved_at::text AS resolved_at, \
    t.closed_at::text AS closed_at, \
    t.last_message_at::text AS last_message_at, \
    t.created_at::text AS created_at, \
    t.updated_at::text AS updated_at \
    FROM support_tickets t \
    JOIN users requester ON requester.id = t.requester_user_id \
    LEFT JOIN users assignee ON assignee.id = t.assignee_user_id";

fn ticket_from_row(row: &sqlx::postgres::PgRow) -> Result<SupportTicket, ApiError> {
    use sqlx::Row;
    Ok(SupportTicket {
        id: row.try_get("id")?,
        requester_user_id: row.try_get("requester_user_id")?,
        requester_name: row.try_get("requester_name")?,
        assignee_user_id: row.try_get("assignee_user_id")?,
        assignee_name: row.try_get("assignee_name")?,
        category: row.try_get("category")?,
        priority: row.try_get("priority")?,
        subject: row.try_get("subject")?,
        status: row.try_get("status")?,
        message_count: row.try_get("message_count")?,
        resolved_at: row.try_get("resolved_at")?,
        closed_at: row.try_get("closed_at")?,
        last_message_at: row.try_get("last_message_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// One ticket in the caller's scope: managers see every
/// ticket of the center, everyone else only their own.
/// `$3` of `TICKET_SELECT` is the internal-note visibility
/// flag, so counts never leak staff notes.
async fn fetch_ticket(
    pool: &sqlx::PgPool,
    caller: &Caller,
    ticket_id: &str,
) -> Result<SupportTicket, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{TICKET_SELECT} WHERE t.id = $1::uuid \
           AND t.center_id = $2::uuid AND t.deleted_at IS NULL \
           AND ($3 OR t.requester_user_id = $4::uuid)"
    )))
    .bind(ticket_id)
    .bind(&caller.center_id)
    .bind(caller.is_manager)
    .bind(caller.authorized.user_id())
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => ticket_from_row(&row),
        None => Err(ticket_not_found()),
    }
}

// ---------------------------------------------------------------------
// Help article endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/support/articles` — guides visible to
/// the caller.
#[utoipa::path(
    get,
    path = "/api/v1/support/articles",
    tag = "support",
    description = "List help articles (phase 9, feature 86), paginated (page/perPage, default 20, max 100), optionally filtered by category, audienceRole and status. A plain user only ever sees published articles whose audience is all or one of their roles, narrowed in the query; a support manager sees every article of the center including drafts and archived ones. Requires permission support:use.",
    params(ListHelpArticlesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of help articles with meta", body = Envelope<Vec<HelpArticle>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_help_articles(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListHelpArticlesQuery>,
) -> Result<Json<Envelope<Vec<HelpArticle>>>, ApiError> {
    let caller = authorize(&state, &headers, "support:use", &USER_ROLES).await?;
    let category = query
        .category
        .map(|value| {
            validate_choice(
                "category must be one of getting_started, account, classes, learning, payments, other.",
                Some(value),
                &ARTICLE_CATEGORIES,
                "other",
            )
        })
        .transpose()?;
    let audience_role = query
        .audience_role
        .map(|value| {
            validate_choice(
                "audienceRole must be all or one center role code.",
                Some(value),
                &AUDIENCE_ROLES,
                "all",
            )
        })
        .transpose()?;
    let status = query
        .status
        .map(|value| {
            validate_choice(
                "status must be one of draft, published, archived.",
                Some(value),
                &ARTICLE_STATUSES,
                "published",
            )
        })
        .transpose()?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    // Scope inside the query: managers center-wide,
    // everyone else published guides for their roles.
    let filters = "center_id = $1::uuid AND deleted_at IS NULL \
        AND ($2::text IS NULL OR category = $2) \
        AND ($3::text IS NULL OR audience_role = $3) \
        AND ($4::text IS NULL OR status = $4) \
        AND ($5 OR (status = 'published' \
             AND (audience_role = 'all' \
                  OR audience_role = ANY($6::text[]))))";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM help_articles WHERE {filters}"
    )))
    .bind(&caller.center_id)
    .bind(category.as_deref())
    .bind(audience_role.as_deref())
    .bind(status.as_deref())
    .bind(caller.is_manager)
    .bind(&caller.roles)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{ARTICLE_SELECT} WHERE {filters} \
         ORDER BY category, title LIMIT $7 OFFSET $8"
    )))
    .bind(&caller.center_id)
    .bind(category.as_deref())
    .bind(audience_role.as_deref())
    .bind(status.as_deref())
    .bind(caller.is_manager)
    .bind(&caller.roles)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.iter()
            .map(article_from_row)
            .collect::<Result<Vec<_>, _>>()?,
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/support/articles` — create one guide.
#[utoipa::path(
    post,
    path = "/api/v1/support/articles",
    tag = "support",
    description = "Create one help article (phase 9, feature 86): slug kebab-case 3-80 characters unique among live articles of the center (a clash answers 409 HELP_ARTICLE_SLUG_EXISTS), title 1-200, plain-text body 1-20000, category one of getting_started/account/classes/learning/payments/other, audienceRole all or one center role code (default all), status draft/published/archived (default draft; publishing stamps publishedAt). Requires permission support:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = SaveHelpArticleRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created help article", body = Envelope<HelpArticle>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_help_article(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SaveHelpArticleRequest>,
) -> Result<(StatusCode, Json<Envelope<HelpArticle>>), ApiError> {
    let caller = authorize(&state, &headers, "support:manage", &MANAGER_ROLES).await?;
    let article = validate_article(request, "draft")?;

    let mut tx = state.pool.begin().await?;
    let article_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO help_articles \
             (center_id, slug, title, body, category, \
              audience_role, status, published_at, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, \
              CASE WHEN $7 = 'published' THEN now() END, \
              $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&article.slug)
    .bind(&article.title)
    .bind(&article.body)
    .bind(&article.category)
    .bind(&article.audience_role)
    .bind(&article.status)
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(map_article_write_error)?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "support.article_created",
        "help_article",
        &article_id,
        serde_json::json!({
            "category": article.category,
            "audienceRole": article.audience_role,
            "status": article.status,
        }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_article(&state.pool, &caller.center_id, &article_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `PUT /api/v1/support/articles/{id}` — replace one guide.
#[utoipa::path(
    put,
    path = "/api/v1/support/articles/{id}",
    tag = "support",
    description = "Replace one help article (phase 9, feature 86) with the same fields as create; status defaults to the current status when omitted. Publishing stamps publishedAt, returning to draft clears it, archiving keeps the last publish time. A slug clash answers 409 HELP_ARTICLE_SLUG_EXISTS; a missing or other-center article answers HELP_ARTICLE_NOT_FOUND. Requires permission support:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    params(("id" = String, Path, description = "Help article id")),
    request_body = SaveHelpArticleRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The article after the update", body = Envelope<HelpArticle>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_help_article(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(article_id): Path<String>,
    Json(request): Json<SaveHelpArticleRequest>,
) -> Result<Json<Envelope<HelpArticle>>, ApiError> {
    let caller = authorize(&state, &headers, "support:manage", &MANAGER_ROLES).await?;
    let article_id = validate_uuid("id must be a help article id.", &article_id)
        .map_err(|_| article_not_found())?;
    let current_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM help_articles \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&article_id)
    .bind(&caller.center_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(article_not_found)?;
    let article = validate_article(request, &current_status)?;

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE help_articles \
         SET slug = $3, title = $4, body = $5, category = $6, \
             audience_role = $7, status = $8, \
             published_at = CASE \
                 WHEN $8 = 'published' \
                     THEN COALESCE(published_at, now()) \
                 WHEN $8 = 'draft' THEN NULL \
                 ELSE published_at END, \
             updated_at = now(), updated_by = $9::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&article_id)
    .bind(&caller.center_id)
    .bind(&article.slug)
    .bind(&article.title)
    .bind(&article.body)
    .bind(&article.category)
    .bind(&article.audience_role)
    .bind(&article.status)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await
    .map_err(map_article_write_error)?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "support.article_updated",
        "help_article",
        &article_id,
        serde_json::json!({
            "category": article.category,
            "audienceRole": article.audience_role,
            "status": article.status,
        }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_article(&state.pool, &caller.center_id, &article_id).await?;
    Ok(Envelope::ok(updated))
}

// ---------------------------------------------------------------------
// Support ticket endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/support/tickets` — open one ticket.
#[utoipa::path(
    post,
    path = "/api/v1/support/tickets",
    tag = "support",
    description = "Open one support ticket for the caller (phase 9, feature 86): category one of account/classes/learning/payments/technical/other, priority low/normal/high/urgent (default normal), subject 1-200 characters, body 1-5000 characters as the first thread message. The requester is always the caller; the ticket starts open and unassigned. In-app only: no email/Zalo/SMS is sent. Requires permission support:use.",
    request_body = CreateSupportTicketRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created support ticket with its first message", body = Envelope<SupportTicketDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_support_ticket(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateSupportTicketRequest>,
) -> Result<(StatusCode, Json<Envelope<SupportTicketDetail>>), ApiError> {
    let caller = authorize(&state, &headers, "support:use", &USER_ROLES).await?;
    let ticket = validate_ticket(request)?;

    let mut tx = state.pool.begin().await?;
    let ticket_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO support_tickets \
             (center_id, requester_user_id, category, \
              priority, subject, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $2::uuid, $2::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(&ticket.category)
    .bind(&ticket.priority)
    .bind(&ticket.subject)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO support_ticket_messages \
             (center_id, ticket_id, author_user_id, body, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $3::uuid, $3::uuid)",
    )
    .bind(&caller.center_id)
    .bind(&ticket_id)
    .bind(caller.authorized.user_id())
    .bind(&ticket.body)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "support.ticket_created",
        "support_ticket",
        &ticket_id,
        serde_json::json!({
            "category": ticket.category,
            "priority": ticket.priority,
        }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_ticket_detail(&state, &caller, &ticket_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/support/tickets` — tickets in scope.
#[utoipa::path(
    get,
    path = "/api/v1/support/tickets",
    tag = "support",
    description = "List support tickets (phase 9, feature 86), paginated (page/perPage, default 20, max 100), optionally filtered by status, category, priority and assigneeId; active tickets first, then highest priority, then newest activity. A support manager sees every ticket of the center; everyone else only their own, narrowed in the query. Message counts never include staff internal notes for a plain user. Requires permission support:use.",
    params(ListSupportTicketsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of support tickets with meta", body = Envelope<Vec<SupportTicket>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_support_tickets(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListSupportTicketsQuery>,
) -> Result<Json<Envelope<Vec<SupportTicket>>>, ApiError> {
    let caller = authorize(&state, &headers, "support:use", &USER_ROLES).await?;
    let status = query
        .status
        .map(|value| {
            validate_choice(
                "status must be one of open, in_progress, waiting_requester, resolved, closed.",
                Some(value),
                &TICKET_STATUSES,
                "open",
            )
        })
        .transpose()?;
    let category = query
        .category
        .map(|value| {
            validate_choice(
                "category must be one of account, classes, learning, payments, technical, other.",
                Some(value),
                &TICKET_CATEGORIES,
                "other",
            )
        })
        .transpose()?;
    let priority = query
        .priority
        .map(|value| {
            validate_choice(
                "priority must be one of low, normal, high, urgent.",
                Some(value),
                &PRIORITIES,
                "normal",
            )
        })
        .transpose()?;
    let assignee_id = query
        .assignee_id
        .as_deref()
        .map(|value| validate_uuid("assigneeId must be a staff account id.", value))
        .transpose()?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    // $3 is the manager flag TICKET_SELECT reads for
    // internal-note visibility; scope is in the query.
    let filters = "t.center_id = $1::uuid AND t.deleted_at IS NULL \
        AND ($3 OR t.requester_user_id = $2::uuid) \
        AND ($4::text IS NULL OR t.status = $4) \
        AND ($5::text IS NULL OR t.category = $5) \
        AND ($6::text IS NULL OR t.priority = $6) \
        AND ($7::uuid IS NULL OR t.assignee_user_id = $7::uuid)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM support_tickets t WHERE {filters}"
    )))
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(caller.is_manager)
    .bind(status.as_deref())
    .bind(category.as_deref())
    .bind(priority.as_deref())
    .bind(assignee_id.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{TICKET_SELECT} WHERE {filters} \
         ORDER BY CASE WHEN t.status IN ('resolved', 'closed') \
                       THEN 1 ELSE 0 END, \
                  CASE t.priority WHEN 'urgent' THEN 0 \
                       WHEN 'high' THEN 1 WHEN 'normal' THEN 2 \
                       ELSE 3 END, \
                  t.last_message_at DESC, t.created_at DESC \
         LIMIT $8 OFFSET $9"
    )))
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(caller.is_manager)
    .bind(status.as_deref())
    .bind(category.as_deref())
    .bind(priority.as_deref())
    .bind(assignee_id.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.iter()
            .map(ticket_from_row)
            .collect::<Result<Vec<_>, _>>()?,
        page_meta(page, per_page, total),
    ))
}

async fn fetch_ticket_detail(
    state: &AppState,
    caller: &Caller,
    ticket_id: &str,
) -> Result<SupportTicketDetail, ApiError> {
    let ticket = fetch_ticket(&state.pool, caller, ticket_id).await?;
    let rows = sqlx::query(
        "SELECT m.id::text AS id, \
            m.author_user_id::text AS author_user_id, \
            author.full_name AS author_name, m.body, \
            m.is_internal_note, \
            m.created_at::text AS created_at \
         FROM support_ticket_messages m \
         JOIN users author ON author.id = m.author_user_id \
         WHERE m.ticket_id = $1::uuid \
           AND m.center_id = $2::uuid \
           AND m.deleted_at IS NULL \
           AND (NOT m.is_internal_note OR $3) \
         ORDER BY m.created_at, m.id",
    )
    .bind(ticket_id)
    .bind(&caller.center_id)
    .bind(caller.is_manager)
    .fetch_all(&state.pool)
    .await?;
    let messages = rows
        .iter()
        .map(|row| {
            use sqlx::Row;
            Ok(SupportTicketMessage {
                id: row.try_get("id")?,
                author_user_id: row.try_get("author_user_id")?,
                author_name: row.try_get("author_name")?,
                body: row.try_get("body")?,
                internal_note: row.try_get("is_internal_note")?,
                created_at: row.try_get("created_at")?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(SupportTicketDetail { ticket, messages })
}

/// `GET /api/v1/support/tickets/{id}` — one ticket thread.
#[utoipa::path(
    get,
    path = "/api/v1/support/tickets/{id}",
    tag = "support",
    description = "One support ticket with its visible thread, oldest message first (phase 9, feature 86). A support manager sees every ticket of the center including internal notes; the requester sees only their own ticket and never internal notes. A missing, other-center or out-of-scope ticket answers SUPPORT_TICKET_NOT_FOUND. Requires permission support:use.",
    params(("id" = String, Path, description = "Support ticket id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The ticket with its thread", body = Envelope<SupportTicketDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_support_ticket(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(ticket_id): Path<String>,
) -> Result<Json<Envelope<SupportTicketDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "support:use", &USER_ROLES).await?;
    let ticket_id = validate_uuid("id must be a support ticket id.", &ticket_id)
        .map_err(|_| ticket_not_found())?;
    Ok(Envelope::ok(
        fetch_ticket_detail(&state, &caller, &ticket_id).await?,
    ))
}

/// `POST /api/v1/support/tickets/{id}/messages` — reply.
#[utoipa::path(
    post,
    path = "/api/v1/support/tickets/{id}/messages",
    tag = "support",
    description = "Reply on one support ticket thread (phase 9, feature 86): body 1-5000 characters. internalNote=true is a staff-only note only a support manager may add and the requester never sees. A closed ticket takes no reply (422 SUPPORT_TICKET_INVALID_TRANSITION; reopen it first). A requester reply moves waiting_requester back to in_progress and reopens a resolved ticket; a staff public reply moves an open ticket to in_progress. Requires permission support:use.",
    params(("id" = String, Path, description = "Support ticket id")),
    request_body = CreateSupportTicketMessageRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "The ticket with its thread after the reply", body = Envelope<SupportTicketDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_support_ticket_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(ticket_id): Path<String>,
    Json(request): Json<CreateSupportTicketMessageRequest>,
) -> Result<(StatusCode, Json<Envelope<SupportTicketDetail>>), ApiError> {
    let caller = authorize(&state, &headers, "support:use", &USER_ROLES).await?;
    let ticket_id = validate_uuid("id must be a support ticket id.", &ticket_id)
        .map_err(|_| ticket_not_found())?;
    let body = validate_required_text("body must be 1-5000 characters.", &request.body, 5000)?;
    let internal_note = request.internal_note.unwrap_or(false);
    if internal_note && !caller.is_manager {
        return Err(permission_denied());
    }

    let mut tx = state.pool.begin().await?;
    let current = sqlx::query_as::<_, (String, String)>(
        "SELECT status, requester_user_id::text FROM support_tickets \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
           AND ($3 OR requester_user_id = $4::uuid) FOR UPDATE",
    )
    .bind(&ticket_id)
    .bind(&caller.center_id)
    .bind(caller.is_manager)
    .bind(caller.authorized.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    let Some((status, requester_user_id)) = current else {
        return Err(ticket_not_found());
    };
    if status == "closed" {
        return Err(invalid_transition());
    }
    sqlx::query(
        "INSERT INTO support_ticket_messages \
             (center_id, ticket_id, author_user_id, body, \
              is_internal_note, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $3::uuid, $3::uuid)",
    )
    .bind(&caller.center_id)
    .bind(&ticket_id)
    .bind(caller.authorized.user_id())
    .bind(&body)
    .bind(internal_note)
    .execute(&mut *tx)
    .await?;
    let kind = if internal_note {
        ReplyKind::InternalNote
    } else if requester_user_id == caller.authorized.user_id() {
        ReplyKind::Requester
    } else {
        ReplyKind::StaffPublic
    };
    let next_status = status_after_reply(&status, &kind);
    sqlx::query(
        "UPDATE support_tickets \
         SET status = COALESCE($3, status), \
             resolved_at = CASE WHEN $3 = 'open' \
                                THEN NULL ELSE resolved_at END, \
             last_message_at = CASE WHEN $4 \
                                THEN last_message_at ELSE now() END, \
             updated_at = now(), updated_by = $5::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&ticket_id)
    .bind(&caller.center_id)
    .bind(next_status)
    .bind(internal_note)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "support.ticket_replied",
        "support_ticket",
        &ticket_id,
        serde_json::json!({
            "internalNote": internal_note,
            "status": next_status.unwrap_or(&status),
        }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_ticket_detail(&state, &caller, &ticket_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(updated)))
}

/// `PUT /api/v1/support/tickets/{id}/status` — move/assign.
#[utoipa::path(
    put,
    path = "/api/v1/support/tickets/{id}/status",
    tag = "support",
    description = "Move one support ticket and/or change its assignee (phase 9, feature 86). A support manager may make any staff move (open to in_progress/waiting_requester/resolved/closed, in_progress back to open or onward, waiting_requester to in_progress/resolved/closed, resolved to open/closed, closed to open) and assign an active manager-role account of the center or clear the assignee; staying in the same status is allowed only as an assignee change. The requester may only close their ticket or reopen a resolved/closed one, without touching the assignee. Anything else answers 422 SUPPORT_TICKET_INVALID_TRANSITION. Requires permission support:use.",
    params(("id" = String, Path, description = "Support ticket id")),
    request_body = UpdateSupportTicketStatusRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The ticket after the move", body = Envelope<SupportTicket>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_support_ticket_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(ticket_id): Path<String>,
    Json(request): Json<UpdateSupportTicketStatusRequest>,
) -> Result<Json<Envelope<SupportTicket>>, ApiError> {
    let caller = authorize(&state, &headers, "support:use", &USER_ROLES).await?;
    let ticket_id = validate_uuid("id must be a support ticket id.", &ticket_id)
        .map_err(|_| ticket_not_found())?;
    let target = validate_choice(
        "status must be one of open, in_progress, waiting_requester, resolved, closed.",
        Some(request.status),
        &TICKET_STATUSES,
        "open",
    )?;
    let assignee_id = request
        .assignee_user_id
        .as_deref()
        .map(|value| validate_uuid("assigneeUserId must be a staff account id.", value))
        .transpose()?;
    let clear_assignee = request.clear_assignee.unwrap_or(false);
    if assignee_id.is_some() && clear_assignee {
        return Err(ApiError::validation(
            "assigneeUserId and clearAssignee cannot both be set.",
        ));
    }
    if !caller.is_manager && (assignee_id.is_some() || clear_assignee) {
        return Err(permission_denied());
    }

    let mut tx = state.pool.begin().await?;
    let current = sqlx::query_as::<_, (String, String)>(
        "SELECT status, requester_user_id::text FROM support_tickets \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
           AND ($3 OR requester_user_id = $4::uuid) FOR UPDATE",
    )
    .bind(&ticket_id)
    .bind(&caller.center_id)
    .bind(caller.is_manager)
    .bind(caller.authorized.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    let Some((status, _requester_user_id)) = current else {
        return Err(ticket_not_found());
    };
    let assignee_change = assignee_id.is_some() || clear_assignee;
    let allowed = if caller.is_manager {
        staff_transition_allowed(&status, &target) || (status == target && assignee_change)
    } else {
        requester_transition_allowed(&status, &target)
    };
    if !allowed {
        return Err(invalid_transition());
    }
    if let Some(assignee_id) = assignee_id.as_deref() {
        let ok = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS ( \
                 SELECT 1 FROM users u \
                 JOIN user_roles ur ON ur.user_id = u.id \
                 JOIN roles r ON r.id = ur.role_id \
                 WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
                   AND u.status = 'active' \
                   AND r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', \
                                  'CLASS_COORDINATOR'))",
        )
        .bind(assignee_id)
        .bind(&caller.center_id)
        .fetch_one(&mut *tx)
        .await?;
        if !ok {
            return Err(ApiError::validation(
                "assigneeUserId must be an active support staff account of this center.",
            ));
        }
    }
    sqlx::query(
        "UPDATE support_tickets \
         SET status = $3, \
             assignee_user_id = CASE WHEN $5 THEN NULL \
                                     WHEN $4::uuid IS NOT NULL THEN $4::uuid \
                                     ELSE assignee_user_id END, \
             resolved_at = CASE WHEN $3 = 'resolved' THEN now() \
                                WHEN $3 = 'open' THEN NULL \
                                ELSE resolved_at END, \
             closed_at = CASE WHEN $3 = 'closed' THEN now() \
                              WHEN $3 = 'open' THEN NULL \
                              ELSE closed_at END, \
             updated_at = now(), updated_by = $6::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&ticket_id)
    .bind(&caller.center_id)
    .bind(&target)
    .bind(assignee_id.as_deref())
    .bind(clear_assignee)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "support.ticket_status_changed",
        "support_ticket",
        &ticket_id,
        serde_json::json!({ "from": status, "to": target }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_ticket(&state.pool, &caller, &ticket_id).await?;
    Ok(Envelope::ok(updated))
}

/// `GET /api/v1/support/summary` — manager board counts.
#[utoipa::path(
    get,
    path = "/api/v1/support/summary",
    tag = "support",
    description = "Center-wide support board counts (phase 9, feature 86): zero-filled ticket counts by status, priority and category, unassignedActive (tickets still being worked with no assignee) and zero-filled help-article counts by draft/published/archived. Requires permission support:manage (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The support summary", body = Envelope<SupportSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn support_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<SupportSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "support:manage", &MANAGER_ROLES).await?;

    let grouped = |column: &'static str| {
        let pool = state.pool.clone();
        let center_id = caller.center_id.clone();
        async move {
            sqlx::query_as::<_, (String, i64)>(sqlx::AssertSqlSafe(format!(
                "SELECT {column}, count(*) FROM support_tickets \
                 WHERE center_id = $1::uuid AND deleted_at IS NULL \
                 GROUP BY {column}"
            )))
            .bind(center_id)
            .fetch_all(&pool)
            .await
        }
    };
    let by_status = grouped("status").await?;
    let by_priority = grouped("priority").await?;
    let by_category = grouped("category").await?;
    let unassigned_active = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM support_tickets \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND assignee_user_id IS NULL \
           AND status IN ('open', 'in_progress', 'waiting_requester')",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    let articles_by_status = sqlx::query_as::<_, (String, i64)>(
        "SELECT status, count(*) FROM help_articles \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
         GROUP BY status",
    )
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?;
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(summarize(
        &by_status,
        &by_priority,
        &by_category,
        unassigned_active,
        &articles_by_status,
        generated_at,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn article_request() -> SaveHelpArticleRequest {
        SaveHelpArticleRequest {
            slug: "dang-nhap-lan-dau".to_string(),
            title: "Đăng nhập lần đầu".to_string(),
            body: "Mở trang đăng nhập và nhập email.".to_string(),
            category: "getting_started".to_string(),
            audience_role: None,
            status: None,
        }
    }

    #[test]
    fn article_validation_defaults_and_trims() {
        let mut request = article_request();
        request.title = "  Đăng nhập lần đầu  ".to_string();
        let validated = validate_article(request, "draft").expect("valid article");
        assert_eq!(validated.audience_role, "all");
        assert_eq!(validated.status, "draft");
        assert_eq!(validated.title, "Đăng nhập lần đầu");
    }

    #[test]
    fn article_validation_rejects_bad_slug_and_choices() {
        for slug in [
            "ab",
            "Dang-Nhap",
            "-dang-nhap",
            "dang--nhap",
            "dang nhap",
            "dang_nhap",
        ] {
            let mut request = article_request();
            request.slug = slug.to_string();
            assert!(validate_article(request, "draft").is_err(), "{slug}");
        }
        let mut bad_category = article_request();
        bad_category.category = "billing".to_string();
        assert!(validate_article(bad_category, "draft").is_err());
        let mut bad_audience = article_request();
        bad_audience.audience_role = Some("PLATFORM_ADMIN".to_string());
        assert!(validate_article(bad_audience, "draft").is_err());
        let mut blank_body = article_request();
        blank_body.body = "   ".to_string();
        assert!(validate_article(blank_body, "draft").is_err());
    }

    #[test]
    fn ticket_validation_defaults_priority() {
        let validated = validate_ticket(CreateSupportTicketRequest {
            category: "technical".to_string(),
            priority: None,
            subject: "Không mở được lớp".to_string(),
            body: "Trang lớp báo lỗi.".to_string(),
        })
        .expect("valid ticket");
        assert_eq!(validated.priority, "normal");
        let bad = validate_ticket(CreateSupportTicketRequest {
            category: "technical".to_string(),
            priority: Some("critical".to_string()),
            subject: "x".to_string(),
            body: "y".to_string(),
        });
        assert!(bad.is_err());
    }

    #[test]
    fn staff_and_requester_transitions_are_bounded() {
        assert!(staff_transition_allowed("open", "in_progress"));
        assert!(staff_transition_allowed("resolved", "closed"));
        assert!(staff_transition_allowed("closed", "open"));
        assert!(!staff_transition_allowed("closed", "resolved"));
        assert!(!staff_transition_allowed("resolved", "waiting_requester"));
        assert!(!staff_transition_allowed("open", "open"));
        assert!(requester_transition_allowed("waiting_requester", "closed"));
        assert!(requester_transition_allowed("closed", "open"));
        assert!(!requester_transition_allowed("open", "resolved"));
        assert!(!requester_transition_allowed("closed", "closed"));
    }

    #[test]
    fn reply_status_moves_follow_the_thread_rules() {
        assert_eq!(
            status_after_reply("waiting_requester", &ReplyKind::Requester),
            Some("in_progress")
        );
        assert_eq!(
            status_after_reply("resolved", &ReplyKind::Requester),
            Some("open")
        );
        assert_eq!(
            status_after_reply("open", &ReplyKind::StaffPublic),
            Some("in_progress")
        );
        // Internal notes and ordinary replies keep status.
        assert_eq!(status_after_reply("open", &ReplyKind::InternalNote), None);
        assert_eq!(
            status_after_reply("in_progress", &ReplyKind::Requester),
            None
        );
        assert_eq!(
            status_after_reply("waiting_requester", &ReplyKind::StaffPublic),
            None
        );
    }

    #[test]
    fn summary_zero_fills_every_bucket() {
        let summary = summarize(
            &[("open".to_string(), 3), ("closed".to_string(), 1)],
            &[("urgent".to_string(), 2)],
            &[("technical".to_string(), 4)],
            2,
            &[("published".to_string(), 5)],
            "2026-12-19T00:00:00Z".to_string(),
        );
        assert_eq!(summary.by_status.len(), 5);
        assert_eq!(summary.by_status[0].count, 3);
        assert_eq!(summary.by_status[1].count, 0);
        assert_eq!(summary.by_priority[3].key, "urgent");
        assert_eq!(summary.by_priority[3].count, 2);
        assert_eq!(summary.by_category.len(), 6);
        assert_eq!(summary.unassigned_active, 2);
        assert_eq!(summary.articles_by_status[0].count, 0);
        assert_eq!(summary.articles_by_status[1].count, 5);
    }
}
