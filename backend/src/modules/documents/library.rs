//! HTTP handlers for the document library (phase 4,
//! feature 43): a center keeps its documents --
//! `policy`, `curriculum`, `form`, `guide`,
//! `announcement` or `other` -- each with a title, an
//! optional description, a `visibility` level naming
//! the audience that may read it once published
//! (`staff`, `teachers`, `students`, `parents`,
//! `everyone`), a `draft` -> `published` -> `archived`
//! lifecycle and append-only versions. Creating a
//! document records version 1 and starts it as a draft;
//! adding a version assigns the next number under the
//! document row lock and makes it current (a published
//! document stays published on the new version); the
//! detail read returns the document with its full
//! version history, newest first. There is no hard
//! delete: archiving is the terminal state.
//!
//! Boundary: metadata and storage references only. A
//! version records where the file lives (`storageRef`,
//! a URL or object-storage key) plus optional
//! `fileName`, hex `checksum`, `contentType` and
//! `sizeBytes`; this slice does not upload, download,
//! scan or serve file bytes and wires no storage
//! provider, so a reference is only as trustworthy as
//! the manager who recorded it. Credential-bearing
//! references are refused. No web UI in this slice.
//!
//! Assumptions pending the owner's word: the six
//! categories, the five visibility levels and which
//! roles each admits (see `visible_levels`), the role
//! grants below, managers administering the whole
//! center library rather than only their own
//! documents, publish only from `draft`, archive as
//! terminal, and metadata edits / new versions being
//! refused once archived.
//!
//! RBAC: `documents:manage` (create, update metadata,
//! add version, publish, archive) goes to
//! `SUPER_ADMIN`, `ACADEMIC_MANAGER` and `TEACHER`;
//! `documents:read` (list, detail) goes to all eight
//! roles. Every handler additionally requires a matrix
//! role plus a center scope, so a custom role holding
//! the permission alone and a platform-level account
//! reach nothing; every query is locked to the
//! caller's `center_id`. Managers see the whole
//! library including drafts and archived documents;
//! read-only callers are narrowed in the query to
//! `published` documents whose visibility admits one
//! of their roles, and anything outside that scope
//! answers `DOCUMENT_NOT_FOUND`. A lifecycle move the
//! current status does not allow answers
//! `422 DOCUMENT_INVALID_TRANSITION`. Audit rows carry
//! category, visibility, status and version number
//! only -- never the title, description, change note
//! or storage reference.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Document categories, in display order.
const CATEGORIES: [&str; 6] = [
    "policy",
    "curriculum",
    "form",
    "guide",
    "announcement",
    "other",
];
/// Visibility levels, widest audience last.
const VISIBILITIES: [&str; 5] = ["staff", "teachers", "students", "parents", "everyone"];
/// Lifecycle statuses.
const STATUSES: [&str; 3] = ["draft", "published", "archived"];
/// Roles that administer the whole center library.
const MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "TEACHER"];
/// Every matrix role may read, narrowed by visibility.
const READER_ROLES: [&str; 8] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "EXAMINER",
    "STUDENT",
    "PARENT",
];

/// Visibility levels one role may read once a document
/// is published. Managers are not narrowed by this
/// table at all; it governs read-only callers, and a
/// caller with several roles reads the union.
fn visible_levels(role: &str) -> &'static [&'static str] {
    match role {
        // Teachers and TAs also read what their students
        // read, so class material stays reachable.
        "TEACHER" | "TA" => &["staff", "teachers", "students", "everyone"],
        // Coordinators run parent-facing operations but
        // do not read teacher-only material.
        "CLASS_COORDINATOR" => &["staff", "students", "parents", "everyone"],
        "EXAMINER" => &["staff", "everyone"],
        "STUDENT" => &["students", "everyone"],
        "PARENT" => &["parents", "everyone"],
        // Managers see everything through the manage
        // path; listed here so the union stays total.
        "SUPER_ADMIN" | "ACADEMIC_MANAGER" => &VISIBILITIES,
        _ => &[],
    }
}

/// Whether the caller administers the library (and so
/// sees drafts and archived documents too).
fn is_manager(roles: &[String]) -> bool {
    roles
        .iter()
        .any(|role| MANAGER_ROLES.contains(&role.as_str()))
}

/// Union of visibility levels the caller's roles admit,
/// in `VISIBILITIES` order for stable query binding.
fn caller_levels(roles: &[String]) -> Vec<&'static str> {
    VISIBILITIES
        .iter()
        .copied()
        .filter(|level| {
            roles
                .iter()
                .any(|role| visible_levels(role).contains(level))
        })
        .collect()
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// The file reference recorded for one version: where
/// the bytes live, never the bytes themselves.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DocumentVersionInput {
    /// What changed in this revision, at most 1000
    /// characters; optional for version 1.
    pub change_note: Option<String>,
    /// Original file name, 1-255 characters.
    pub file_name: Option<String>,
    /// URL or object-storage key of the file,
    /// 1-2000 characters; credential-bearing
    /// references are refused.
    pub storage_ref: String,
    /// Optional hex digest of the file (for example
    /// SHA-256), 32-128 hex characters.
    pub checksum: Option<String>,
    /// Optional MIME type, 1-128 characters.
    pub content_type: Option<String>,
    /// Optional file size in bytes, not negative.
    pub size_bytes: Option<i64>,
}

