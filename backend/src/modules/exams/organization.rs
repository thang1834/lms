//! Folders, tags and sharing for the question bank and exams
//! (feature 95, issue #167, phase-7 supplement).
//!
//! Folders form one tree per kind (`question`, `quiz`,
//! `matrix`) inside the caller's center, at most
//! [`MAX_FOLDER_DEPTH`] levels deep; moving a folder under
//! itself or one of its descendants is refused, and a folder
//! that still holds child folders or items cannot be deleted
//! (items are never silently orphaned). Tags are center-wide
//! labels attached to questions, quizzes and matrix templates
//! through per-target link tables, so list endpoints can
//! filter by `folderId`/`tagId` while every reference keeps a
//! composite foreign key.
//!
//! A share grants one colleague of the same center `read`,
//! `use` (generate a paper) or `edit` access to a folder,
//! question, quiz or matrix template; a folder share also
//! covers the items directly inside that folder. Only the
//! owner (the item's author, or the academic manager for the
//! whole center) may share or revoke, and an `edit` share is
//! the only way a colleague may modify somebody else's item:
//! the update/delete handlers of the bank, quizzes and
//! matrices consult [`has_share_access`] before refusing a
//! non-owner. A `use` share lets the recipient generate a
//! preview paper from a quiz outside their classes, and a
//! `read` share lets a teacher read a shared quiz definition.
//! The bank and matrix lists already read center-wide for
//! staff (features 94/GĐ7), so `read` there records the grant
//! without narrowing the existing scope. Sharing across
//! centers is deliberately not opened: tenant isolation
//! (ADR-0011) holds absolutely in this slice, and opening it
//! needs an owner decision.
//!
//! Scope mirrors the earlier slices: the caller's `center_id`
//! scopes every row, platform accounts are refused, and a
//! record outside the caller's scope answers the same
//! not-found as a missing one.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::exams::handler::require_exams;
use crate::modules::teacher::handler::{audit_tx, has_role};

/// Roles that read folders, tags and shares of the center.
const ORGANIZATION_READ_ROLES: [&str; 4] =
    ["SUPER_ADMIN", "ACADEMIC_MANAGER", "TEACHER", "EXAMINER"];
/// Roles that write folders/tags, organize items and share.
/// `SUPER_ADMIN` is oversight only, mirroring the bank.
const ORGANIZATION_WRITE_ROLES: [&str; 3] = ["ACADEMIC_MANAGER", "TEACHER", "EXAMINER"];
/// Roles a share recipient must hold: colleagues who can use
/// the bank. Students/parents never receive answer keys.
const SHARE_RECIPIENT_ROLES: [&str; 3] = ["ACADEMIC_MANAGER", "TEACHER", "EXAMINER"];

/// Folder kinds, one tree each; the kind matches the item
/// type the folder holds.
pub(crate) const FOLDER_KINDS: [&str; 3] = ["question", "quiz", "matrix"];
/// Shareable target types: the three item types plus folders.
const TARGET_TYPES: [&str; 4] = ["folder", "question", "quiz", "matrix"];
/// Share access levels, weakest to strongest.
const ACCESS_LEVELS: [&str; 3] = ["read", "use", "edit"];

const MAX_FOLDER_DEPTH: usize = 5;
const MAX_FOLDER_NAME_CHARS: usize = 120;
const MAX_TAG_NAME_CHARS: usize = 60;
const MAX_TAGS_PER_ITEM: usize = 20;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One folder of a question/quiz/matrix tree. `depth` is
/// 1-based (a root folder is depth 1, at most 5).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BankFolder {
    pub id: String,
    /// `question`, `quiz` or `matrix`.
    pub kind: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub depth: i64,
    /// Live items filed directly in this folder.
    pub item_count: i64,
    /// Live child folders.
    pub child_count: i64,
    /// True when the caller created the folder.
    pub mine: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Create or fully replace one folder. The kind cannot change
/// on update; `parentId` null (or omitted) makes a root.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BankFolderRequest {
    /// `question`, `quiz` or `matrix`.
    pub kind: String,
    pub parent_id: Option<String>,
    pub name: String,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct BankFoldersQuery {
    /// Optional `question`, `quiz` or `matrix` tree filter.
    pub kind: Option<String>,
}

/// One center-wide tag label.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BankTag {
    pub id: String,
    pub name: String,
    /// Live items carrying this tag, all types combined.
    pub usage_count: i64,
    /// True when the caller created the tag.
    pub mine: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Tag summary embedded in bank question / quiz / matrix
/// payloads.
#[derive(Serialize, Deserialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BankTagSummary {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BankTagRequest {
    pub name: String,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct BankTagsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Free-text search over the tag name.
    pub q: Option<String>,
}

/// File one item into a folder and replace its tag set.
/// `folderId` null unfiles the item; `tagIds` is the complete
/// new set (at most 20).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BankOrganizationRequest {
    /// `question`, `quiz` or `matrix`.
    pub target_type: String,
    pub target_id: String,
    pub folder_id: Option<String>,
    #[serde(default)]
    pub tag_ids: Vec<String>,
}

/// The organization of one item after an update.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BankOrganization {
    pub target_type: String,
    pub target_id: String,
    pub folder_id: Option<String>,
    pub tags: Vec<BankTagSummary>,
}

/// One share grant to a colleague.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BankShare {
    pub id: String,
    /// `folder`, `question`, `quiz` or `matrix`.
    pub target_type: String,
    pub target_id: String,
    /// Human label of the shared target (folder/quiz/matrix
    /// name, question content excerpt).
    pub target_label: String,
    pub shared_with_user_id: String,
    pub shared_with_name: String,
    /// `read`, `use` (generate a paper) or `edit`.
    pub access_level: String,
    /// True when the caller created the share.
    pub mine: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Share one target with one colleague. Sharing again with
/// the same colleague updates the access level in place.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BankShareRequest {
    /// `folder`, `question`, `quiz` or `matrix`.
    pub target_type: String,
    pub target_id: String,
    pub shared_with_user_id: String,
    /// `read`, `use` or `edit`.
    pub access_level: String,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct BankSharesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional target filter, with `targetId`.
    pub target_type: Option<String>,
    pub target_id: Option<String>,
    /// True lists only shares granted to the caller.
    pub shared_with_me: Option<bool>,
}

/// One colleague a share can be granted to.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BankShareCandidate {
    pub user_id: String,
    pub full_name: String,
    pub email: String,
    pub roles: Vec<String>,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct BankShareCandidatesQuery {
    /// Free-text search over name and email.
    pub q: Option<String>,
}

// ---------------------------------------------------------------------
// Pure validation / tree logic
// ---------------------------------------------------------------------

fn folder_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "BANK_FOLDER_NOT_FOUND",
        "Question-bank folder not found.",
    )
}

fn tag_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "BANK_TAG_NOT_FOUND",
        "Question-bank tag not found.",
    )
}

