//! HTTP handlers for landing pages and self-built
//! forms (phase 9, feature 70): managers build and
//! publish pages per center and work the submissions
//! through the lead funnel, readers list pages and
//! submissions, and visitors read a published page
//! and submit its form without authentication. The
//! service layer owns validation, the lifecycles and
//! the answer checks; these handlers authenticate
//! the staff routes, check the permission plus a
//! matrix role and center scope, and map DTOs.
//!
//! RBAC: `landing_pages:read` for `SUPER_ADMIN`,
//! `ACADEMIC_MANAGER` and `CLASS_COORDINATOR`;
//! `landing_pages:manage` for `SUPER_ADMIN` and
//! `ACADEMIC_MANAGER`. The public routes need no
//! permission and only ever expose a published page.
//! Audit rows carry slug, status and counts only --
//! never page body text or submission answers.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::landing_pages::repository::{
    PageRow, PublicPageRow, SubmissionRow, SummaryRow,
};
use crate::modules::landing_pages::service::{
    self, Caller, PageInput, PageListQuery, SubmissionListQuery,
};

/// Roles that may read or manage pages and
/// submissions; the service narrows writes to the
/// manager roles.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create or replace one landing page. The slug is
/// required at creation and ignored on update, where
/// it can never change. `formFields` is the
/// self-built form definition: an array of at most
/// 20 `{ key, label, type, required, options? }`
/// objects, type one of text, email, phone, number,
/// textarea or select (options only for select).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LandingPageRequest {
    /// Immutable lowercase slug, unique among live
    /// pages of the center.
    pub slug: Option<String>,
    pub title: String,
    pub headline: Option<String>,
    pub body: Option<String>,
    pub call_to_action_label: Option<String>,
    /// Self-built form definition (see above).
    pub form_fields: Option<serde_json::Value>,
}

/// One landing page.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LandingPage {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub headline: Option<String>,
    pub body: Option<String>,
    pub call_to_action_label: Option<String>,
    /// `draft`, `published`, `paused` or `archived`.
    pub status: String,
    /// Self-built form definition array.
    pub form_fields: serde_json::Value,
    pub submissions_count: i64,
    pub created_by_name: Option<String>,
    pub published_at: Option<String>,
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<PageRow> for LandingPage {
    fn from(row: PageRow) -> Self {
        Self {
            id: row.id,
            slug: row.slug,
            title: row.title,
            headline: row.headline,
            body: row.body,
            call_to_action_label: row.call_to_action_label,
            status: row.status,
            form_fields: row.form_fields,
            submissions_count: row.submissions_count,
            created_by_name: row.created_by_name,
            published_at: row.published_at,
            archived_at: row.archived_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListLandingPagesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub search: Option<String>,
}

/// Page and submission counts for the summary cards.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LandingPageSummary {
    pub pages_total: i64,
    pub pages_draft: i64,
    pub pages_published: i64,
    pub pages_paused: i64,
    pub pages_archived: i64,
    pub submissions_total: i64,
    pub submissions_new: i64,
    pub submissions_contacted: i64,
    pub submissions_converted: i64,
    pub submissions_rejected: i64,
    pub latest_submission_at: Option<String>,
}

impl From<SummaryRow> for LandingPageSummary {
    fn from(row: SummaryRow) -> Self {
        Self {
            pages_total: row.pages_total,
            pages_draft: row.pages_draft,
            pages_published: row.pages_published,
            pages_paused: row.pages_paused,
            pages_archived: row.pages_archived,
            submissions_total: row.submissions_total,
            submissions_new: row.submissions_new,
            submissions_contacted: row.submissions_contacted,
            submissions_converted: row.submissions_converted,
            submissions_rejected: row.submissions_rejected,
            latest_submission_at: row.latest_submission_at,
        }
    }
}

/// The public view of one published landing page:
/// content and form definition only, no internal
/// state.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublicLandingPage {
    pub center_name: String,
    pub center_slug: String,
    pub slug: String,
    pub title: String,
    pub headline: Option<String>,
    pub body: Option<String>,
    pub call_to_action_label: Option<String>,
    /// Self-built form definition array.
    pub form_fields: serde_json::Value,
    pub published_at: Option<String>,
}

impl From<PublicPageRow> for PublicLandingPage {
    fn from(row: PublicPageRow) -> Self {
        Self {
            center_name: row.center_name,
            center_slug: row.center_slug,
            slug: row.slug,
            title: row.title,
            headline: row.headline,
            body: row.body,
            call_to_action_label: row.call_to_action_label,
            form_fields: row.form_fields,
            published_at: row.published_at,
        }
    }
}

/// Submit one public form: `answers` maps each form
/// field key to its string answer.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubmitFormRequest {
    pub answers: serde_json::Value,
}

