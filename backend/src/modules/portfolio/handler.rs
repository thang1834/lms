//! HTTP handlers for the digital competency
//! portfolio (phase 7, feature 71): learners keep
//! and publish their own entries, teachers endorse
//! published entries, staff read the center
//! portfolio. The service layer owns validation,
//! the lifecycle and scoping; these handlers
//! authenticate, check the permission plus a matrix
//! role and center scope, and map DTOs.
//!
//! RBAC: `portfolio:read` for `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER`, `CLASS_COORDINATOR`,
//! `TEACHER` (published only) and `STUDENT` (own
//! entries plus published entries of the center);
//! `portfolio:manage` for `STUDENT` (own entries);
//! `portfolio:endorse` for `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER` and `TEACHER`. Audit rows
//! carry category/status/level only -- never
//! titles, descriptions, evidence links or notes.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::portfolio::repository::{EndorsementRow, EntryRow, SummaryRow};
use crate::modules::portfolio::service::{self, Caller, EntryInput, EntryListQuery};

/// Roles that may read or manage the portfolio; the
/// service narrows the read scope per role.
const READER_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "STUDENT",
];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create or replace one portfolio entry.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertEntryRequest {
    /// Optional course of the same center.
    pub course_id: Option<String>,
    /// `skill`, `project`, `achievement`, `language`
    /// or `other`.
    pub category: Option<String>,
    pub title: String,
    pub description: Option<String>,
    /// `beginner`, `intermediate`, `advanced` or
    /// `expert`.
    pub proficiency_level: Option<String>,
    /// Learner-supplied evidence link, https only.
    pub evidence_url: Option<String>,
    /// `YYYY-MM-DD` the work happened.
    pub occurred_on: Option<String>,
}

/// One portfolio entry with its linked names.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PortfolioEntry {
    pub id: String,
    pub student_id: String,
    pub student_name: Option<String>,
    pub course_id: Option<String>,
    pub course_name: Option<String>,
    pub category: String,
    pub title: String,
    pub description: Option<String>,
    pub proficiency_level: Option<String>,
    pub evidence_url: Option<String>,
    pub occurred_on: Option<String>,
    /// `draft`, `published` or `archived`.
    pub status: String,
    pub published_at: Option<String>,
    pub archived_at: Option<String>,
    pub endorsement_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

impl From<EntryRow> for PortfolioEntry {
    fn from(row: EntryRow) -> Self {
        Self {
            id: row.id,
            student_id: row.student_id,
            student_name: row.student_name,
            course_id: row.course_id,
            course_name: row.course_name,
            category: row.category,
            title: row.title,
            description: row.description,
            proficiency_level: row.proficiency_level,
            evidence_url: row.evidence_url,
            occurred_on: row.occurred_on,
            status: row.status,
            published_at: row.published_at,
            archived_at: row.archived_at,
            endorsement_count: row.endorsement_count,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListEntriesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub category: Option<String>,
    /// One learner of the center.
    pub student_id: Option<String>,
    /// `true` narrows a student read to own entries.
    pub mine: Option<bool>,
    /// Matches title, description or learner name.
    pub search: Option<String>,
}

/// Endorse one published entry.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateEndorsementRequest {
    pub note: Option<String>,
}

/// One endorsement with its endorser.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PortfolioEndorsement {
    pub id: String,
    pub entry_id: String,
    pub endorser_id: String,
    pub endorser_name: Option<String>,
    pub note: Option<String>,
    pub created_at: String,
}