fn share_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "BANK_SHARE_NOT_FOUND",
        "Question-bank share not found.",
    )
}

fn target_not_found(target_type: &str) -> ApiError {
    let (code, message) = match target_type {
        "folder" => ("BANK_FOLDER_NOT_FOUND", "Question-bank folder not found."),
        "quiz" => ("QUIZ_NOT_FOUND", "Quiz not found."),
        "matrix" => ("EXAM_MATRIX_NOT_FOUND", "Exam matrix template not found."),
        _ => ("BANK_QUESTION_NOT_FOUND", "Question bank entry not found."),
    };
    ApiError::new(StatusCode::NOT_FOUND, code, message)
}

/// Strength order of a share level; unknown levels rank below
/// every real grant so they never satisfy a check.
pub(crate) fn access_rank(level: &str) -> i64 {
    match level {
        "read" => 1,
        "use" => 2,
        "edit" => 3,
        _ => 0,
    }
}

/// Whether a granted level covers a needed level (`edit`
/// covers `use` covers `read`). The SQL grant check compares
/// the same ranks; this is the tested specification of that
/// ordering.
#[cfg(test)]
pub(crate) fn share_allows(granted: &str, needed: &str) -> bool {
    access_rank(granted) >= access_rank(needed) && access_rank(needed) > 0
}

fn validate_name(raw: &str, max_chars: usize, field: &'static str) -> Result<String, ApiError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > max_chars {
        return Err(ApiError::validation(field));
    }
    Ok(name.to_string())
}

fn validate_folder_request(request: &BankFolderRequest) -> Result<String, ApiError> {
    if !FOLDER_KINDS.contains(&request.kind.as_str()) {
        return Err(ApiError::validation(
            "kind must be question, quiz or matrix.",
        ));
    }
    validate_name(
        &request.name,
        MAX_FOLDER_NAME_CHARS,
        "name must be 1-120 characters.",
    )
}

/// Validates the tag id set of an organization update:
/// at most 20 distinct well-formed ids.
fn validate_tag_ids(tag_ids: &[String]) -> Result<Vec<String>, ApiError> {
    if tag_ids.len() > MAX_TAGS_PER_ITEM {
        return Err(ApiError::validation("tagIds must hold at most 20 tags."));
    }
    let mut seen: HashSet<&str> = HashSet::new();
    for tag_id in tag_ids {
        if uuid::Uuid::parse_str(tag_id).is_err() || !seen.insert(tag_id.as_str()) {
            return Err(ApiError::validation("tagIds must be distinct tag ids."));
        }
    }
    Ok(tag_ids.to_vec())
}

/// Depth (1-based) of every folder in one tree, from the
/// id -> parent map. A parent outside the map (soft-deleted
/// or another kind) counts as a root; a stored cycle cannot
/// loop forever because the walk is bounded by the map size.
fn folder_depths(parents: &HashMap<String, Option<String>>) -> HashMap<String, usize> {
    let mut depths = HashMap::with_capacity(parents.len());
    for id in parents.keys() {
        let mut depth = 1_usize;
        let mut current = parents.get(id).cloned().flatten();
        let mut steps = 0_usize;
        while let Some(parent) = current {
            if steps >= parents.len() || !parents.contains_key(&parent) {
                break;
            }
            depth += 1;
            steps += 1;
            current = parents.get(&parent).cloned().flatten();
        }
        depths.insert(id.clone(), depth);
    }
    depths
}

/// Height of the subtree under `root` (the root alone is 1),
/// so a move can check the deepest descendant stays within
/// the depth limit.
fn subtree_height(parents: &HashMap<String, Option<String>>, root: &str) -> usize {
    let mut height = 1_usize;
    let mut frontier: Vec<&str> = vec![root];
    let mut seen: HashSet<&str> = HashSet::from([root]);
    while !frontier.is_empty() {
        let children: Vec<&str> = parents
            .iter()
            .filter(|(id, parent)| {
                parent.as_deref().is_some_and(|p| frontier.contains(&p))
                    && !seen.contains(id.as_str())
            })
            .map(|(id, _)| id.as_str())
            .collect();
        if children.is_empty() {
            break;
        }
        height += 1;
        for child in &children {
            seen.insert(child);
        }
        frontier = children;
    }
    height
}

/// Checks placing `moving_id` (None when creating) under
/// `new_parent_id` in one tree: the parent must exist in the
/// tree, must not be the folder itself or one of its
/// descendants (cycle), and the deepest descendant must stay
/// within [`MAX_FOLDER_DEPTH`].
fn check_folder_placement(
    parents: &HashMap<String, Option<String>>,
    moving_id: Option<&str>,
    new_parent_id: Option<&str>,
) -> Result<(), ApiError> {
    let Some(parent_id) = new_parent_id else {
        return Ok(());
    };
    if !parents.contains_key(parent_id) {
        return Err(folder_not_found());
    }
    // Walk the new parent's ancestors: meeting the moving
    // folder means the parent sits inside its subtree.
    let mut current: Option<&str> = Some(parent_id);
    let mut steps = 0_usize;
    while let Some(id) = current {
        if moving_id == Some(id) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "BANK_FOLDER_CYCLE",
                "A folder cannot be moved into itself or its descendants.",
            ));
        }
        steps += 1;
        if steps > parents.len() {
            break;
        }
        current = parents.get(id).and_then(Option::as_deref);
    }
    let depths = folder_depths(parents);
    let parent_depth = depths.get(parent_id).copied().unwrap_or(1);
    let height = moving_id.map_or(1, |id| subtree_height(parents, id));
    if parent_depth + height > MAX_FOLDER_DEPTH {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "BANK_FOLDER_TOO_DEEP",
            "Folders may nest at most 5 levels deep.",
        ));
    }
    Ok(())
}

/// Whether a recipient role set may receive a share.
fn recipient_allowed(roles: &[String]) -> bool {
    has_role(roles, &SHARE_RECIPIENT_ROLES)
}

// ---------------------------------------------------------------------
// Scope helpers
// ---------------------------------------------------------------------

/// One resolved share/organization target inside the center.
struct TargetInfo {
    owner_id: Option<String>,
    label: String,
    folder_id: Option<String>,
}

/// Resolves a folder/question/quiz/matrix inside the center;
/// anything outside answers that target's not-found, so a
/// cross-tenant id reveals nothing.
async fn load_target(
    state: &AppState,
    center_id: &str,
    target_type: &str,
    target_id: &str,
) -> Result<TargetInfo, ApiError> {
    if uuid::Uuid::parse_str(target_id).is_err() {
        return Err(target_not_found(target_type));
    }
    let sql = match target_type {
        "folder" => {
            "SELECT created_by::text AS owner_id, name AS label, \
                    NULL::text AS folder_id \
             FROM bank_folders \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL"
        }
        "quiz" => {
            "SELECT created_by::text AS owner_id, title AS label, \
                    folder_id::text AS folder_id \
             FROM quizzes \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL"
        }
        "matrix" => {
            "SELECT created_by::text AS owner_id, name AS label, \
                    folder_id::text AS folder_id \
             FROM exam_matrix_templates \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL"
        }
        _ => {
            "SELECT created_by::text AS owner_id, \
                    left(content, 120) AS label, \
                    folder_id::text AS folder_id \
             FROM question_bank_questions \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL"
        }
    };
    let row = sqlx::query(sql)
        .bind(target_id)
        .bind(center_id)
        .fetch_optional(&state.pool)
        .await?;
    match row {
        Some(row) => Ok(TargetInfo {
            owner_id: row.try_get("owner_id")?,
            label: row.try_get("label")?,
            folder_id: row.try_get("folder_id")?,
        }),
        None => Err(target_not_found(target_type)),
    }
}