/// Create one library document with its first version;
/// the document starts as a draft.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateDocumentRequest {
    /// Document title, 1-200 characters.
    pub title: String,
    /// Optional description, 1-2000 characters.
    pub description: Option<String>,
    /// One of `policy`, `curriculum`, `form`, `guide`,
    /// `announcement`, `other`.
    pub category: String,
    /// One of `staff`, `teachers`, `students`,
    /// `parents`, `everyone`.
    pub visibility: String,
    /// The first version's file reference.
    pub version: DocumentVersionInput,
}

/// Update document metadata; at least one field is
/// required. Status moves go through publish/archive
/// and content changes through a new version.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDocumentRequest {
    pub title: Option<String>,
    /// New description; an empty string clears it.
    pub description: Option<String>,
    pub category: Option<String>,
    pub visibility: Option<String>,
}

/// One recorded version of a document.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DocumentVersion {
    pub id: String,
    pub version_number: i64,
    pub change_note: String,
    pub file_name: Option<String>,
    pub storage_ref: String,
    pub checksum: Option<String>,
    pub content_type: Option<String>,
    pub size_bytes: Option<i64>,
    pub created_by: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
}

/// One library document with its current version.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LibraryDocument {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub category: String,
    pub visibility: String,
    pub status: String,
    pub current_version: i64,
    pub published_at: Option<String>,
    pub archived_at: Option<String>,
    pub created_by: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// The current revision's file reference.
    pub current: DocumentVersion,
}

/// One library document with its full version history,
/// newest first.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LibraryDocumentDetail {
    #[serde(flatten)]
    pub document: LibraryDocument,
    pub versions: Vec<DocumentVersion>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListDocumentsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
    pub category: Option<String>,
    pub visibility: Option<String>,
    /// Case-insensitive search over title and
    /// description.
    pub q: Option<String>,
}

// ---------------------------------------------------------------------
// Validation (pure, unit-tested without a database)
// ---------------------------------------------------------------------

fn validate_choice(message: &'static str, raw: &str, allowed: &[&str]) -> Result<String, ApiError> {
    let value = raw.trim();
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

/// Optional text: absent or blank becomes `None`, so a
/// cleared field and a never-set field read the same.
fn validate_optional_text(
    message: &'static str,
    raw: Option<&str>,
    max_chars: usize,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => validate_required_text(message, value, max_chars).map(Some),
    }
}

/// Whether the reference embeds credentials
/// (`scheme://user:pass@host`): a stored reference is
/// shown to every reader of the document, so secrets
/// must never ride inside it.
fn contains_credentials(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.split("://").skip(1).any(|rest| {
        rest.split(['/', '?', '#', ' ', '"', '\''])
            .next()
            .is_some_and(|authority| authority.contains('@'))
    })
}

struct ValidatedVersion {
    change_note: String,
    file_name: Option<String>,
    storage_ref: String,
    checksum: Option<String>,
    content_type: Option<String>,
    size_bytes: Option<i64>,
}

fn validate_version(input: &DocumentVersionInput) -> Result<ValidatedVersion, ApiError> {
    let storage_ref = validate_required_text(
        "storageRef must be 1-2000 characters.",
        &input.storage_ref,
        2000,
    )?;
    if contains_credentials(&storage_ref) {
        return Err(ApiError::validation(
            "storageRef must not embed credentials; record a plain URL or storage key.",
        ));
    }
    let checksum = validate_optional_text(
        "checksum must be 32-128 hex characters.",
        input.checksum.as_deref(),
        128,
    )?;
    if let Some(checksum) = &checksum {
        let valid =
            (32..=128).contains(&checksum.len()) && checksum.bytes().all(|b| b.is_ascii_hexdigit());
        if !valid {
            return Err(ApiError::validation(
                "checksum must be 32-128 hex characters.",
            ));
        }
    }
    if input.size_bytes.is_some_and(|size| size < 0) {
        return Err(ApiError::validation("sizeBytes must not be negative."));
    }
    Ok(ValidatedVersion {
        change_note: validate_optional_text(
            "changeNote must be at most 1000 characters.",
            input.change_note.as_deref(),
            1000,
        )?
        .unwrap_or_default(),
        file_name: validate_optional_text(
            "fileName must be 1-255 characters.",
            input.file_name.as_deref(),
            255,
        )?,
        storage_ref,
        checksum: checksum.map(|value| value.to_ascii_lowercase()),
        content_type: validate_optional_text(
            "contentType must be 1-128 characters.",
            input.content_type.as_deref(),
            128,
        )?,
        size_bytes: input.size_bytes,
    })
}