/// Receipt of one accepted public submission. The
/// answers themselves are never echoed back.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormSubmissionReceipt {
    pub id: String,
    pub page_slug: String,
    /// Always `new` at submission time.
    pub status: String,
    pub created_at: String,
}

/// One form submission for staff, answers included.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormSubmission {
    pub id: String,
    pub landing_page_id: String,
    pub page_slug: String,
    pub page_title: String,
    /// Answers keyed by form field key.
    pub answers: serde_json::Value,
    /// `new`, `contacted`, `converted` or `rejected`.
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

impl From<SubmissionRow> for FormSubmission {
    fn from(row: SubmissionRow) -> Self {
        Self {
            id: row.id,
            landing_page_id: row.landing_page_id,
            page_slug: row.page_slug,
            page_title: row.page_title,
            answers: row.answers,
            status: row.status,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListFormSubmissionsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub landing_page_id: Option<String>,
}

/// Move one form submission through the lead funnel.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormSubmissionStatusRequest {
    /// `contacted`, `converted` or `rejected`.
    pub status: String,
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

fn page_input(request: LandingPageRequest) -> PageInput {
    PageInput {
        slug: request.slug,
        title: request.title,
        headline: request.headline,
        body: request.body,
        call_to_action_label: request.call_to_action_label,
        form_fields: request.form_fields,
    }
}

// ---------------------------------------------------------------------
// Staff handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/landing-pages` — page list.
#[utoipa::path(
    get,
    path = "/api/v1/landing-pages",
    tag = "landing-pages",
    description = "List landing pages of the caller's center (feature 70), published first then by slug, optionally filtered by status and a slug/title search. Requires permission landing_pages:read.",
    params(ListLandingPagesQuery),
    responses((status = 200, description = "Landing page page", body = Envelope<Vec<LandingPage>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_pages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListLandingPagesQuery>,
) -> Result<Json<Envelope<Vec<LandingPage>>>, ApiError> {
    let caller = authorize(&state, &headers, "landing_pages:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (pages, total) = service::list_pages(
        &state.pool,
        &caller,
        PageListQuery {
            status: query.status.as_deref(),
            search: query.search.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        pages.into_iter().map(LandingPage::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/landing-pages` — create a draft.
#[utoipa::path(
    post,
    path = "/api/v1/landing-pages",
    tag = "landing-pages",
    description = "Create a draft landing page with an immutable lowercase slug and a self-built form definition of at most 20 fields (text, email, phone, number, textarea or select). A live page with the same slug in the center answers 409 LANDING_PAGE_SLUG_ALREADY_EXISTS. Requires permission landing_pages:manage.",
    request_body = LandingPageRequest,
    responses((status = 201, description = "Created draft landing page", body = Envelope<LandingPage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<LandingPageRequest>,
) -> Result<(StatusCode, Json<Envelope<LandingPage>>), ApiError> {
    let caller = authorize(&state, &headers, "landing_pages:manage").await?;
    let page = service::create_page(&state.pool, &caller, page_input(request)).await?;
    Ok((StatusCode::CREATED, Envelope::ok(LandingPage::from(page))))
}

/// `GET /api/v1/landing-pages/summary` — counts.
#[utoipa::path(
    get,
    path = "/api/v1/landing-pages/summary",
    tag = "landing-pages",
    description = "Count landing pages by status and form submissions by funnel status for the caller's center. Requires permission landing_pages:read.",
    responses((status = 200, description = "Landing page and submission summary", body = Envelope<LandingPageSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn page_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<LandingPageSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "landing_pages:read").await?;
    let summary = service::summary(&state.pool, &caller).await?;
    Ok(Envelope::ok(LandingPageSummary::from(summary)))
}

/// `GET /api/v1/landing-pages/{id}` — one page.
#[utoipa::path(
    get,
    path = "/api/v1/landing-pages/{id}",
    tag = "landing-pages",
    description = "Get one landing page of the caller's center; another center's page answers LANDING_PAGE_NOT_FOUND. Requires permission landing_pages:read.",
    params(("id" = String, Path, description = "Landing page id")),
    responses((status = 200, description = "Landing page", body = Envelope<LandingPage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(page_id): Path<String>,
) -> Result<Json<Envelope<LandingPage>>, ApiError> {
    let caller = authorize(&state, &headers, "landing_pages:read").await?;
    let page = service::get_page(&state.pool, &caller, &page_id).await?;
    Ok(Envelope::ok(LandingPage::from(page)))
}

/// `PUT /api/v1/landing-pages/{id}` — replace.
#[utoipa::path(
    put,
    path = "/api/v1/landing-pages/{id}",
    tag = "landing-pages",
    description = "Replace the editable fields of a landing page (title, headline, body, call-to-action label and the form definition); the slug never changes, an archived page answers 422 LANDING_PAGE_INVALID_TRANSITION, and editing a published page takes effect on the public view at once. Requires permission landing_pages:manage.",
    params(("id" = String, Path, description = "Landing page id")),
    request_body = LandingPageRequest,
    responses((status = 200, description = "Updated landing page", body = Envelope<LandingPage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(page_id): Path<String>,
    Json(request): Json<LandingPageRequest>,
) -> Result<Json<Envelope<LandingPage>>, ApiError> {
    let caller = authorize(&state, &headers, "landing_pages:manage").await?;
    let page = service::update_page(&state.pool, &caller, &page_id, page_input(request)).await?;
    Ok(Envelope::ok(LandingPage::from(page)))
}

/// `DELETE /api/v1/landing-pages/{id}` — remove.
#[utoipa::path(
    delete,
    path = "/api/v1/landing-pages/{id}",
    tag = "landing-pages",
    description = "Soft-delete a draft or archived landing page, freeing its slug; a published or paused page answers 422 LANDING_PAGE_INVALID_TRANSITION, and submissions are kept as history. Requires permission landing_pages:manage.",
    params(("id" = String, Path, description = "Landing page id")),
    responses((status = 200, description = "Deleted landing page", body = Envelope<LandingPage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(page_id): Path<String>,
) -> Result<Json<Envelope<LandingPage>>, ApiError> {
    let caller = authorize(&state, &headers, "landing_pages:manage").await?;
    let page = service::get_page(&state.pool, &caller, &page_id).await?;
    service::delete_page(&state.pool, &caller, &page_id).await?;
    Ok(Envelope::ok(LandingPage::from(page)))
}

/// `POST /api/v1/landing-pages/{id}/publish`.
#[utoipa::path(
    post,
    path = "/api/v1/landing-pages/{id}/publish",
    tag = "landing-pages",
    description = "Publish a draft or paused landing page so visitors can read it and submit its form through the public endpoints. Requires permission landing_pages:manage.",
    params(("id" = String, Path, description = "Landing page id")),
    responses((status = 200, description = "Published landing page", body = Envelope<LandingPage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn publish_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(page_id): Path<String>,
) -> Result<Json<Envelope<LandingPage>>, ApiError> {
    let caller = authorize(&state, &headers, "landing_pages:manage").await?;
    let page = service::publish_page(&state.pool, &caller, &page_id).await?;
    Ok(Envelope::ok(LandingPage::from(page)))
}

/// `POST /api/v1/landing-pages/{id}/pause`.
#[utoipa::path(
    post,
    path = "/api/v1/landing-pages/{id}/pause",
    tag = "landing-pages",
    description = "Pause a published landing page; the public endpoints answer LANDING_PAGE_NOT_FOUND until it is published again. Requires permission landing_pages:manage.",
    params(("id" = String, Path, description = "Landing page id")),
    responses((status = 200, description = "Paused landing page", body = Envelope<LandingPage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn pause_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(page_id): Path<String>,
) -> Result<Json<Envelope<LandingPage>>, ApiError> {
    let caller = authorize(&state, &headers, "landing_pages:manage").await?;
    let page = service::pause_page(&state.pool, &caller, &page_id).await?;
    Ok(Envelope::ok(LandingPage::from(page)))
}

/// `POST /api/v1/landing-pages/{id}/archive`.
#[utoipa::path(
    post,
    path = "/api/v1/landing-pages/{id}/archive",
    tag = "landing-pages",
    description = "Archive a draft or paused landing page; archived is final and locked for edits, and a published page must be paused first. Requires permission landing_pages:manage.",
    params(("id" = String, Path, description = "Landing page id")),
    responses((status = 200, description = "Archived landing page", body = Envelope<LandingPage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn archive_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(page_id): Path<String>,
) -> Result<Json<Envelope<LandingPage>>, ApiError> {
    let caller = authorize(&state, &headers, "landing_pages:manage").await?;
    let page = service::archive_page(&state.pool, &caller, &page_id).await?;
    Ok(Envelope::ok(LandingPage::from(page)))
}

/// `GET /api/v1/form-submissions` — submission list.
#[utoipa::path(
    get,
    path = "/api/v1/form-submissions",
    tag = "landing-pages",
    description = "List form submissions of the caller's center, new first then newest, optionally filtered by funnel status and landing page. Answers may hold personal data, so this stays behind the staff permission. Requires permission landing_pages:read.",
    params(ListFormSubmissionsQuery),
    responses((status = 200, description = "Form submission page", body = Envelope<Vec<FormSubmission>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_submissions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListFormSubmissionsQuery>,
) -> Result<Json<Envelope<Vec<FormSubmission>>>, ApiError> {
    let caller = authorize(&state, &headers, "landing_pages:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (submissions, total) = service::list_submissions(
        &state.pool,
        &caller,
        SubmissionListQuery {
            status: query.status.as_deref(),
            landing_page_id: query.landing_page_id.as_deref(),
        },
        per_page,
        (page - 1) * per_page,
    )
    .await?;
    Ok(Envelope::paged(
        submissions.into_iter().map(FormSubmission::from).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/form-submissions/{id}` — one.
#[utoipa::path(
    get,
    path = "/api/v1/form-submissions/{id}",
    tag = "landing-pages",
    description = "Get one form submission of the caller's center; another center's submission answers FORM_SUBMISSION_NOT_FOUND. Requires permission landing_pages:read.",
    params(("id" = String, Path, description = "Form submission id")),
    responses((status = 200, description = "Form submission", body = Envelope<FormSubmission>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_submission(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(submission_id): Path<String>,
) -> Result<Json<Envelope<FormSubmission>>, ApiError> {
    let caller = authorize(&state, &headers, "landing_pages:read").await?;
    let submission = service::get_submission(&state.pool, &caller, &submission_id).await?;
    Ok(Envelope::ok(FormSubmission::from(submission)))
}

/// `POST /api/v1/form-submissions/{id}/status`.
#[utoipa::path(
    post,
    path = "/api/v1/form-submissions/{id}/status",
    tag = "landing-pages",
    description = "Move one form submission through the lead funnel: new to contacted to converted, or new/contacted to rejected; converted and rejected are final and answer 422 FORM_SUBMISSION_INVALID_TRANSITION. Requires permission landing_pages:manage.",
    params(("id" = String, Path, description = "Form submission id")),
    request_body = FormSubmissionStatusRequest,
    responses((status = 200, description = "Updated form submission", body = Envelope<FormSubmission>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn set_submission_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(submission_id): Path<String>,
    Json(request): Json<FormSubmissionStatusRequest>,
) -> Result<Json<Envelope<FormSubmission>>, ApiError> {
    let caller = authorize(&state, &headers, "landing_pages:manage").await?;
    let submission =
        service::set_submission_status(&state.pool, &caller, &submission_id, &request.status)
            .await?;
    Ok(Envelope::ok(FormSubmission::from(submission)))
}

// ---------------------------------------------------------------------
// Public handlers (no authentication)
// ---------------------------------------------------------------------

/// `GET /api/v1/public/landing-pages/{centerSlug}/{pageSlug}`
/// — public page view, no authentication.
#[utoipa::path(
    get,
    path = "/api/v1/public/landing-pages/{centerSlug}/{pageSlug}",
    tag = "landing-pages",
    description = "Public view of one published landing page by center slug and page slug, without authentication: title, headline, body, call-to-action label and the form definition only. An unknown center, an unknown slug and a page that is not published all answer the same 404 LANDING_PAGE_NOT_FOUND.",
    params(
        ("centerSlug" = String, Path, description = "Center slug"),
        ("pageSlug" = String, Path, description = "Landing page slug")
    ),
    responses((status = 200, description = "Public landing page", body = Envelope<PublicLandingPage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn public_page(
    State(state): State<AppState>,
    Path((center_slug, page_slug)): Path<(String, String)>,
) -> Result<Json<Envelope<PublicLandingPage>>, ApiError> {
    let page = service::public_page(&state.pool, &center_slug, &page_slug).await?;
    Ok(Envelope::ok(PublicLandingPage::from(page)))
}

/// `POST /api/v1/public/landing-pages/{centerSlug}/{pageSlug}/submissions`
/// — public form submission, no authentication.
#[utoipa::path(
    post,
    path = "/api/v1/public/landing-pages/{centerSlug}/{pageSlug}/submissions",
    tag = "landing-pages",
    description = "Submit the form of one published landing page without authentication: answers are validated against the form definition (required fields, email/phone/number shape, select membership, length caps, unknown keys rejected) and stored with status new for staff to work. The endpoint shares the sensitive-endpoint rate limit; no CAPTCHA is wired in this slice. An unpublished page answers the same 404 LANDING_PAGE_NOT_FOUND as an unknown slug.",
    params(
        ("centerSlug" = String, Path, description = "Center slug"),
        ("pageSlug" = String, Path, description = "Landing page slug")
    ),
    request_body = SubmitFormRequest,
    responses((status = 201, description = "Accepted form submission receipt", body = Envelope<FormSubmissionReceipt>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn submit_public(
    State(state): State<AppState>,
    Path((center_slug, page_slug)): Path<(String, String)>,
    Json(request): Json<SubmitFormRequest>,
) -> Result<(StatusCode, Json<Envelope<FormSubmissionReceipt>>), ApiError> {
    let submission =
        service::submit_public(&state.pool, &center_slug, &page_slug, &request.answers).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(FormSubmissionReceipt {
            id: submission.id,
            page_slug: submission.page_slug,
            status: submission.status,
            created_at: submission.created_at,
        }),
    ))
}