/// Whether the caller holds a live share of at least
/// `min_level` on the target itself or on the folder the
/// target is filed in. Used by the bank/quiz/matrix handlers
/// so an `edit`/`use`/`read` grant has real effect beyond
/// the authorship scope.
pub(crate) async fn has_share_access(
    state: &AppState,
    center_id: &str,
    user_id: &str,
    target_type: &str,
    target_id: &str,
    folder_id: Option<&str>,
    min_level: &str,
) -> Result<bool, ApiError> {
    let granted: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM bank_shares \
         WHERE center_id = $1::uuid \
           AND shared_with_user_id = $2::uuid \
           AND deleted_at IS NULL \
           AND (CASE access_level WHEN 'edit' THEN 3 \
                    WHEN 'use' THEN 2 ELSE 1 END) >= $6 \
           AND ((target_type = $3 AND target_id = $4::uuid) \
                OR ($5::uuid IS NOT NULL \
                    AND target_type = 'folder' \
                    AND target_id = $5::uuid)))",
    )
    .bind(center_id)
    .bind(user_id)
    .bind(target_type)
    .bind(target_id)
    .bind(folder_id)
    .bind(access_rank(min_level))
    .fetch_one(&state.pool)
    .await?;
    Ok(granted)
}

/// Manage scope for organizing/sharing one target: the
/// academic manager for the whole center, the owner, or (for
/// organizing only) an `edit` share holder. Sharing itself
/// never widens through a share: `allow_edit_share` is false
/// there, so a recipient cannot re-share somebody else's item.
struct ManageScope<'a> {
    center_id: &'a str,
    caller_id: &'a str,
    roles: &'a [String],
    target_type: &'a str,
    target_id: &'a str,
    allow_edit_share: bool,
}

async fn ensure_target_manage_scope(
    state: &AppState,
    scope: &ManageScope<'_>,
    target: &TargetInfo,
) -> Result<(), ApiError> {
    if has_role(scope.roles, &["ACADEMIC_MANAGER"])
        || target.owner_id.as_deref() == Some(scope.caller_id)
    {
        return Ok(());
    }
    if scope.allow_edit_share
        && has_share_access(
            state,
            scope.center_id,
            scope.caller_id,
            scope.target_type,
            scope.target_id,
            target.folder_id.as_deref(),
            "edit",
        )
        .await?
    {
        return Ok(());
    }
    Err(target_not_found(scope.target_type))
}

/// Loads the live folders of one kind as an id -> parent map
/// for cycle/depth checks.
async fn folder_parent_map(
    state: &AppState,
    center_id: &str,
    kind: &str,
) -> Result<HashMap<String, Option<String>>, ApiError> {
    let rows = sqlx::query(
        "SELECT id::text AS id, parent_id::text AS parent_id \
         FROM bank_folders \
         WHERE center_id = $1::uuid AND kind = $2 \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(kind)
    .fetch_all(&state.pool)
    .await?;
    let mut parents = HashMap::with_capacity(rows.len());
    for row in &rows {
        parents.insert(
            row.try_get::<String, _>("id")?,
            row.try_get::<Option<String>, _>("parent_id")?,
        );
    }
    Ok(parents)
}

/// Refuses a sibling folder with the same name (trimmed,
/// case-insensitive) so the tree stays unambiguous.
async fn ensure_folder_name_free(
    state: &AppState,
    center_id: &str,
    kind: &str,
    parent_id: Option<&str>,
    name: &str,
    exclude_id: Option<&str>,
) -> Result<(), ApiError> {
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM bank_folders \
         WHERE center_id = $1::uuid AND kind = $2 \
           AND deleted_at IS NULL \
           AND COALESCE(parent_id::text, '') = COALESCE($3, '') \
           AND lower(name) = lower($4) \
           AND ($5::uuid IS NULL OR id <> $5::uuid))",
    )
    .bind(center_id)
    .bind(kind)
    .bind(parent_id)
    .bind(name)
    .bind(exclude_id)
    .fetch_one(&state.pool)
    .await?;
    if taken {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "BANK_FOLDER_NAME_TAKEN",
            "A sibling folder already uses this name.",
        ));
    }
    Ok(())
}

const FOLDER_COLUMNS: &str = "f.id::text AS id, f.kind, \
     f.parent_id::text AS parent_id, f.name, \
     f.created_by::text AS created_by, \
     f.created_at::text AS created_at, \
     f.updated_at::text AS updated_at, \
     (SELECT count(*) FROM bank_folders c \
       WHERE c.parent_id = f.id AND c.deleted_at IS NULL) \
       AS child_count, \
     (CASE f.kind \
        WHEN 'question' THEN (SELECT count(*) \
            FROM question_bank_questions q \
            WHERE q.folder_id = f.id AND q.deleted_at IS NULL) \
        WHEN 'quiz' THEN (SELECT count(*) FROM quizzes z \
            WHERE z.folder_id = f.id AND z.deleted_at IS NULL) \
        ELSE (SELECT count(*) FROM exam_matrix_templates t \
            WHERE t.folder_id = f.id AND t.deleted_at IS NULL) \
      END) AS item_count";