impl From<EndorsementRow> for PortfolioEndorsement {
    fn from(row: EndorsementRow) -> Self {
        Self {
            id: row.id,
            entry_id: row.entry_id,
            endorser_id: row.endorser_id,
            endorser_name: row.endorser_name,
            note: row.note,
            created_at: row.created_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListEndorsementsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// Portfolio counts over the caller's read scope.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PortfolioSummary {
    pub entries_total: i64,
    pub entries_draft: i64,
    pub entries_published: i64,
    pub entries_archived: i64,
    pub endorsements_total: i64,
    pub students_with_published: i64,
    /// Published entries by category, in scope.
    pub skill_count: i64,
    pub project_count: i64,
    pub achievement_count: i64,
    pub language_count: i64,
    pub other_count: i64,
}

impl From<SummaryRow> for PortfolioSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            entries_total: row.entries_total,
            entries_draft: row.entries_draft,
            entries_published: row.entries_published,
            entries_archived: row.entries_archived,
            endorsements_total: row.endorsements_total,
            students_with_published: row.students_with_published,
            skill_count: row.skill_count,
            project_count: row.project_count,
            achievement_count: row.achievement_count,
            language_count: row.language_count,
            other_count: row.other_count,
        }
    }
}

// ---------------------------------------------------------------------
// Authorization
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

/// Permission plus matrix role plus center scope:
/// the permission alone (custom role) reaches
/// nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<Caller, ApiError> {
    let authorized: Authorized = rbac::require_permission(state, headers, permission).await?;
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
        .any(|role| READER_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        user_id: authorized.user_id().to_string(),
        center_id,
        roles,
    })
}

fn entry_input(request: UpsertEntryRequest) -> EntryInput {
    EntryInput {
        course_id: request.course_id,
        category: request.category,
        title: request.title,
        description: request.description,
        proficiency_level: request.proficiency_level,
        evidence_url: request.evidence_url,
        occurred_on: request.occurred_on,
    }
}