struct ValidatedCreate {
    title: String,
    description: Option<String>,
    category: String,
    visibility: String,
    version: ValidatedVersion,
}

fn validate_create(request: &CreateDocumentRequest) -> Result<ValidatedCreate, ApiError> {
    Ok(ValidatedCreate {
        title: validate_required_text("title must be 1-200 characters.", &request.title, 200)?,
        description: validate_optional_text(
            "description must be 1-2000 characters.",
            request.description.as_deref(),
            2000,
        )?,
        category: validate_choice(
            "category must be one of policy, curriculum, form, guide, announcement, other.",
            &request.category,
            &CATEGORIES,
        )?,
        visibility: validate_choice(
            "visibility must be one of staff, teachers, students, parents, everyone.",
            &request.visibility,
            &VISIBILITIES,
        )?,
        version: validate_version(&request.version)?,
    })
}

#[expect(
    clippy::option_option,
    reason = "tri-state description field: keep vs clear vs set"
)]
struct ValidatedUpdate {
    title: Option<String>,
    /// `Some(None)` clears the description.
    description: Option<Option<String>>,
    category: Option<String>,
    visibility: Option<String>,
}

fn validate_update(request: &UpdateDocumentRequest) -> Result<ValidatedUpdate, ApiError> {
    if request.title.is_none()
        && request.description.is_none()
        && request.category.is_none()
        && request.visibility.is_none()
    {
        return Err(ApiError::validation(
            "Provide at least one of title, description, category, visibility.",
        ));
    }
    Ok(ValidatedUpdate {
        title: request
            .title
            .as_deref()
            .map(|value| validate_required_text("title must be 1-200 characters.", value, 200))
            .transpose()?,
        description: match request.description.as_deref() {
            None => None,
            Some(value) => Some(validate_optional_text(
                "description must be 1-2000 characters.",
                Some(value),
                2000,
            )?),
        },
        category: request
            .category
            .as_deref()
            .map(|value| {
                validate_choice(
                    "category must be one of policy, curriculum, form, guide, \
                     announcement, other.",
                    value,
                    &CATEGORIES,
                )
            })
            .transpose()?,
        visibility: request
            .visibility
            .as_deref()
            .map(|value| {
                validate_choice(
                    "visibility must be one of staff, teachers, students, parents, everyone.",
                    value,
                    &VISIBILITIES,
                )
            })
            .transpose()?,
    })
}

/// Lifecycle moves: publish only from `draft`, archive
/// from `draft` or `published`; `archived` is terminal
/// and metadata edits / new versions stop there too.
fn can_publish(status: &str) -> bool {
    status == "draft"
}

fn can_archive(status: &str) -> bool {
    matches!(status, "draft" | "published")
}

fn can_edit(status: &str) -> bool {
    status != "archived"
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

fn document_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "DOCUMENT_NOT_FOUND",
        "Document not found.",
    )
}

fn invalid_transition(message: &'static str) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "DOCUMENT_INVALID_TRANSITION",
        message,
    )
}

struct Caller {
    authorized: Authorized,
    center_id: String,
    roles: Vec<String>,
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing, and
/// a platform-level account has no center to scope to.
/// Manage additionally requires a manager role, read
/// any of the eight matrix roles.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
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
    let allowed: &[&str] = if permission == "documents:manage" {
        &MANAGER_ROLES
    } else {
        &READER_ROLES
    };
    if !roles.iter().any(|role| allowed.contains(&role.as_str())) {
        return Err(permission_denied());
    }
    Ok(Caller {
        authorized,
        center_id,
        roles,
    })
}

/// Audit row inside the caller's transaction, so a
/// document change and its audit entry commit or roll
/// back together. Metadata carries category,
/// visibility, status and version number only -- never
/// the title, description, change note or storage
/// reference.
struct AuditEntry<'a> {
    action: &'a str,
    category: &'a str,
    visibility: &'a str,
    status: &'a str,
    version_number: i64,
}

async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    document_id: &str,
    entry: AuditEntry<'_>,
) -> Result<(), ApiError> {
    let metadata = serde_json::json!({
        "category": entry.category,
        "visibility": entry.visibility,
        "status": entry.status,
        "versionNumber": entry.version_number,
    })
    .to_string();
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, 'library_document', $4, $5::jsonb)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(entry.action)
    .bind(document_id)
    .bind(metadata)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