fn folder_from_row(
    row: &sqlx::postgres::PgRow,
    caller_id: &str,
    depth: usize,
) -> Result<BankFolder, ApiError> {
    let created_by: Option<String> = row.try_get("created_by")?;
    Ok(BankFolder {
        id: row.try_get("id")?,
        kind: row.try_get("kind")?,
        parent_id: row.try_get("parent_id")?,
        name: row.try_get("name")?,
        depth: i64::try_from(depth).unwrap_or(1),
        item_count: row.try_get("item_count")?,
        child_count: row.try_get("child_count")?,
        mine: created_by.as_deref() == Some(caller_id),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_folder(
    state: &AppState,
    center_id: &str,
    folder_id: &str,
    caller_id: &str,
) -> Result<BankFolder, ApiError> {
    if uuid::Uuid::parse_str(folder_id).is_err() {
        return Err(folder_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FOLDER_COLUMNS} FROM bank_folders f \
         WHERE f.id = $1::uuid AND f.center_id = $2::uuid \
           AND f.deleted_at IS NULL"
    )))
    .bind(folder_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(folder_not_found());
    };
    let kind: String = row.try_get("kind")?;
    let parents = folder_parent_map(state, center_id, &kind).await?;
    let depth = folder_depths(&parents).get(folder_id).copied().unwrap_or(1);
    folder_from_row(&row, caller_id, depth)
}

// ---------------------------------------------------------------------
// Folder handlers
// ---------------------------------------------------------------------

#[utoipa::path(
    get,
    path = "/api/v1/bank-folders",
    tag = "exams",
    description = "List every live folder tree of the caller's center (optionally one kind: question/quiz/matrix), ordered by kind, depth then name, each with depth (1-5), direct item count and child count. The whole tree is returned so clients can render it; folders are center-wide organization, writes stay owner/manager scoped. Requires permission bank-organization:read (SUPER_ADMIN/ACADEMIC_MANAGER/TEACHER/EXAMINER).",
    params(BankFoldersQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Folder trees", body = Envelope<Vec<BankFolder>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_bank_folders(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BankFoldersQuery>,
) -> Result<Json<Envelope<Vec<BankFolder>>>, ApiError> {
    let (caller, center_id, _roles) = require_exams(
        &state,
        &headers,
        "bank-organization:read",
        &ORGANIZATION_READ_ROLES,
    )
    .await?;
    if let Some(kind) = query.kind.as_deref() {
        if !FOLDER_KINDS.contains(&kind) {
            return Err(ApiError::validation(
                "kind must be question, quiz or matrix.",
            ));
        }
    }
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FOLDER_COLUMNS} FROM bank_folders f \
         WHERE f.center_id = $1::uuid AND f.deleted_at IS NULL \
           AND ($2::text IS NULL OR f.kind = $2) \
         ORDER BY f.kind, lower(f.name), f.id"
    )))
    .bind(&center_id)
    .bind(query.kind.as_deref())
    .fetch_all(&state.pool)
    .await?;
    let mut parents_by_kind: HashMap<String, HashMap<String, Option<String>>> = HashMap::new();
    for row in &rows {
        let kind: String = row.try_get("kind")?;
        parents_by_kind.entry(kind).or_default().insert(
            row.try_get::<String, _>("id")?,
            row.try_get::<Option<String>, _>("parent_id")?,
        );
    }
    let depths_by_kind: HashMap<String, HashMap<String, usize>> = parents_by_kind
        .iter()
        .map(|(kind, parents)| (kind.clone(), folder_depths(parents)))
        .collect();
    let mut folders = Vec::with_capacity(rows.len());
    for row in &rows {
        let kind: String = row.try_get("kind")?;
        let id: String = row.try_get("id")?;
        let depth = depths_by_kind
            .get(&kind)
            .and_then(|depths| depths.get(&id))
            .copied()
            .unwrap_or(1);
        folders.push(folder_from_row(row, caller.user_id(), depth)?);
    }
    folders.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then(a.depth.cmp(&b.depth))
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(Envelope::ok(folders))
}

#[utoipa::path(
    post,
    path = "/api/v1/bank-folders",
    tag = "exams",
    description = "Create one folder in the question, quiz or matrix tree of the caller's center: name 1-120 characters, unique among live siblings (409 BANK_FOLDER_NAME_TAKEN), optional parentId of the same kind and center, at most 5 levels deep (422 BANK_FOLDER_TOO_DEEP). Requires permission bank-organization:write (ACADEMIC_MANAGER/TEACHER/EXAMINER).",
    request_body = BankFolderRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created folder", body = Envelope<BankFolder>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_bank_folder(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<BankFolderRequest>,
) -> Result<(StatusCode, Json<Envelope<BankFolder>>), ApiError> {
    let (caller, center_id, _roles) = require_exams(
        &state,
        &headers,
        "bank-organization:write",
        &ORGANIZATION_WRITE_ROLES,
    )
    .await?;
    let name = validate_folder_request(&body)?;
    let parent_id = body
        .parent_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let parents = folder_parent_map(&state, &center_id, &body.kind).await?;
    check_folder_placement(&parents, None, parent_id)?;
    ensure_folder_name_free(&state, &center_id, &body.kind, parent_id, &name, None).await?;
    let mut tx = state.pool.begin().await?;
    let folder_id: String = sqlx::query_scalar(
        "INSERT INTO bank_folders \
             (center_id, kind, parent_id, name, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3::uuid, $4, $5::uuid, $5::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&body.kind)
    .bind(parent_id)
    .bind(&name)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "bank_organization.folder_created",
        "bank_folder",
        &folder_id,
    )
    .await?;
    tx.commit().await?;
    let folder = load_folder(&state, &center_id, &folder_id, caller.user_id()).await?;
    Ok((StatusCode::CREATED, Envelope::ok(folder)))
}

#[utoipa::path(
    put,
    path = "/api/v1/bank-folders/{id}",
    tag = "exams",
    description = "Rename or move one folder (kind is immutable). Moving under itself or a descendant answers 422 BANK_FOLDER_CYCLE, past 5 levels 422 BANK_FOLDER_TOO_DEEP, a taken sibling name 409 BANK_FOLDER_NAME_TAKEN. ACADEMIC_MANAGER moves any folder of the center, TEACHER/EXAMINER their own or one shared with edit access; outside scope answers BANK_FOLDER_NOT_FOUND. Requires permission bank-organization:write.",
    params(("id" = String, Path, description = "Folder id")),
    request_body = BankFolderRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated folder", body = Envelope<BankFolder>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_bank_folder(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<BankFolderRequest>,
) -> Result<Json<Envelope<BankFolder>>, ApiError> {
    let (caller, center_id, roles) = require_exams(
        &state,
        &headers,
        "bank-organization:write",
        &ORGANIZATION_WRITE_ROLES,
    )
    .await?;
    let name = validate_folder_request(&body)?;
    let existing = load_folder(&state, &center_id, &id, caller.user_id()).await?;
    if existing.kind != body.kind {
        return Err(ApiError::validation("kind cannot change."));
    }
    let target = load_target(&state, &center_id, "folder", &id).await?;
    ensure_target_manage_scope(
        &state,
        &ManageScope {
            center_id: &center_id,
            caller_id: caller.user_id(),
            roles: &roles,
            target_type: "folder",
            target_id: &id,
            allow_edit_share: true,
        },
        &target,
    )
    .await?;
    let parent_id = body
        .parent_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let parents = folder_parent_map(&state, &center_id, &body.kind).await?;
    check_folder_placement(&parents, Some(&id), parent_id)?;
    ensure_folder_name_free(&state, &center_id, &body.kind, parent_id, &name, Some(&id)).await?;
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE bank_folders \
         SET parent_id = $3::uuid, name = $4, \
             updated_at = now(), updated_by = $5::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&id)
    .bind(&center_id)
    .bind(parent_id)
    .bind(&name)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "bank_organization.folder_updated",
        "bank_folder",
        &id,
    )
    .await?;
    tx.commit().await?;
    let folder = load_folder(&state, &center_id, &id, caller.user_id()).await?;
    Ok(Envelope::ok(folder))
}