// ---------------------------------------------------------------------
// Entry handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/portfolio/entries` — portfolio list.
#[utoipa::path(
    get,
    path = "/api/v1/portfolio/entries",
    tag = "portfolio",
    description = "List digital portfolio entries of the caller's center (feature 71), published first, optionally filtered by status, category and learner and searched by title, description or learner name. Staff oversight reads every entry, a teacher published entries only, a student own entries plus published entries of the center (mine=true narrows to own). Requires permission portfolio:read.",
    params(ListEntriesQuery),
    responses((status = 200, description = "Portfolio entry page", body = Envelope<Vec<PortfolioEntry>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_entries(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListEntriesQuery>,
) -> Result<Json<Envelope<Vec<PortfolioEntry>>>, ApiError> {
    let caller = authorize(&state, &headers, "portfolio:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (entries, total) = service::list_entries(
        &state.pool,
        &caller,
        EntryListQuery {
            status: query.status.as_deref(),
            category: query.category.as_deref(),
            student_id: query.student_id.as_deref(),
            mine: query.mine.unwrap_or(false),
            search: query.search.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        entries.into_iter().map(PortfolioEntry::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/portfolio/entries` — draft one entry.
#[utoipa::path(
    post,
    path = "/api/v1/portfolio/entries",
    tag = "portfolio",
    description = "Create a draft portfolio entry for the calling student, optionally linked to a course of the center with an https evidence link. Requires permission portfolio:manage.",
    request_body = UpsertEntryRequest,
    responses((status = 201, description = "Created portfolio entry", body = Envelope<PortfolioEntry>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UpsertEntryRequest>,
) -> Result<(StatusCode, Json<Envelope<PortfolioEntry>>), ApiError> {
    let caller = authorize(&state, &headers, "portfolio:manage").await?;
    let entry = service::create_entry(&state.pool, &caller, entry_input(request)).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(PortfolioEntry::from(entry)),
    ))
}

/// `GET /api/v1/portfolio/entries/{id}` — one entry.
#[utoipa::path(
    get,
    path = "/api/v1/portfolio/entries/{id}",
    tag = "portfolio",
    description = "Get one portfolio entry in the caller's read scope; another center's entry, or a draft read by a teacher or peer student, answers PORTFOLIO_ENTRY_NOT_FOUND. Requires permission portfolio:read.",
    params(("id" = String, Path, description = "Portfolio entry id")),
    responses((status = 200, description = "Portfolio entry", body = Envelope<PortfolioEntry>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(entry_id): Path<String>,
) -> Result<Json<Envelope<PortfolioEntry>>, ApiError> {
    let caller = authorize(&state, &headers, "portfolio:read").await?;
    let entry = service::get_entry(&state.pool, &caller, &entry_id).await?;
    Ok(Envelope::ok(PortfolioEntry::from(entry)))
}

/// `PUT /api/v1/portfolio/entries/{id}` — edit own.
#[utoipa::path(
    put,
    path = "/api/v1/portfolio/entries/{id}",
    tag = "portfolio",
    description = "Replace the fields of the calling student's draft or published portfolio entry; an archived entry answers 422 PORTFOLIO_ENTRY_LOCKED and another learner's entry PORTFOLIO_ENTRY_NOT_FOUND. Requires permission portfolio:manage.",
    params(("id" = String, Path, description = "Portfolio entry id")),
    request_body = UpsertEntryRequest,
    responses((status = 200, description = "Updated portfolio entry", body = Envelope<PortfolioEntry>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(entry_id): Path<String>,
    Json(request): Json<UpsertEntryRequest>,
) -> Result<Json<Envelope<PortfolioEntry>>, ApiError> {
    let caller = authorize(&state, &headers, "portfolio:manage").await?;
    let entry =
        service::update_entry(&state.pool, &caller, &entry_id, entry_input(request)).await?;
    Ok(Envelope::ok(PortfolioEntry::from(entry)))
}

/// `DELETE /api/v1/portfolio/entries/{id}` — remove.
#[utoipa::path(
    delete,
    path = "/api/v1/portfolio/entries/{id}",
    tag = "portfolio",
    description = "Soft-delete the calling student's draft or archived portfolio entry; a published entry answers 422 PORTFOLIO_ENTRY_INVALID_TRANSITION so it is archived first. Requires permission portfolio:manage.",
    params(("id" = String, Path, description = "Portfolio entry id")),
    responses((status = 200, description = "Deleted portfolio entry", body = Envelope<PortfolioEntry>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(entry_id): Path<String>,
) -> Result<Json<Envelope<PortfolioEntry>>, ApiError> {
    let caller = authorize(&state, &headers, "portfolio:manage").await?;
    let entry = service::get_entry(&state.pool, &caller, &entry_id).await?;
    service::delete_entry(&state.pool, &caller, &entry_id).await?;
    Ok(Envelope::ok(PortfolioEntry::from(entry)))
}

/// `POST /api/v1/portfolio/entries/{id}/publish`.
#[utoipa::path(
    post,
    path = "/api/v1/portfolio/entries/{id}/publish",
    tag = "portfolio",
    description = "Publish the calling student's draft portfolio entry to reader roles inside the center. Requires permission portfolio:manage.",
    params(("id" = String, Path, description = "Portfolio entry id")),
    responses((status = 200, description = "Published portfolio entry", body = Envelope<PortfolioEntry>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn publish_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(entry_id): Path<String>,
) -> Result<Json<Envelope<PortfolioEntry>>, ApiError> {
    let caller = authorize(&state, &headers, "portfolio:manage").await?;
    let entry = service::transition_entry(&state.pool, &caller, &entry_id, "publish").await?;
    Ok(Envelope::ok(PortfolioEntry::from(entry)))
}

/// `POST /api/v1/portfolio/entries/{id}/archive`.
#[utoipa::path(
    post,
    path = "/api/v1/portfolio/entries/{id}/archive",
    tag = "portfolio",
    description = "Archive the calling student's draft or published portfolio entry; archived is final. Requires permission portfolio:manage.",
    params(("id" = String, Path, description = "Portfolio entry id")),
    responses((status = 200, description = "Archived portfolio entry", body = Envelope<PortfolioEntry>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn archive_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(entry_id): Path<String>,
) -> Result<Json<Envelope<PortfolioEntry>>, ApiError> {
    let caller = authorize(&state, &headers, "portfolio:manage").await?;
    let entry = service::transition_entry(&state.pool, &caller, &entry_id, "archive").await?;
    Ok(Envelope::ok(PortfolioEntry::from(entry)))
}

// ---------------------------------------------------------------------
// Endorsement handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/portfolio/entries/{id}/endorsements`.
#[utoipa::path(
    get,
    path = "/api/v1/portfolio/entries/{id}/endorsements",
    tag = "portfolio",
    description = "List endorsements of one portfolio entry the caller may read, newest first. Requires permission portfolio:read.",
    params(("id" = String, Path, description = "Portfolio entry id"), ListEndorsementsQuery),
    responses((status = 200, description = "Endorsement page", body = Envelope<Vec<PortfolioEndorsement>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_endorsements(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(entry_id): Path<String>,
    Query(query): Query<ListEndorsementsQuery>,
) -> Result<Json<Envelope<Vec<PortfolioEndorsement>>>, ApiError> {
    let caller = authorize(&state, &headers, "portfolio:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (endorsements, total) = service::list_endorsements(
        &state.pool,
        &caller,
        &entry_id,
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        endorsements
            .into_iter()
            .map(PortfolioEndorsement::from)
            .collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/portfolio/entries/{id}/endorsements`.
#[utoipa::path(
    post,
    path = "/api/v1/portfolio/entries/{id}/endorsements",
    tag = "portfolio",
    description = "Endorse one published portfolio entry of the center with an optional note. A second live endorsement answers 409 PORTFOLIO_ENDORSEMENT_ALREADY_EXISTS and endorsing an own entry 422 PORTFOLIO_ENDORSEMENT_SELF. Requires permission portfolio:endorse.",
    params(("id" = String, Path, description = "Portfolio entry id")),
    request_body = CreateEndorsementRequest,
    responses((status = 201, description = "Created endorsement", body = Envelope<PortfolioEndorsement>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_endorsement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(entry_id): Path<String>,
    Json(request): Json<CreateEndorsementRequest>,
) -> Result<(StatusCode, Json<Envelope<PortfolioEndorsement>>), ApiError> {
    let caller = authorize(&state, &headers, "portfolio:endorse").await?;
    let endorsement =
        service::create_endorsement(&state.pool, &caller, &entry_id, request.note).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(PortfolioEndorsement::from(endorsement)),
    ))
}

/// `DELETE .../endorsements/{endorsementId}`.
#[utoipa::path(
    delete,
    path = "/api/v1/portfolio/entries/{id}/endorsements/{endorsementId}",
    tag = "portfolio",
    description = "Withdraw an endorsement: the endorser removes their own, SUPER_ADMIN and ACADEMIC_MANAGER may moderate any endorsement of the center. Requires permission portfolio:endorse.",
    params(("id" = String, Path, description = "Portfolio entry id"), ("endorsementId" = String, Path, description = "Endorsement id")),
    responses((status = 200, description = "Withdrawn endorsement", body = Envelope<PortfolioEndorsement>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_endorsement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((entry_id, endorsement_id)): Path<(String, String)>,
) -> Result<Json<Envelope<PortfolioEndorsement>>, ApiError> {
    let caller = authorize(&state, &headers, "portfolio:endorse").await?;
    let existing =
        service::get_endorsement(&state.pool, &caller, &entry_id, &endorsement_id).await?;
    service::delete_endorsement(&state.pool, &caller, &entry_id, &endorsement_id).await?;
    Ok(Envelope::ok(PortfolioEndorsement::from(existing)))
}

/// `GET /api/v1/portfolio/summary` — scoped counts.
#[utoipa::path(
    get,
    path = "/api/v1/portfolio/summary",
    tag = "portfolio",
    description = "Count portfolio entries by status, endorsements, learners with a published entry and published entries by category over the caller's read scope. Requires permission portfolio:read.",
    responses((status = 200, description = "Portfolio summary", body = Envelope<PortfolioSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn portfolio_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<PortfolioSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "portfolio:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(PortfolioSummary::from(summary)))
}