const DOCUMENT_SELECT: &str = "SELECT d.id::text AS id, d.title, \
    d.description, d.category, d.visibility, d.status, \
    d.current_version::bigint AS current_version, \
    d.published_at::text AS published_at, \
    d.archived_at::text AS archived_at, \
    d.created_by::text AS created_by, \
    d.created_at::text AS created_at, \
    d.updated_at::text AS updated_at, \
    v.id::text AS version_id, \
    v.version_number::bigint AS version_number, \
    v.change_note, v.file_name, v.storage_ref, v.checksum, \
    v.content_type, v.size_bytes, \
    v.created_by::text AS version_created_by, \
    vu.full_name AS version_created_by_name, \
    v.created_at::text AS version_created_at \
    FROM library_documents d \
    JOIN document_versions v \
      ON v.document_id = d.id \
     AND v.version_number = d.current_version \
    LEFT JOIN users vu ON vu.id = v.created_by";

fn version_from_row(row: &sqlx::postgres::PgRow) -> Result<DocumentVersion, ApiError> {
    use sqlx::Row;
    Ok(DocumentVersion {
        id: row.try_get("version_id")?,
        version_number: row.try_get("version_number")?,
        change_note: row.try_get("change_note")?,
        file_name: row.try_get("file_name")?,
        storage_ref: row.try_get("storage_ref")?,
        checksum: row.try_get("checksum")?,
        content_type: row.try_get("content_type")?,
        size_bytes: row.try_get("size_bytes")?,
        created_by: row.try_get("version_created_by")?,
        created_by_name: row.try_get("version_created_by_name")?,
        created_at: row.try_get("version_created_at")?,
    })
}

fn document_from_row(row: &sqlx::postgres::PgRow) -> Result<LibraryDocument, ApiError> {
    use sqlx::Row;
    Ok(LibraryDocument {
        id: row.try_get("id")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        category: row.try_get("category")?,
        visibility: row.try_get("visibility")?,
        status: row.try_get("status")?,
        current_version: row.try_get("current_version")?,
        published_at: row.try_get("published_at")?,
        archived_at: row.try_get("archived_at")?,
        created_by: row.try_get("created_by")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        current: version_from_row(row)?,
    })
}

/// Read scope for one caller: managers see the whole
/// library; read-only callers only published documents
/// whose visibility admits one of their roles. Returns
/// the SQL fragment plus the level list to bind as a
/// text array (empty for managers, where the fragment
/// does not reference it).
fn read_scope(caller: &Caller) -> (&'static str, Vec<String>) {
    if is_manager(&caller.roles) {
        (
            "TRUE",
            VISIBILITIES.iter().map(ToString::to_string).collect(),
        )
    } else {
        (
            "d.status = 'published'",
            caller_levels(&caller.roles)
                .into_iter()
                .map(str::to_string)
                .collect(),
        )
    }
}

/// One document inside the caller's read scope; a
/// missing, other-center, draft/archived (read-only
/// caller) or out-of-visibility document answers the
/// same not-found.
async fn fetch_document(
    pool: &sqlx::PgPool,
    caller: &Caller,
    document_id: &str,
) -> Result<LibraryDocument, ApiError> {
    let (scope, levels) = read_scope(caller);
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{DOCUMENT_SELECT} WHERE d.id = $1::uuid \
           AND d.center_id = $2::uuid AND d.deleted_at IS NULL \
           AND ({scope}) AND d.visibility = ANY($3)"
    )))
    .bind(document_id)
    .bind(&caller.center_id)
    .bind(&levels)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => document_from_row(&row),
        None => Err(document_not_found()),
    }
}

fn validate_uuid(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(document_not_found())
    }
}