#[utoipa::path(
    delete,
    path = "/api/v1/bank-folders/{id}",
    tag = "exams",
    description = "Soft-delete one empty folder and revoke its shares. A folder with child folders or filed items answers 422 BANK_FOLDER_NOT_EMPTY so nothing is silently orphaned. Same write scope as update. Requires permission bank-organization:write.",
    params(("id" = String, Path, description = "Folder id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Deleted folder", body = Envelope<BankFolder>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_bank_folder(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<BankFolder>>, ApiError> {
    let (caller, center_id, roles) = require_exams(
        &state,
        &headers,
        "bank-organization:write",
        &ORGANIZATION_WRITE_ROLES,
    )
    .await?;
    let existing = load_folder(&state, &center_id, &id, caller.user_id()).await?;
    let target = load_target(&state, &center_id, "folder", &id).await?;
    ensure_target_manage_scope(
        &state,
        &ManageScope {
            center_id: &center_id,
            caller_id: caller.user_id(),
            roles: &roles,
            target_type: "folder",
            target_id: &id,
            allow_edit_share: true,
        },
        &target,
    )
    .await?;
    if existing.child_count > 0 || existing.item_count > 0 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "BANK_FOLDER_NOT_EMPTY",
            "Move the child folders and items out before deleting this folder.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE bank_folders \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE bank_shares \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE target_type = 'folder' AND target_id = $1::uuid \
           AND center_id = $2::uuid AND deleted_at IS NULL",
    )
    .bind(&id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "bank_organization.folder_deleted",
        "bank_folder",
        &id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(existing))
}

// ---------------------------------------------------------------------
// Tag handlers
// ---------------------------------------------------------------------

const TAG_COLUMNS: &str = "t.id::text AS id, t.name, \
     t.created_by::text AS created_by, \
     t.created_at::text AS created_at, \
     t.updated_at::text AS updated_at, \
     ((SELECT count(*) FROM question_tag_links l \
        WHERE l.tag_id = t.id AND l.deleted_at IS NULL) \
      + (SELECT count(*) FROM quiz_tag_links l \
        WHERE l.tag_id = t.id AND l.deleted_at IS NULL) \
      + (SELECT count(*) FROM matrix_tag_links l \
        WHERE l.tag_id = t.id AND l.deleted_at IS NULL)) \
       AS usage_count";

fn tag_from_row(row: &sqlx::postgres::PgRow, caller_id: &str) -> Result<BankTag, ApiError> {
    let created_by: Option<String> = row.try_get("created_by")?;
    Ok(BankTag {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        usage_count: row.try_get("usage_count")?,
        mine: created_by.as_deref() == Some(caller_id),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_tag(
    state: &AppState,
    center_id: &str,
    tag_id: &str,
    caller_id: &str,
) -> Result<BankTag, ApiError> {
    if uuid::Uuid::parse_str(tag_id).is_err() {
        return Err(tag_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {TAG_COLUMNS} FROM bank_tags t \
         WHERE t.id = $1::uuid AND t.center_id = $2::uuid \
           AND t.deleted_at IS NULL"
    )))
    .bind(tag_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => tag_from_row(&row, caller_id),
        None => Err(tag_not_found()),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/bank-tags",
    tag = "exams",
    description = "List tags of the caller's center by name, paginated page/perPage (default 20, max 100), filtered by free-text q, each with its live usage count across questions, quizzes and matrices. Requires permission bank-organization:read (SUPER_ADMIN/ACADEMIC_MANAGER/TEACHER/EXAMINER).",
    params(BankTagsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of tags", body = Envelope<Vec<BankTag>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_bank_tags(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BankTagsQuery>,
) -> Result<Json<Envelope<Vec<BankTag>>>, ApiError> {
    let (caller, center_id, _roles) = require_exams(
        &state,
        &headers,
        "bank-organization:read",
        &ORGANIZATION_READ_ROLES,
    )
    .await?;
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM bank_tags t \
         WHERE t.center_id = $1::uuid AND t.deleted_at IS NULL \
           AND ($2::text IS NULL OR t.name ILIKE '%' || $2 || '%')",
    )
    .bind(&center_id)
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {TAG_COLUMNS} FROM bank_tags t \
         WHERE t.center_id = $1::uuid AND t.deleted_at IS NULL \
           AND ($2::text IS NULL OR t.name ILIKE '%' || $2 || '%') \
         ORDER BY lower(t.name), t.id \
         LIMIT $3 OFFSET $4"
    )))
    .bind(&center_id)
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut tags = Vec::with_capacity(rows.len());
    for row in &rows {
        tags.push(tag_from_row(row, caller.user_id())?);
    }
    Ok(Envelope::paged(tags, page_meta(page, per_page, total)))
}

#[utoipa::path(
    post,
    path = "/api/v1/bank-tags",
    tag = "exams",
    description = "Create one tag of the caller's center: name 1-60 characters, unique among live tags case-insensitively (409 BANK_TAG_NAME_TAKEN). Requires permission bank-organization:write (ACADEMIC_MANAGER/TEACHER/EXAMINER).",
    request_body = BankTagRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created tag", body = Envelope<BankTag>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_bank_tag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<BankTagRequest>,
) -> Result<(StatusCode, Json<Envelope<BankTag>>), ApiError> {
    let (caller, center_id, _roles) = require_exams(
        &state,
        &headers,
        "bank-organization:write",
        &ORGANIZATION_WRITE_ROLES,
    )
    .await?;
    let name = validate_name(
        &body.name,
        MAX_TAG_NAME_CHARS,
        "name must be 1-60 characters.",
    )?;
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM bank_tags \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND lower(name) = lower($2))",
    )
    .bind(&center_id)
    .bind(&name)
    .fetch_one(&state.pool)
    .await?;
    if taken {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "BANK_TAG_NAME_TAKEN",
            "A tag already uses this name.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    let tag_id: String = sqlx::query_scalar(
        "INSERT INTO bank_tags (center_id, name, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3::uuid, $3::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&name)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "bank_organization.tag_created",
        "bank_tag",
        &tag_id,
    )
    .await?;
    tx.commit().await?;
    let tag = load_tag(&state, &center_id, &tag_id, caller.user_id()).await?;
    Ok((StatusCode::CREATED, Envelope::ok(tag)))
}

#[utoipa::path(
    delete,
    path = "/api/v1/bank-tags/{id}",
    tag = "exams",
    description = "Soft-delete one tag and detach it from every item. ACADEMIC_MANAGER deletes any tag of the center, TEACHER/EXAMINER only their own; outside scope answers BANK_TAG_NOT_FOUND. Requires permission bank-organization:write.",
    params(("id" = String, Path, description = "Tag id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Deleted tag", body = Envelope<BankTag>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_bank_tag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<BankTag>>, ApiError> {
    let (caller, center_id, roles) = require_exams(
        &state,
        &headers,
        "bank-organization:write",
        &ORGANIZATION_WRITE_ROLES,
    )
    .await?;
    let existing = load_tag(&state, &center_id, &id, caller.user_id()).await?;
    if !has_role(&roles, &["ACADEMIC_MANAGER"]) && !existing.mine {
        return Err(tag_not_found());
    }
    let mut tx = state.pool.begin().await?;
    for table in ["question_tag_links", "quiz_tag_links", "matrix_tag_links"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} \
             SET deleted_at = now(), deleted_by = $3::uuid, \
                 updated_at = now(), updated_by = $3::uuid \
             WHERE tag_id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL"
        )))
        .bind(&id)
        .bind(&center_id)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE bank_tags \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "bank_organization.tag_deleted",
        "bank_tag",
        &id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(existing))
}

// ---------------------------------------------------------------------
// Organization (file + tag one item)
// ---------------------------------------------------------------------

/// Table names per item type: (item table, link table, link
/// item column). Fixed strings, never caller input.
fn item_tables(target_type: &str) -> (&'static str, &'static str, &'static str) {
    match target_type {
        "quiz" => ("quizzes", "quiz_tag_links", "quiz_id"),
        "matrix" => ("exam_matrix_templates", "matrix_tag_links", "template_id"),
        _ => (
            "question_bank_questions",
            "question_tag_links",
            "question_id",
        ),
    }
}

#[utoipa::path(
    put,
    path = "/api/v1/bank-organization",
    tag = "exams",
    description = "File one question, quiz or matrix template into a folder of the matching kind (folderId null unfiles it) and replace its tag set (at most 20 distinct tags of the center). ACADEMIC_MANAGER organizes any item, TEACHER/EXAMINER their own or one shared with edit access; a folder of another kind/center answers BANK_FOLDER_NOT_FOUND, an unknown tag BANK_TAG_NOT_FOUND, an item outside scope its own not-found. Requires permission bank-organization:write.",
    request_body = BankOrganizationRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Item organization", body = Envelope<BankOrganization>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_bank_organization(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<BankOrganizationRequest>,
) -> Result<Json<Envelope<BankOrganization>>, ApiError> {
    let (caller, center_id, roles) = require_exams(
        &state,
        &headers,
        "bank-organization:write",
        &ORGANIZATION_WRITE_ROLES,
    )
    .await?;
    if !FOLDER_KINDS.contains(&body.target_type.as_str()) {
        return Err(ApiError::validation(
            "targetType must be question, quiz or matrix.",
        ));
    }
    let tag_ids = validate_tag_ids(&body.tag_ids)?;
    let target = load_target(&state, &center_id, &body.target_type, &body.target_id).await?;
    ensure_target_manage_scope(
        &state,
        &ManageScope {
            center_id: &center_id,
            caller_id: caller.user_id(),
            roles: &roles,
            target_type: &body.target_type,
            target_id: &body.target_id,
            allow_edit_share: true,
        },
        &target,
    )
    .await?;
    let folder_id = body
        .folder_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(folder_id) = folder_id {
        if uuid::Uuid::parse_str(folder_id).is_err() {
            return Err(folder_not_found());
        }
        let folder_matches: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM bank_folders \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND kind = $3 AND deleted_at IS NULL)",
        )
        .bind(folder_id)
        .bind(&center_id)
        .bind(&body.target_type)
        .fetch_one(&state.pool)
        .await?;
        if !folder_matches {
            return Err(folder_not_found());
        }
    }
    // Every tag must be a live tag of the center; one unknown
    // id fails the whole update before anything is written.
    let tag_rows = sqlx::query(
        "SELECT id::text AS id, name FROM bank_tags \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND id::text = ANY($2) \
         ORDER BY lower(name)",
    )
    .bind(&center_id)
    .bind(&tag_ids)
    .fetch_all(&state.pool)
    .await?;
    if tag_rows.len() != tag_ids.len() {
        return Err(tag_not_found());
    }
    let mut tags = Vec::with_capacity(tag_rows.len());
    for row in &tag_rows {
        tags.push(BankTagSummary {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
        });
    }
    let (item_table, link_table, link_column) = item_tables(&body.target_type);
    let mut tx = state.pool.begin().await?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE {item_table} \
         SET folder_id = $3::uuid, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL"
    )))
    .bind(&body.target_id)
    .bind(&center_id)
    .bind(folder_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE {link_table} \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE {link_column} = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL"
    )))
    .bind(&body.target_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    for tag_id in &tag_ids {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO {link_table} \
                 (center_id, {link_column}, tag_id, \
                  created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $4::uuid)"
        )))
        .bind(&center_id)
        .bind(&body.target_id)
        .bind(tag_id)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "bank_organization.item_organized",
        match body.target_type.as_str() {
            "quiz" => "quiz",
            "matrix" => "exam_matrix_template",
            _ => "question_bank_question",
        },
        &body.target_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(BankOrganization {
        target_type: body.target_type,
        target_id: body.target_id,
        folder_id: folder_id.map(str::to_string),
        tags,
    }))
}

// ---------------------------------------------------------------------
// Share handlers
// ---------------------------------------------------------------------

const SHARE_COLUMNS: &str = "sh.id::text AS id, sh.target_type, \
     sh.target_id::text AS target_id, \
     sh.shared_with_user_id::text AS shared_with_user_id, \
     u.full_name AS shared_with_name, sh.access_level, \
     sh.created_by::text AS created_by, \
     sh.created_at::text AS created_at, \
     sh.updated_at::text AS updated_at";