/// Inserts one version row inside the caller's
/// transaction and returns its version number.
async fn insert_version_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    document_id: &str,
    version_number: i64,
    version: &ValidatedVersion,
    actor_user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO document_versions \
             (center_id, document_id, version_number, \
              change_note, file_name, storage_ref, checksum, \
              content_type, size_bytes, created_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, \
              $8, $9, $10::uuid)",
    )
    .bind(center_id)
    .bind(document_id)
    .bind(version_number)
    .bind(&version.change_note)
    .bind(version.file_name.as_deref())
    .bind(&version.storage_ref)
    .bind(version.checksum.as_deref())
    .bind(version.content_type.as_deref())
    .bind(version.size_bytes)
    .bind(actor_user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/documents` — creates one document
/// with version 1, starting as a draft.
#[utoipa::path(
    post,
    path = "/api/v1/documents",
    tag = "documents",
    description = "Create one library document (phase 4, feature 43) with its first version, starting as a draft: title 1-200 characters, optional description up to 2000, category one of policy/curriculum/form/guide/announcement/other, visibility one of staff/teachers/students/parents/everyone (the audience that may read it once published), and version with storageRef (URL or object-storage key, 1-2000 characters, credential-bearing references refused) plus optional changeNote/fileName/hex checksum/contentType/sizeBytes. Metadata and storage reference only -- no file upload or serving in this slice. Requires permission documents:manage (SUPER_ADMIN/ACADEMIC_MANAGER/TEACHER).",
    request_body = CreateDocumentRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created draft document with version 1", body = Envelope<LibraryDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateDocumentRequest>,
) -> Result<(StatusCode, Json<Envelope<LibraryDocument>>), ApiError> {
    let caller = authorize(&state, &headers, "documents:manage").await?;
    let create = validate_create(&request)?;

    let mut tx = state.pool.begin().await?;
    let document_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO library_documents \
             (center_id, title, description, category, \
              visibility, status, current_version, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, 'draft', 1, \
              $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&create.title)
    .bind(create.description.as_deref())
    .bind(&create.category)
    .bind(&create.visibility)
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await?;
    insert_version_tx(
        &mut tx,
        &caller.center_id,
        &document_id,
        1,
        &create.version,
        caller.authorized.user_id(),
    )
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &document_id,
        AuditEntry {
            action: "documents.document_created",
            category: &create.category,
            visibility: &create.visibility,
            status: "draft",
            version_number: 1,
        },
    )
    .await?;
    tx.commit().await?;

    let created = fetch_document(&state.pool, &caller, &document_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/documents` — the library in the
/// caller's read scope, newest update first.
#[utoipa::path(
    get,
    path = "/api/v1/documents",
    tag = "documents",
    description = "List library documents (phase 4, feature 43) in the caller's read scope, most recently updated first, paginated (page/perPage, default 20, max 100), optionally filtered by status (draft/published/archived), category, visibility and q (case-insensitive title/description search). Managers (documents:manage roles) see the whole library; read-only callers only published documents whose visibility admits one of their roles, whatever filter they ask for. Requires permission documents:read (all eight roles, narrowed as described).",
    params(ListDocumentsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of documents with meta", body = Envelope<Vec<LibraryDocument>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_documents(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListDocumentsQuery>,
) -> Result<Json<Envelope<Vec<LibraryDocument>>>, ApiError> {
    let caller = authorize(&state, &headers, "documents:read").await?;
    let status = query
        .status
        .as_deref()
        .map(|value| {
            validate_choice(
                "status must be one of draft, published, archived.",
                value,
                &STATUSES,
            )
        })
        .transpose()?;
    let category = query
        .category
        .as_deref()
        .map(|value| {
            validate_choice(
                "category must be one of policy, curriculum, form, guide, \
                 announcement, other.",
                value,
                &CATEGORIES,
            )
        })
        .transpose()?;
    let visibility = query
        .visibility
        .as_deref()
        .map(|value| {
            validate_choice(
                "visibility must be one of staff, teachers, students, parents, everyone.",
                value,
                &VISIBILITIES,
            )
        })
        .transpose()?;
    let search =
        validate_optional_text("q must be at most 200 characters.", query.q.as_deref(), 200)?
            .map(|value| format!("%{}%", value.replace('%', "\\%").replace('_', "\\_")));
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let (scope, levels) = read_scope(&caller);

    let filters = format!(
        "d.center_id = $1::uuid AND d.deleted_at IS NULL \
         AND ({scope}) AND d.visibility = ANY($2) \
         AND ($3::text IS NULL OR d.status = $3) \
         AND ($4::text IS NULL OR d.category = $4) \
         AND ($5::text IS NULL OR d.visibility = $5) \
         AND ($6::text IS NULL OR d.title ILIKE $6 \
              OR d.description ILIKE $6)"
    );
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM library_documents d WHERE {filters}"
    )))
    .bind(&caller.center_id)
    .bind(&levels)
    .bind(status.as_deref())
    .bind(category.as_deref())
    .bind(visibility.as_deref())
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{DOCUMENT_SELECT} WHERE {filters} \
         ORDER BY d.updated_at DESC, d.title LIMIT $7 OFFSET $8"
    )))
    .bind(&caller.center_id)
    .bind(&levels)
    .bind(status.as_deref())
    .bind(category.as_deref())
    .bind(visibility.as_deref())
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.iter()
            .map(document_from_row)
            .collect::<Result<Vec<_>, _>>()?,
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/documents/{id}` — one document with
/// its full version history, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/documents/{id}",
    tag = "documents",
    description = "One library document (phase 4, feature 43) with its full version history, newest version first. Managers see drafts and archived documents too; read-only callers only a published document whose visibility admits one of their roles. Anything outside that scope answers DOCUMENT_NOT_FOUND. Requires permission documents:read (all eight roles, narrowed as described).",
    params(("id" = String, Path, description = "Document id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The document with its version history", body = Envelope<LibraryDocumentDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
) -> Result<Json<Envelope<LibraryDocumentDetail>>, ApiError> {
    let caller = authorize(&state, &headers, "documents:read").await?;
    let document_id = validate_uuid(&document_id)?;
    let document = fetch_document(&state.pool, &caller, &document_id).await?;

    let rows = sqlx::query(
        "SELECT v.id::text AS version_id, \
            v.version_number::bigint AS version_number, \
            v.change_note, v.file_name, v.storage_ref, \
            v.checksum, v.content_type, v.size_bytes, \
            v.created_by::text AS version_created_by, \
            vu.full_name AS version_created_by_name, \
            v.created_at::text AS version_created_at \
         FROM document_versions v \
         LEFT JOIN users vu ON vu.id = v.created_by \
         WHERE v.document_id = $1::uuid \
           AND v.center_id = $2::uuid \
         ORDER BY v.version_number DESC",
    )
    .bind(&document_id)
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::ok(LibraryDocumentDetail {
        document,
        versions: rows
            .iter()
            .map(version_from_row)
            .collect::<Result<Vec<_>, _>>()?,
    }))
}

/// Locks one document row of the caller's center for a
/// manage write; missing or other-center answers the
/// same not-found. Returns category, visibility,
/// status and current version under the lock.
async fn lock_document_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    document_id: &str,
) -> Result<(String, String, String, i64), ApiError> {
    let row = sqlx::query_as::<_, (String, String, String, i64)>(
        "SELECT category, visibility, status, \
            current_version::bigint \
         FROM library_documents \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(document_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.ok_or_else(document_not_found)
}

/// `PUT /api/v1/documents/{id}` — updates title,
/// description, category and/or visibility.
#[utoipa::path(
    put,
    path = "/api/v1/documents/{id}",
    tag = "documents",
    description = "Update library document metadata (phase 4, feature 43): any of title (1-200 characters), description (up to 2000, empty string clears it), category and visibility; at least one field is required. Content changes go through a new version and status moves through publish/archive. An archived document refuses edits with 422 DOCUMENT_INVALID_TRANSITION; a missing or other-center document answers DOCUMENT_NOT_FOUND. Requires permission documents:manage (SUPER_ADMIN/ACADEMIC_MANAGER/TEACHER).",
    params(("id" = String, Path, description = "Document id")),
    request_body = UpdateDocumentRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The document after the update", body = Envelope<LibraryDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
    Json(request): Json<UpdateDocumentRequest>,
) -> Result<Json<Envelope<LibraryDocument>>, ApiError> {
    let caller = authorize(&state, &headers, "documents:manage").await?;
    let document_id = validate_uuid(&document_id)?;
    let update = validate_update(&request)?;

    let mut tx = state.pool.begin().await?;
    let (category, visibility, status, current_version) =
        lock_document_tx(&mut tx, &caller.center_id, &document_id).await?;
    if !can_edit(&status) {
        return Err(invalid_transition(
            "An archived document can no longer be edited.",
        ));
    }
    let category = update.category.unwrap_or(category);
    let visibility = update.visibility.unwrap_or(visibility);
    // Description needs three states (keep, clear, set),
    // so it binds with an explicit changed flag.
    let (description_changed, description) = match update.description {
        None => (false, None),
        Some(value) => (true, value),
    };
    sqlx::query(
        "UPDATE library_documents \
         SET title = COALESCE($3, title), \
             description = CASE WHEN $4 THEN $5 \
                                ELSE description END, \
             category = $6, visibility = $7, \
             updated_at = now(), updated_by = $8::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&document_id)
    .bind(&caller.center_id)
    .bind(update.title.as_deref())
    .bind(description_changed)
    .bind(description.as_deref())
    .bind(&category)
    .bind(&visibility)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &document_id,
        AuditEntry {
            action: "documents.document_updated",
            category: &category,
            visibility: &visibility,
            status: &status,
            version_number: current_version,
        },
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_document(&state.pool, &caller, &document_id).await?;
    Ok(Envelope::ok(updated))
}

/// `POST /api/v1/documents/{id}/versions` — records
/// the next version and makes it current.
#[utoipa::path(
    post,
    path = "/api/v1/documents/{id}/versions",
    tag = "documents",
    description = "Add the next version of a library document (phase 4, feature 43): storageRef (URL or object-storage key, 1-2000 characters, credential-bearing references refused) plus optional changeNote (up to 1000 characters), fileName, hex checksum, contentType and sizeBytes. The version number increases under the document row lock and the new version becomes current immediately -- a published document stays published on it, a draft stays a draft. An archived document refuses new versions with 422 DOCUMENT_INVALID_TRANSITION; a missing or other-center document answers DOCUMENT_NOT_FOUND. Metadata and storage reference only -- no file upload. Requires permission documents:manage (SUPER_ADMIN/ACADEMIC_MANAGER/TEACHER).",
    params(("id" = String, Path, description = "Document id")),
    request_body = DocumentVersionInput,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "The document on its new current version", body = Envelope<LibraryDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn add_document_version(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
    Json(request): Json<DocumentVersionInput>,
) -> Result<(StatusCode, Json<Envelope<LibraryDocument>>), ApiError> {
    let caller = authorize(&state, &headers, "documents:manage").await?;
    let document_id = validate_uuid(&document_id)?;
    let version = validate_version(&request)?;

    let mut tx = state.pool.begin().await?;
    let (category, visibility, status, current_version) =
        lock_document_tx(&mut tx, &caller.center_id, &document_id).await?;
    if !can_edit(&status) {
        return Err(invalid_transition(
            "An archived document accepts no new versions.",
        ));
    }
    let next_version = current_version + 1;
    insert_version_tx(
        &mut tx,
        &caller.center_id,
        &document_id,
        next_version,
        &version,
        caller.authorized.user_id(),
    )
    .await?;
    sqlx::query(
        "UPDATE library_documents \
         SET current_version = $3, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&document_id)
    .bind(&caller.center_id)
    .bind(next_version)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &document_id,
        AuditEntry {
            action: "documents.version_added",
            category: &category,
            visibility: &visibility,
            status: &status,
            version_number: next_version,
        },
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_document(&state.pool, &caller, &document_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(updated)))
}

/// The two lifecycle moves a manager can make.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Transition {
    Publish,
    Archive,
}

/// Shared publish/archive move under the row lock.
async fn transition_document(
    state: &AppState,
    headers: &HeaderMap,
    document_id: &str,
    transition: Transition,
) -> Result<LibraryDocument, ApiError> {
    let caller = authorize(state, headers, "documents:manage").await?;
    let document_id = validate_uuid(document_id)?;

    let mut tx = state.pool.begin().await?;
    let (category, visibility, status, current_version) =
        lock_document_tx(&mut tx, &caller.center_id, &document_id).await?;
    let (next_status, action) = if transition == Transition::Publish {
        if !can_publish(&status) {
            return Err(invalid_transition(
                "Only a draft document can be published.",
            ));
        }
        ("published", "documents.document_published")
    } else {
        if !can_archive(&status) {
            return Err(invalid_transition("The document is already archived."));
        }
        ("archived", "documents.document_archived")
    };
    sqlx::query(
        "UPDATE library_documents \
         SET status = $3, \
             published_at = CASE WHEN $3 = 'published' \
                                 THEN now() \
                                 ELSE published_at END, \
             archived_at = CASE WHEN $3 = 'archived' \
                                THEN now() \
                                ELSE archived_at END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&document_id)
    .bind(&caller.center_id)
    .bind(next_status)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &document_id,
        AuditEntry {
            action,
            category: &category,
            visibility: &visibility,
            status: next_status,
            version_number: current_version,
        },
    )
    .await?;
    tx.commit().await?;

    fetch_document(&state.pool, &caller, &document_id).await
}

/// `POST /api/v1/documents/{id}/publish` — publishes a
/// draft to its visibility audience.
#[utoipa::path(
    post,
    path = "/api/v1/documents/{id}/publish",
    tag = "documents",
    description = "Publish a draft library document (phase 4, feature 43) so read-only callers whose role its visibility admits can read it. Only a draft can be published; a published or archived document answers 422 DOCUMENT_INVALID_TRANSITION, a missing or other-center document DOCUMENT_NOT_FOUND. Requires permission documents:manage (SUPER_ADMIN/ACADEMIC_MANAGER/TEACHER).",
    params(("id" = String, Path, description = "Document id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The published document", body = Envelope<LibraryDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn publish_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
) -> Result<Json<Envelope<LibraryDocument>>, ApiError> {
    let document = transition_document(&state, &headers, &document_id, Transition::Publish).await?;
    Ok(Envelope::ok(document))
}

/// `POST /api/v1/documents/{id}/archive` — archives a
/// draft or published document (terminal, no delete).
#[utoipa::path(
    post,
    path = "/api/v1/documents/{id}/archive",
    tag = "documents",
    description = "Archive a draft or published library document (phase 4, feature 43): it leaves every read-only view, managers keep its metadata and version history, and there is no hard delete. Archiving an archived document answers 422 DOCUMENT_INVALID_TRANSITION, a missing or other-center document DOCUMENT_NOT_FOUND. Requires permission documents:manage (SUPER_ADMIN/ACADEMIC_MANAGER/TEACHER).",
    params(("id" = String, Path, description = "Document id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The archived document", body = Envelope<LibraryDocument>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn archive_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(document_id): Path<String>,
) -> Result<Json<Envelope<LibraryDocument>>, ApiError> {
    let document = transition_document(&state, &headers, &document_id, Transition::Archive).await?;
    Ok(Envelope::ok(document))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version_input() -> DocumentVersionInput {
        DocumentVersionInput {
            change_note: Some("Bản đầu tiên".to_string()),
            file_name: Some("quy-che.pdf".to_string()),
            storage_ref: "documents/quy-che-v1.pdf".to_string(),
            checksum: None,
            content_type: Some("application/pdf".to_string()),
            size_bytes: Some(1024),
        }
    }

    fn create_request() -> CreateDocumentRequest {
        CreateDocumentRequest {
            title: "Quy chế đào tạo".to_string(),
            description: None,
            category: "policy".to_string(),
            visibility: "staff".to_string(),
            version: version_input(),
        }
    }

    #[test]
    fn create_validation_trims_and_accepts_every_choice() {
        let mut request = create_request();
        request.title = "  Quy chế đào tạo  ".to_string();
        let validated = validate_create(&request).expect("valid create");
        assert_eq!(validated.title, "Quy chế đào tạo");
        assert_eq!(validated.version.storage_ref, "documents/quy-che-v1.pdf");

        for category in CATEGORIES {
            let mut request = create_request();
            request.category = category.to_string();
            assert!(validate_create(&request).is_ok(), "{category}");
        }
        for visibility in VISIBILITIES {
            let mut request = create_request();
            request.visibility = visibility.to_string();
            assert!(validate_create(&request).is_ok(), "{visibility}");
        }
    }

    #[test]
    fn create_validation_rejects_bad_input() {
        let mut bad_category = create_request();
        bad_category.category = "finance".to_string();
        assert!(validate_create(&bad_category).is_err());

        let mut bad_visibility = create_request();
        bad_visibility.visibility = "public".to_string();
        assert!(validate_create(&bad_visibility).is_err());

        let mut blank_title = create_request();
        blank_title.title = "   ".to_string();
        assert!(validate_create(&blank_title).is_err());

        let mut long_title = create_request();
        long_title.title = "a".repeat(201);
        assert!(validate_create(&long_title).is_err());
    }

    #[test]
    fn version_validation_guards_the_reference() {
        // A plain URL and a storage key are both fine.
        let mut input = version_input();
        input.storage_ref = "https://files.example.com/quy-che.pdf".to_string();
        assert!(validate_version(&input).is_ok());
        // Credential-bearing references never land.
        input.storage_ref = "https://user:pass@files.example.com/quy-che.pdf".to_string();
        assert!(validate_version(&input).is_err());
        // Blank reference, negative size, bad checksum.
        let mut blank = version_input();
        blank.storage_ref = "  ".to_string();
        assert!(validate_version(&blank).is_err());
        let mut negative = version_input();
        negative.size_bytes = Some(-1);
        assert!(validate_version(&negative).is_err());
        let mut bad_checksum = version_input();
        bad_checksum.checksum = Some("not-hex".to_string());
        assert!(validate_version(&bad_checksum).is_err());
        // A SHA-256 digest is stored lowercased.
        let mut digest = version_input();
        digest.checksum = Some("A".repeat(64));
        let validated = validate_version(&digest).expect("digest");
        assert_eq!(validated.checksum, Some("a".repeat(64)));
    }

    #[test]
    fn update_validation_needs_a_field_and_can_clear_description() {
        let empty = UpdateDocumentRequest {
            title: None,
            description: None,
            category: None,
            visibility: None,
        };
        assert!(validate_update(&empty).is_err());

        let clear = UpdateDocumentRequest {
            title: None,
            description: Some(String::new()),
            category: None,
            visibility: None,
        };
        let validated = validate_update(&clear).expect("clear description");
        assert_eq!(validated.description, Some(None));

        let bad_visibility = UpdateDocumentRequest {
            title: None,
            description: None,
            category: None,
            visibility: Some("public".to_string()),
        };
        assert!(validate_update(&bad_visibility).is_err());
    }

    #[test]
    fn visibility_levels_follow_the_role_table() {
        // Students and parents read only their own level
        // plus everyone; never staff or teacher material.
        assert_eq!(visible_levels("STUDENT"), ["students", "everyone"]);
        assert_eq!(visible_levels("PARENT"), ["parents", "everyone"]);
        assert!(visible_levels("TEACHER").contains(&"teachers"));
        assert!(visible_levels("TA").contains(&"students"));
        assert!(!visible_levels("CLASS_COORDINATOR").contains(&"teachers"));
        assert!(visible_levels("CLASS_COORDINATOR").contains(&"parents"));
        assert_eq!(visible_levels("EXAMINER"), ["staff", "everyone"]);
        assert_eq!(visible_levels("CUSTOM_ROLE").len(), 0);
    }

    #[test]
    fn caller_levels_union_across_roles_in_order() {
        let roles = vec!["STUDENT".to_string(), "PARENT".to_string()];
        assert_eq!(caller_levels(&roles), ["students", "parents", "everyone"]);
        assert_eq!(caller_levels(&[]), Vec::<&str>::new());
        assert!(is_manager(&["TEACHER".to_string()]));
        assert!(!is_manager(&["TA".to_string(), "STUDENT".to_string()]));
    }

    #[test]
    fn lifecycle_moves_are_one_way() {
        assert!(can_publish("draft"));
        assert!(!can_publish("published"));
        assert!(!can_publish("archived"));
        assert!(can_archive("draft"));
        assert!(can_archive("published"));
        assert!(!can_archive("archived"));
        assert!(can_edit("draft"));
        assert!(can_edit("published"));
        assert!(!can_edit("archived"));
    }
}