fn share_from_row(
    row: &sqlx::postgres::PgRow,
    caller_id: &str,
    target_label: String,
) -> Result<BankShare, ApiError> {
    let created_by: Option<String> = row.try_get("created_by")?;
    Ok(BankShare {
        id: row.try_get("id")?,
        target_type: row.try_get("target_type")?,
        target_id: row.try_get("target_id")?,
        target_label,
        shared_with_user_id: row.try_get("shared_with_user_id")?,
        shared_with_name: row.try_get("shared_with_name")?,
        access_level: row.try_get("access_level")?,
        mine: created_by.as_deref() == Some(caller_id),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_share(
    state: &AppState,
    center_id: &str,
    share_id: &str,
    caller_id: &str,
) -> Result<BankShare, ApiError> {
    if uuid::Uuid::parse_str(share_id).is_err() {
        return Err(share_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SHARE_COLUMNS} FROM bank_shares sh \
         JOIN users u ON u.id = sh.shared_with_user_id \
         WHERE sh.id = $1::uuid AND sh.center_id = $2::uuid \
           AND sh.deleted_at IS NULL"
    )))
    .bind(share_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(share_not_found());
    };
    let target_type: String = row.try_get("target_type")?;
    let target_id: String = row.try_get("target_id")?;
    let label = load_target(state, center_id, &target_type, &target_id)
        .await
        .map_or_default(|target| target.label);
    share_from_row(&row, caller_id, label)
}

#[utoipa::path(
    get,
    path = "/api/v1/bank-shares",
    tag = "exams",
    description = "List shares of the caller's center, newest first, paginated page/perPage (default 20, max 100): shares the caller created or received (the academic manager sees all), optionally filtered by targetType/targetId, or only shares granted to the caller with sharedWithMe=true. Requires permission bank-organization:read (SUPER_ADMIN/ACADEMIC_MANAGER/TEACHER/EXAMINER).",
    params(BankSharesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of shares", body = Envelope<Vec<BankShare>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_bank_shares(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BankSharesQuery>,
) -> Result<Json<Envelope<Vec<BankShare>>>, ApiError> {
    let (caller, center_id, roles) = require_exams(
        &state,
        &headers,
        "bank-organization:read",
        &ORGANIZATION_READ_ROLES,
    )
    .await?;
    if let Some(target_type) = query.target_type.as_deref() {
        if !TARGET_TYPES.contains(&target_type) {
            return Err(ApiError::validation(
                "targetType must be folder, question, quiz or matrix.",
            ));
        }
    }
    let target_id = match query.target_id.as_deref() {
        Some(raw) if uuid::Uuid::parse_str(raw).is_ok() => Some(raw.to_string()),
        Some(_) => {
            let (_, per_page) = normalize_pagination(query.page, query.per_page);
            return Ok(Envelope::paged(Vec::new(), page_meta(1, per_page, 0)));
        }
        None => None,
    };
    let whole_center = has_role(&roles, &["ACADEMIC_MANAGER", "SUPER_ADMIN"]);
    let shared_with_me = query.shared_with_me.unwrap_or(false);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope_sql = "($4 OR sh.created_by = $3::uuid \
         OR sh.shared_with_user_id = $3::uuid) \
         AND (NOT $6 OR sh.shared_with_user_id = $3::uuid)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM bank_shares sh \
         WHERE sh.center_id = $1::uuid AND sh.deleted_at IS NULL \
           AND ($2::text IS NULL OR sh.target_type = $2) \
           AND {scope_sql} \
           AND ($5::uuid IS NULL OR sh.target_id = $5::uuid)"
    )))
    .bind(&center_id)
    .bind(query.target_type.as_deref())
    .bind(caller.user_id())
    .bind(whole_center)
    .bind(target_id.as_deref())
    .bind(shared_with_me)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SHARE_COLUMNS} FROM bank_shares sh \
         JOIN users u ON u.id = sh.shared_with_user_id \
         WHERE sh.center_id = $1::uuid AND sh.deleted_at IS NULL \
           AND ($2::text IS NULL OR sh.target_type = $2) \
           AND {scope_sql} \
           AND ($5::uuid IS NULL OR sh.target_id = $5::uuid) \
         ORDER BY sh.created_at DESC, sh.id DESC \
         LIMIT $7 OFFSET $8"
    )))
    .bind(&center_id)
    .bind(query.target_type.as_deref())
    .bind(caller.user_id())
    .bind(whole_center)
    .bind(target_id.as_deref())
    .bind(shared_with_me)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut shares = Vec::with_capacity(rows.len());
    for row in &rows {
        let target_type: String = row.try_get("target_type")?;
        let row_target_id: String = row.try_get("target_id")?;
        let label = load_target(&state, &center_id, &target_type, &row_target_id)
            .await
            .map_or_default(|target| target.label);
        shares.push(share_from_row(row, caller.user_id(), label)?);
    }
    Ok(Envelope::paged(shares, page_meta(page, per_page, total)))
}

#[utoipa::path(
    post,
    path = "/api/v1/bank-shares",
    tag = "exams",
    description = "Share one folder, question, quiz or matrix template with one colleague of the same center at read, use (generate a paper) or edit level; a folder share covers items filed directly in it, and sharing again with the same colleague updates the level. Only the owner or the academic manager may share (an edit recipient cannot re-share); the recipient must hold ACADEMIC_MANAGER/TEACHER/EXAMINER in the center and cannot be the caller. Cross-center sharing is not opened. Requires permission bank-organization:share.",
    request_body = BankShareRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created or updated share", body = Envelope<BankShare>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_bank_share(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<BankShareRequest>,
) -> Result<(StatusCode, Json<Envelope<BankShare>>), ApiError> {
    let (caller, center_id, roles) = require_exams(
        &state,
        &headers,
        "bank-organization:share",
        &ORGANIZATION_WRITE_ROLES,
    )
    .await?;
    if !TARGET_TYPES.contains(&body.target_type.as_str()) {
        return Err(ApiError::validation(
            "targetType must be folder, question, quiz or matrix.",
        ));
    }
    if !ACCESS_LEVELS.contains(&body.access_level.as_str()) {
        return Err(ApiError::validation(
            "accessLevel must be read, use or edit.",
        ));
    }
    if body.shared_with_user_id == caller.user_id() {
        return Err(ApiError::validation("You cannot share with yourself."));
    }
    let target = load_target(&state, &center_id, &body.target_type, &body.target_id).await?;
    ensure_target_manage_scope(
        &state,
        &ManageScope {
            center_id: &center_id,
            caller_id: caller.user_id(),
            roles: &roles,
            target_type: &body.target_type,
            target_id: &body.target_id,
            allow_edit_share: false,
        },
        &target,
    )
    .await?;
    if uuid::Uuid::parse_str(&body.shared_with_user_id).is_err() {
        return Err(ApiError::validation(
            "sharedWithUserId must be a colleague of the center.",
        ));
    }
    let recipient_roles: Vec<String> = sqlx::query_scalar(
        "SELECT r.code FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id \
         WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
           AND u.status = 'active'",
    )
    .bind(&body.shared_with_user_id)
    .bind(&center_id)
    .fetch_all(&state.pool)
    .await?;
    if !recipient_allowed(&recipient_roles) {
        return Err(ApiError::validation(
            "sharedWithUserId must be a colleague of the center.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    let existing_id: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM bank_shares \
         WHERE center_id = $1::uuid AND target_type = $2 \
           AND target_id = $3::uuid \
           AND shared_with_user_id = $4::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .bind(&body.target_type)
    .bind(&body.target_id)
    .bind(&body.shared_with_user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let share_id = if let Some(existing_id) = existing_id {
        sqlx::query(
            "UPDATE bank_shares \
             SET access_level = $2, updated_at = now(), \
                 updated_by = $3::uuid \
             WHERE id = $1::uuid AND deleted_at IS NULL",
        )
        .bind(&existing_id)
        .bind(&body.access_level)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
        existing_id
    } else {
        sqlx::query_scalar(
            "INSERT INTO bank_shares \
                 (center_id, target_type, target_id, \
                  shared_with_user_id, access_level, \
                  created_by, updated_by) \
             VALUES ($1::uuid, $2, $3::uuid, $4::uuid, $5, \
                     $6::uuid, $6::uuid) \
             RETURNING id::text",
        )
        .bind(&center_id)
        .bind(&body.target_type)
        .bind(&body.target_id)
        .bind(&body.shared_with_user_id)
        .bind(&body.access_level)
        .bind(caller.user_id())
        .fetch_one(&mut *tx)
        .await?
    };
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "bank_organization.share_granted",
        "bank_share",
        &share_id,
    )
    .await?;
    tx.commit().await?;
    let share = load_share(&state, &center_id, &share_id, caller.user_id()).await?;
    Ok((StatusCode::CREATED, Envelope::ok(share)))
}

#[utoipa::path(
    delete,
    path = "/api/v1/bank-shares/{id}",
    tag = "exams",
    description = "Revoke one share (soft-delete); the recipient loses the granted access immediately. Only the colleague who created the share or the academic manager may revoke; outside scope answers BANK_SHARE_NOT_FOUND. Requires permission bank-organization:share.",
    params(("id" = String, Path, description = "Share id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Revoked share", body = Envelope<BankShare>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_bank_share(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<BankShare>>, ApiError> {
    let (caller, center_id, roles) = require_exams(
        &state,
        &headers,
        "bank-organization:share",
        &ORGANIZATION_WRITE_ROLES,
    )
    .await?;
    let existing = load_share(&state, &center_id, &id, caller.user_id()).await?;
    if !has_role(&roles, &["ACADEMIC_MANAGER"]) && !existing.mine {
        return Err(share_not_found());
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE bank_shares \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "bank_organization.share_revoked",
        "bank_share",
        &id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(existing))
}

#[utoipa::path(
    get,
    path = "/api/v1/bank-share-candidates",
    tag = "exams",
    description = "List colleagues of the caller's center a share can be granted to (ACADEMIC_MANAGER/TEACHER/EXAMINER, excluding the caller), optionally filtered by free-text q over name/email, at most 100. Requires permission bank-organization:read.",
    params(BankShareCandidatesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Share candidates", body = Envelope<Vec<BankShareCandidate>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_bank_share_candidates(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BankShareCandidatesQuery>,
) -> Result<Json<Envelope<Vec<BankShareCandidate>>>, ApiError> {
    let (caller, center_id, _roles) = require_exams(
        &state,
        &headers,
        "bank-organization:read",
        &ORGANIZATION_READ_ROLES,
    )
    .await?;
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let rows = sqlx::query(
        "SELECT u.id::text AS user_id, u.full_name, u.email, \
                array_agg(DISTINCT r.code) AS roles \
         FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id \
         WHERE u.center_id = $1::uuid AND u.status = 'active' \
           AND u.id <> $2::uuid \
           AND r.code IN ('ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER') \
           AND ($3::text IS NULL \
                OR u.full_name ILIKE '%' || $3 || '%' \
                OR u.email ILIKE '%' || $3 || '%') \
         GROUP BY u.id, u.full_name, u.email \
         ORDER BY lower(u.full_name), u.id \
         LIMIT 100",
    )
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(search.as_deref())
    .fetch_all(&state.pool)
    .await?;
    let mut candidates = Vec::with_capacity(rows.len());
    for row in &rows {
        candidates.push(BankShareCandidate {
            user_id: row.try_get("user_id")?,
            full_name: row.try_get("full_name")?,
            email: row.try_get("email")?,
            roles: row.try_get("roles")?,
        });
    }
    Ok(Envelope::ok(candidates))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> HashMap<String, Option<String>> {
        HashMap::from([
            ("root".to_string(), None),
            ("a".to_string(), Some("root".to_string())),
            ("b".to_string(), Some("a".to_string())),
            ("c".to_string(), Some("b".to_string())),
            ("d".to_string(), Some("c".to_string())),
            ("other".to_string(), None),
        ])
    }

    #[test]
    fn folder_depths_count_from_the_root() {
        let depths = folder_depths(&tree());
        assert_eq!(depths["root"], 1);
        assert_eq!(depths["d"], 5);
        assert_eq!(subtree_height(&tree(), "a"), 4);
        assert_eq!(subtree_height(&tree(), "d"), 1);
    }

    #[test]
    fn placement_rejects_cycles_and_excess_depth() {
        let parents = tree();
        // Moving a folder under its own descendant is a cycle.
        assert!(check_folder_placement(&parents, Some("a"), Some("c")).is_err());
        assert!(check_folder_placement(&parents, Some("a"), Some("a")).is_err());
        // A new folder under the depth-5 leaf is too deep.
        assert!(check_folder_placement(&parents, None, Some("d")).is_err());
        // Moving the a-subtree (height 4) under "other" fits
        // exactly at depth 5; moving the whole root tree
        // (height 5) under "other" does not.
        assert!(check_folder_placement(&parents, Some("a"), Some("other")).is_ok());
        assert!(check_folder_placement(&parents, Some("root"), Some("other")).is_err());
        // Root placement and an unknown parent.
        assert!(check_folder_placement(&parents, Some("a"), None).is_ok());
        assert!(check_folder_placement(&parents, None, Some("missing")).is_err());
    }

    #[test]
    fn share_levels_are_ordered_read_use_edit() {
        assert!(share_allows("edit", "read"));
        assert!(share_allows("edit", "use"));
        assert!(share_allows("use", "read"));
        assert!(!share_allows("read", "use"));
        assert!(!share_allows("use", "edit"));
        assert!(!share_allows("bogus", "read"));
        assert!(!share_allows("edit", "bogus"));
    }

    #[test]
    fn tag_id_set_must_be_distinct_and_bounded() {
        let one = vec!["550e8400-e29b-41d4-a716-446655440000".to_string()];
        assert!(validate_tag_ids(&one).is_ok());
        assert!(validate_tag_ids(&[]).is_ok());
        let duplicate = vec![one[0].clone(), one[0].clone()];
        assert!(validate_tag_ids(&duplicate).is_err());
        assert!(validate_tag_ids(&["not-a-uuid".to_string()]).is_err());
        let too_many: Vec<String> = (0..21)
            .map(|index| format!("550e8400-e29b-41d4-a716-{index:012}"))
            .collect();
        assert!(validate_tag_ids(&too_many).is_err());
    }

    #[test]
    fn names_are_trimmed_and_bounded() {
        assert_eq!(
            validate_name("  Chương 1  ", 120, "name").expect("valid name"),
            "Chương 1"
        );
        assert!(validate_name("   ", 120, "name").is_err());
        assert!(validate_name(&"x".repeat(61), 60, "name").is_err());
    }

    #[test]
    fn only_bank_colleagues_can_receive_shares() {
        assert!(recipient_allowed(&["TEACHER".to_string()]));
        assert!(recipient_allowed(&[
            "STUDENT".to_string(),
            "EXAMINER".to_string()
        ]));
        assert!(!recipient_allowed(&["STUDENT".to_string()]));
        assert!(!recipient_allowed(&[]));
    }
}
