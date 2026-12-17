//! HTTP handlers for teacher groups and shared classes
//! (phase 9, feature 96, issue #168).
//!
//! A teacher group is a subject/department group inside the
//! caller's center. The creator becomes its first `owner`;
//! owners and `admin` members (or the academic manager)
//! invite colleagues and approve or reject join requests,
//! while any teacher of the center may discover groups and
//! send a join request. An invitation is accepted or
//! declined by the invitee only; a join request is approved
//! or rejected by a group owner/admin or the academic
//! manager, and the requester may withdraw it. The last
//! owner can neither leave nor be demoted or removed, so a
//! group never ends up ownerless.
//!
//! A shared class grants one colleague an in-class access
//! level on one class: `view` opens the class and its
//! assignment list, `grade` additionally opens the
//! submission sheet and grading (including rubric grading),
//! and `admin` additionally manages the shared teachers of
//! that class. The level is scoped to that class only and
//! never widens center-wide permissions: a shared `admin`
//! still cannot edit the class itself, publish grades or
//! reach other classes (recorded assumption for the owner).
//! Grants are made by the academic manager, the class main
//! teacher or an in-class `admin` holder, optionally
//! recorded as granted through a teacher group the recipient
//! belongs to.
//!
//! Leaving or being removed from a group soft-deletes only
//! the membership row. Classes, assignments, grades and
//! shared-class grants sourced from the group stay
//! untouched, so no class data is lost when a teacher
//! leaves. Deleting a group ends its memberships and
//! pending requests the same way and likewise keeps shared
//! grants. Cross-center records answer the same not-found
//! as missing ones (ADR-0011); `PLATFORM_ADMIN` receives
//! none of these permissions and `SUPER_ADMIN` reads only.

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

/// Roles that read groups and shared classes. `SUPER_ADMIN`
/// is oversight only, mirroring the question bank.
const READ_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "TEACHER"];
/// Roles that create groups, invite, approve and manage
/// shared teachers (the planned feature-96 roles).
const WRITE_ROLES: [&str; 2] = ["ACADEMIC_MANAGER", "TEACHER"];
/// The academic manager acts for the whole center.
const MANAGER_ROLES: [&str; 1] = ["ACADEMIC_MANAGER"];
/// Roles a group member or shared teacher must hold.
const MEMBER_ROLES: [&str; 2] = ["ACADEMIC_MANAGER", "TEACHER"];
/// Group membership roles, strongest first.
const GROUP_ROLES: [&str; 3] = ["owner", "admin", "member"];
/// In-class access levels, weakest to strongest.
const ACCESS_LEVELS: [&str; 3] = ["view", "grade", "admin"];

const MAX_GROUP_NAME_CHARS: usize = 120;
const MAX_DESCRIPTION_CHARS: usize = 1000;
const MAX_MESSAGE_CHARS: usize = 500;
const MAX_SEARCH_CHARS: usize = 200;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One teacher group of the caller's center, with the
/// caller's own membership and pending request (if any) so
/// the client can render join/leave state without extra
/// calls. `pendingRequestCount` is only populated for group
/// owners/admins and the academic manager.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TeacherGroup {
    pub id: String,
    pub subject_id: Option<String>,
    pub subject_name: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub member_count: i64,
    /// `owner`/`admin`/`member`, or null when not a member.
    pub my_role_in_group: Option<String>,
    /// `invite`/`join_request` while a request of the caller
    /// is pending, else null.
    pub my_pending_request_kind: Option<String>,
    pub pending_request_count: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Create one teacher group; the creator becomes its owner.
/// `subjectId` optionally binds the group to a subject of
/// the same center.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateTeacherGroupRequest {
    pub name: String,
    pub description: Option<String>,
    pub subject_id: Option<String>,
}

/// Partial group update; a null `description`/`subjectId`
/// clears the stored value, an omitted field keeps it.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateTeacherGroupRequest {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub subject_id: Option<Option<String>>,
}

/// Distinguishes an omitted field from an explicit null.
#[expect(
    clippy::option_option,
    reason = "tri-state PATCH field: absent vs explicit null vs value"
)]
fn double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::deserialize(deserializer)?))
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct TeacherGroupsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Free-text search over the group name.
    pub q: Option<String>,
    pub subject_id: Option<String>,
    /// True narrows the list to groups the caller belongs to.
    pub mine: Option<bool>,
}

/// One active member of a teacher group.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TeacherGroupMember {
    pub id: String,
    pub user_id: String,
    pub full_name: String,
    pub email: String,
    /// `owner`, `admin` or `member`.
    pub role_in_group: String,
    pub joined_at: String,
}

/// Change one member's role inside the group.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateGroupMemberRequest {
    /// `owner`, `admin` or `member`.
    pub role_in_group: String,
}

/// Invite one colleague of the same center to the group.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InviteToGroupRequest {
    pub user_id: String,
    pub message: Option<String>,
}

/// Ask to join the group (the caller joins as `member`
/// once approved).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct JoinGroupRequest {
    pub message: Option<String>,
}

/// One invitation or join request with its lifecycle state.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TeacherGroupRequest {
    pub id: String,
    pub group_id: String,
    pub group_name: String,
    /// The invitee (invite) or the requester (join request).
    pub user_id: String,
    pub user_name: String,
    /// `invite` or `join_request`.
    pub kind: String,
    /// `pending`, `accepted`, `approved`, `rejected` or
    /// `declined` (a withdrawn join request is `declined`).
    pub status: String,
    pub message: Option<String>,
    pub created_by_name: Option<String>,
    pub decided_by_name: Option<String>,
    pub decided_at: Option<String>,
    pub created_at: String,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct TeacherGroupRequestsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// With a group id: that group's requests (owner/admin
    /// or academic manager). Without: requests involving the
    /// caller (invitations to them, their join requests).
    pub group_id: Option<String>,
    /// Optional lifecycle filter, e.g. `pending`.
    pub status: Option<String>,
}

/// One colleague who can be invited or granted class access.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TeacherCandidate {
    pub user_id: String,
    pub full_name: String,
    pub email: String,
    pub roles: Vec<String>,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct TeacherCandidatesQuery {
    /// Free-text search over name and email.
    pub q: Option<String>,
}

/// One class the caller manages, teaches or is shared into.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SharedClass {
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub class_status: String,
    pub course_name: String,
    pub teacher_id: Option<String>,
    pub teacher_name: Option<String>,
    /// `manager`, `main_teacher` or `shared`.
    pub my_relation: String,
    /// `view`/`grade`/`admin` for a shared teacher, else null
    /// (managers and the main teacher need no grant).
    pub my_access_level: Option<String>,
    pub shared_teacher_count: i64,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct SharedClassesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Free-text search over the class code and name.
    pub q: Option<String>,
}

/// One colleague granted in-class access to a shared class.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SharedClassTeacher {
    pub id: String,
    pub user_id: String,
    pub full_name: String,
    pub email: String,
    /// `view`, `grade` or `admin`.
    pub access_level: String,
    /// Group the grant was made through, when recorded.
    pub group_id: Option<String>,
    pub group_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// A shared class with every granted colleague.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SharedClassDetail {
    #[serde(flatten)]
    pub shared_class: SharedClass,
    pub teachers: Vec<SharedClassTeacher>,
}

/// Grant (or update) one colleague's in-class access.
/// Granting again updates the level in place. `groupId`
/// optionally records the group the grant is made through;
/// the recipient must belong to that group.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GrantSharedTeacherRequest {
    pub user_id: String,
    /// `view`, `grade` or `admin`.
    pub access_level: String,
    pub group_id: Option<String>,
}

/// Change one granted colleague's in-class access level.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSharedTeacherRequest {
    /// `view`, `grade` or `admin`.
    pub access_level: String,
}

// ---------------------------------------------------------------------
// Errors and pure validation / decision logic
// ---------------------------------------------------------------------

fn group_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "TEACHER_GROUP_NOT_FOUND",
        "Teacher group not found in this center.",
    )
}

fn member_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "TEACHER_GROUP_MEMBER_NOT_FOUND",
        "This user is not an active member of the group.",
    )
}

fn request_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "TEACHER_GROUP_REQUEST_NOT_FOUND",
        "Invitation or join request not found in this center.",
    )
}

fn shared_class_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SHARED_CLASS_NOT_FOUND",
        "Class not found, or not shared with the caller.",
    )
}

fn shared_teacher_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SHARED_CLASS_TEACHER_NOT_FOUND",
        "This colleague holds no shared access to the class.",
    )
}

fn user_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "USER_NOT_FOUND",
        "Active teacher account not found in this center.",
    )
}

fn validate_group_name(raw: &str) -> Result<String, ApiError> {
    let name = raw.trim();
    if name.chars().count() < 2 || name.chars().count() > MAX_GROUP_NAME_CHARS {
        return Err(ApiError::validation("name must be 2-120 characters."));
    }
    Ok(name.to_string())
}

fn validate_optional_text(
    raw: Option<&str>,
    max_chars: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        None => Ok(None),
        Some(value) if value.chars().count() <= max_chars => Ok(Some(value.to_string())),
        Some(_) => Err(ApiError::validation(message)),
    }
}

fn validate_access_level(raw: &str) -> Result<String, ApiError> {
    let level = raw.trim();
    if ACCESS_LEVELS.contains(&level) {
        Ok(level.to_string())
    } else {
        Err(ApiError::validation(
            "accessLevel must be view, grade or admin.",
        ))
    }
}

fn validate_group_role(raw: &str) -> Result<String, ApiError> {
    let role = raw.trim();
    if GROUP_ROLES.contains(&role) {
        Ok(role.to_string())
    } else {
        Err(ApiError::validation(
            "roleInGroup must be owner, admin or member.",
        ))
    }
}

/// Rank of an in-class access level; unknown levels rank
/// below every real one so they grant nothing.
fn access_rank(level: Option<&str>) -> i32 {
    match level {
        Some("view") => 1,
        Some("grade") => 2,
        Some("admin") => 3,
        _ => 0,
    }
}

/// Whether `held` reaches at least the `required` level:
/// `grade` includes `view`, `admin` includes both.
fn access_at_least(held: Option<&str>, required: &str) -> bool {
    access_rank(held) >= access_rank(Some(required)) && access_rank(held) > 0
}

/// Who is acting on one invitation / join request.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RequestActor {
    /// The invitee (invite) or requester (join request).
    Subject,
    /// A group owner/admin or the academic manager.
    GroupAdmin,
    /// Anybody else.
    Other,
}

/// Lifecycle decision the caller asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RequestDecision {
    Accept,
    Decline,
    Approve,
    Reject,
}

/// Whether the decision is allowed for this request kind
/// and actor, and the status it lands in. Invitations are
/// accepted/declined by the invitee; join requests are
/// approved/rejected by a group admin and may be withdrawn
/// (declined) by the requester. Everything else is refused,
/// so an admin cannot accept an invitation on behalf of the
/// invitee and a requester cannot approve themselves.
fn decide_request(
    kind: &str,
    actor: RequestActor,
    decision: RequestDecision,
) -> Option<&'static str> {
    match (kind, actor, decision) {
        ("invite", RequestActor::Subject, RequestDecision::Accept) => Some("accepted"),
        ("invite" | "join_request", RequestActor::Subject, RequestDecision::Decline) => {
            Some("declined")
        }
        ("join_request", RequestActor::GroupAdmin, RequestDecision::Approve) => Some("approved"),
        ("join_request", RequestActor::GroupAdmin, RequestDecision::Reject) => Some("rejected"),
        _ => None,
    }
}

/// Whether removing or demoting this member would leave the
/// group without an owner.
fn is_last_owner(role_in_group: &str, owner_count: i64) -> bool {
    role_in_group == "owner" && owner_count <= 1
}

/// Whether the caller may manage group members/requests:
/// the academic manager for the whole center, else a group
/// owner or admin. A plain member never manages.
fn can_manage_group(roles: &[String], my_role_in_group: Option<&str>) -> bool {
    has_role(roles, &MANAGER_ROLES) || matches!(my_role_in_group, Some("owner" | "admin"))
}

/// Whether the caller may grant or revoke shared-class
/// access: the academic manager, the class main teacher, or
/// an in-class `admin` holder. `view`/`grade` never manage.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "main-teacher flag mirrors the class row; no second bool"
)]
fn can_manage_shared_class(
    roles: &[String],
    is_main_teacher: bool,
    my_access_level: Option<&str>,
) -> bool {
    has_role(roles, &MANAGER_ROLES) || is_main_teacher || access_at_least(my_access_level, "admin")
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

/// Requires the given permission, a center scope and one of
/// the allowed matrix roles, so a custom permission grant
/// alone never widens who reaches groups or shared classes.
async fn require_groups(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<(Authorized, String, Vec<String>), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_role(&roles, allowed_roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id, roles))
}

/// Writes one audit entry with metadata, in the same
/// transaction as the change it describes.
async fn audit_meta(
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

const GROUP_SELECT: &str = "SELECT g.id::text AS id, g.subject_id::text AS subject_id, \
     s.name AS subject_name, g.name, g.description, \
     (SELECT count(*) FROM teacher_group_members m \
      WHERE m.group_id = g.id AND m.deleted_at IS NULL) AS member_count, \
     (SELECT m.role_in_group FROM teacher_group_members m \
      WHERE m.group_id = g.id AND m.user_id = $2::uuid \
        AND m.deleted_at IS NULL) AS my_role_in_group, \
     (SELECT r.kind FROM teacher_group_requests r \
      WHERE r.group_id = g.id AND r.user_id = $2::uuid \
        AND r.status = 'pending' AND r.deleted_at IS NULL) \
         AS my_pending_request_kind, \
     (SELECT count(*) FROM teacher_group_requests r \
      WHERE r.group_id = g.id AND r.status = 'pending' \
        AND r.deleted_at IS NULL) AS pending_request_count, \
     u.full_name AS created_by_name, \
     g.created_at::text AS created_at, g.updated_at::text AS updated_at \
     FROM teacher_groups g \
     LEFT JOIN subjects s ON s.id = g.subject_id AND s.deleted_at IS NULL \
     LEFT JOIN users u ON u.id = g.created_by";

fn group_from_row(row: &sqlx::postgres::PgRow, roles: &[String]) -> Result<TeacherGroup, ApiError> {
    let my_role: Option<String> = row.try_get("my_role_in_group")?;
    let pending: i64 = row.try_get("pending_request_count")?;
    Ok(TeacherGroup {
        id: row.try_get("id")?,
        subject_id: row.try_get("subject_id")?,
        subject_name: row.try_get("subject_name")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        member_count: row.try_get("member_count")?,
        my_pending_request_kind: row.try_get("my_pending_request_kind")?,
        // Pending counts are management information; plain
        // members and outsiders see zero.
        pending_request_count: if can_manage_group(roles, my_role.as_deref()) {
            pending
        } else {
            0
        },
        my_role_in_group: my_role,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Loads one live group of the center in list shape. A
/// missing or other-center group answers
/// `TEACHER_GROUP_NOT_FOUND`.
async fn load_group(
    pool: &sqlx::PgPool,
    center_id: &str,
    caller_user_id: &str,
    roles: &[String],
    group_id: &str,
) -> Result<TeacherGroup, ApiError> {
    if uuid::Uuid::parse_str(group_id).is_err() {
        return Err(group_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{GROUP_SELECT} WHERE g.id = $1::uuid AND g.center_id = $3::uuid \
           AND g.deleted_at IS NULL"
    )))
    .bind(group_id)
    .bind(caller_user_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => group_from_row(&row, roles),
        None => Err(group_not_found()),
    }
}

/// Locks one live group row inside a write transaction and
/// returns the caller's membership role in it. Serializes
/// membership/request changes per group.
async fn lock_group(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    caller_user_id: &str,
    group_id: &str,
) -> Result<Option<String>, ApiError> {
    if uuid::Uuid::parse_str(group_id).is_err() {
        return Err(group_not_found());
    }
    let locked = sqlx::query_scalar::<_, String>(
        "SELECT id::text FROM teacher_groups \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(group_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    if locked.is_none() {
        return Err(group_not_found());
    }
    let my_role = sqlx::query_scalar::<_, String>(
        "SELECT role_in_group FROM teacher_group_members \
         WHERE group_id = $1::uuid AND user_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(group_id)
    .bind(caller_user_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(my_role)
}

/// Validates that a subject reference is a live subject of
/// the center; anything else is a validation error naming
/// the field, so a group never binds to another center's
/// subject.
async fn ensure_subject(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    subject_id: &str,
) -> Result<(), ApiError> {
    if uuid::Uuid::parse_str(subject_id).is_err() {
        return Err(ApiError::validation(
            "subjectId must be a subject of this center.",
        ));
    }
    let live = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM subjects \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL)",
    )
    .bind(subject_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    if !live {
        return Err(ApiError::validation(
            "subjectId must be a subject of this center.",
        ));
    }
    Ok(())
}

/// Validates that a user is an active teacher (or academic
/// manager) of the center. A missing, inactive, other-center
/// or wrong-role account answers the same `USER_NOT_FOUND`,
/// so membership never leaks across tenants.
async fn ensure_teacher_user(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    if uuid::Uuid::parse_str(user_id).is_err() {
        return Err(user_not_found());
    }
    let valid = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS( \
             SELECT 1 FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id \
             WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
               AND u.status = 'active' AND r.code = ANY($3))",
    )
    .bind(user_id)
    .bind(center_id)
    .bind(MEMBER_ROLES.as_slice())
    .fetch_one(&mut **tx)
    .await?;
    if !valid {
        return Err(user_not_found());
    }
    Ok(())
}

/// Refuses a live group already holding this name in the
/// center (case-insensitive), excluding `exclude_id`.
async fn ensure_group_name_free(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    name: &str,
    exclude_id: Option<&str>,
) -> Result<(), ApiError> {
    let taken = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM teacher_groups \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND lower(name) = lower($2) \
           AND ($3::uuid IS NULL OR id <> $3::uuid))",
    )
    .bind(center_id)
    .bind(name)
    .bind(exclude_id)
    .fetch_one(&mut **tx)
    .await?;
    if taken {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_GROUP_NAME_ALREADY_EXISTS",
            "A live teacher group already uses this name in the center.",
        ));
    }
    Ok(())
}

/// Adds one active membership; an existing live membership
/// answers `TEACHER_GROUP_MEMBER_ALREADY_EXISTS`.
async fn add_member(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    group_id: &str,
    user_id: &str,
    role_in_group: &str,
) -> Result<String, ApiError> {
    let existing = sqlx::query_scalar::<_, String>(
        "SELECT id::text FROM teacher_group_members \
         WHERE group_id = $1::uuid AND user_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await?;
    if existing.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_GROUP_MEMBER_ALREADY_EXISTS",
            "This user is already an active member of the group.",
        ));
    }
    let member_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO teacher_group_members \
             (center_id, group_id, user_id, role_in_group, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid, $5::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(group_id)
    .bind(user_id)
    .bind(role_in_group)
    .bind(actor_user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(member_id)
}

/// Creates one pending invitation/join request, refusing a
/// current member and a second pending request for the same
/// group and user.
async fn create_pending_request(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    group_id: &str,
    user_id: &str,
    kind: &str,
    message: Option<&str>,
) -> Result<String, ApiError> {
    let is_member = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM teacher_group_members \
         WHERE group_id = $1::uuid AND user_id = $2::uuid \
           AND deleted_at IS NULL)",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    if is_member {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_GROUP_MEMBER_ALREADY_EXISTS",
            "This user is already an active member of the group.",
        ));
    }
    let pending = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM teacher_group_requests \
         WHERE group_id = $1::uuid AND user_id = $2::uuid \
           AND status = 'pending' AND deleted_at IS NULL)",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    if pending {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_GROUP_REQUEST_ALREADY_PENDING",
            "A pending invitation or join request already exists for this user and group.",
        ));
    }
    let request_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO teacher_group_requests \
             (center_id, group_id, user_id, kind, message, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(group_id)
    .bind(user_id)
    .bind(kind)
    .bind(message)
    .bind(actor_user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(request_id)
}

const REQUEST_SELECT: &str = "SELECT r.id::text AS id, r.group_id::text AS group_id, \
     g.name AS group_name, r.user_id::text AS user_id, \
     u.full_name AS user_name, r.kind, r.status, r.message, \
     cu.full_name AS created_by_name, du.full_name AS decided_by_name, \
     r.decided_at::text AS decided_at, r.created_at::text AS created_at \
     FROM teacher_group_requests r \
     JOIN teacher_groups g ON g.id = r.group_id AND g.deleted_at IS NULL \
     JOIN users u ON u.id = r.user_id \
     LEFT JOIN users cu ON cu.id = r.created_by \
     LEFT JOIN users du ON du.id = r.decided_by";

fn request_from_row(row: &sqlx::postgres::PgRow) -> Result<TeacherGroupRequest, ApiError> {
    Ok(TeacherGroupRequest {
        id: row.try_get("id")?,
        group_id: row.try_get("group_id")?,
        group_name: row.try_get("group_name")?,
        user_id: row.try_get("user_id")?,
        user_name: row.try_get("user_name")?,
        kind: row.try_get("kind")?,
        status: row.try_get("status")?,
        message: row.try_get("message")?,
        created_by_name: row.try_get("created_by_name")?,
        decided_by_name: row.try_get("decided_by_name")?,
        decided_at: row.try_get("decided_at")?,
        created_at: row.try_get("created_at")?,
    })
}

async fn load_request(
    pool: &sqlx::PgPool,
    center_id: &str,
    request_id: &str,
) -> Result<TeacherGroupRequest, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{REQUEST_SELECT} WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL"
    )))
    .bind(request_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => request_from_row(&row),
        None => Err(request_not_found()),
    }
}

// ---------------------------------------------------------------------
// Teacher group endpoints
// ---------------------------------------------------------------------

#[utoipa::path(
    get,
    path = "/api/v1/teacher-groups",
    tag = "teacher-groups",
    description = "List teacher groups of the caller's center (discoverable so teachers can request to join), newest first, with member counts, the caller's membership role and pending request kind. Optional name search, subjectId filter and mine=true. Requires permission teacher-groups:read (SUPER_ADMIN/ACADEMIC_MANAGER/TEACHER).",
    params(TeacherGroupsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of teacher groups", body = Envelope<Vec<TeacherGroup>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_teacher_groups(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TeacherGroupsQuery>,
) -> Result<Json<Envelope<Vec<TeacherGroup>>>, ApiError> {
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "teacher-groups:read", &READ_ROLES).await?;
    let search = validate_optional_text(
        query.q.as_deref(),
        MAX_SEARCH_CHARS,
        "q must be at most 200 characters.",
    )?;
    let subject_id = match query.subject_id.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) if uuid::Uuid::parse_str(value).is_ok() => Some(value.to_string()),
        Some(_) => {
            return Ok(Envelope::paged(Vec::new(), page_meta(1, 20, 0)));
        }
    };
    let mine = query.mine.unwrap_or(false);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let filter = "WHERE g.center_id = $1::uuid AND g.deleted_at IS NULL \
         AND ($3::text IS NULL OR g.name ILIKE '%' || $3 || '%') \
         AND ($4::uuid IS NULL OR g.subject_id = $4::uuid) \
         AND (NOT $5 OR EXISTS( \
             SELECT 1 FROM teacher_group_members m \
             WHERE m.group_id = g.id AND m.user_id = $2::uuid \
               AND m.deleted_at IS NULL))";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM teacher_groups g {filter}"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(search.as_deref())
    .bind(subject_id.as_deref())
    .bind(mine)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{GROUP_SELECT} {filter} \
         ORDER BY g.created_at DESC, g.id LIMIT $6 OFFSET $7"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(search.as_deref())
    .bind(subject_id.as_deref())
    .bind(mine)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    // GROUP_SELECT binds $2 as the caller and the filter $1 as
    // the center; the count query above uses the same order.
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(group_from_row(row, &roles)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

#[utoipa::path(
    post,
    path = "/api/v1/teacher-groups",
    tag = "teacher-groups",
    description = "Create a teacher group in the caller's center; the creator becomes its first owner. Name is unique among live groups of the center (409 TEACHER_GROUP_NAME_ALREADY_EXISTS). Requires permission teacher-groups:create (ACADEMIC_MANAGER/TEACHER).",
    request_body = CreateTeacherGroupRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Created teacher group", body = Envelope<TeacherGroup>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_teacher_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateTeacherGroupRequest>,
) -> Result<Json<Envelope<TeacherGroup>>, ApiError> {
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "teacher-groups:create", &WRITE_ROLES).await?;
    let name = validate_group_name(&body.name)?;
    let description = validate_optional_text(
        body.description.as_deref(),
        MAX_DESCRIPTION_CHARS,
        "description must be at most 1000 characters.",
    )?;
    let subject_id = validate_optional_text(
        body.subject_id.as_deref(),
        64,
        "subjectId must be a subject of this center.",
    )?;
    let mut tx = state.pool.begin().await?;
    if let Some(subject_id) = subject_id.as_deref() {
        ensure_subject(&mut tx, &center_id, subject_id).await?;
    }
    ensure_group_name_free(&mut tx, &center_id, &name, None).await?;
    let group_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO teacher_groups \
             (center_id, subject_id, name, description, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5::uuid, $5::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(subject_id.as_deref())
    .bind(&name)
    .bind(description.as_deref())
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    add_member(
        &mut tx,
        &center_id,
        caller.user_id(),
        &group_id,
        caller.user_id(),
        "owner",
    )
    .await?;
    audit_meta(
        &mut tx,
        &center_id,
        caller.user_id(),
        "teacher_group.created",
        "teacher_groups",
        &group_id,
        serde_json::json!({ "name": name, "subjectId": subject_id }),
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_group(&state.pool, &center_id, caller.user_id(), &roles, &group_id).await?,
    ))
}

#[utoipa::path(
    put,
    path = "/api/v1/teacher-groups/{id}",
    tag = "teacher-groups",
    description = "Update a teacher group (partial; null clears description/subjectId). Group owner/admin or ACADEMIC_MANAGER only. Requires permission teacher-groups:create.",
    params(("id" = String, Path, description = "Teacher group id")),
    request_body = UpdateTeacherGroupRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated teacher group", body = Envelope<TeacherGroup>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_teacher_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(group_id): Path<String>,
    Json(body): Json<UpdateTeacherGroupRequest>,
) -> Result<Json<Envelope<TeacherGroup>>, ApiError> {
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "teacher-groups:create", &WRITE_ROLES).await?;
    let mut tx = state.pool.begin().await?;
    let my_role = lock_group(&mut tx, &center_id, caller.user_id(), &group_id).await?;
    if !can_manage_group(&roles, my_role.as_deref()) {
        return Err(permission_denied());
    }
    let current = sqlx::query(
        "SELECT name, description, subject_id::text AS subject_id \
         FROM teacher_groups WHERE id = $1::uuid",
    )
    .bind(&group_id)
    .fetch_one(&mut *tx)
    .await?;
    let name = match &body.name {
        Some(raw) => validate_group_name(raw)?,
        None => current.try_get("name")?,
    };
    let description = match &body.description {
        Some(value) => validate_optional_text(
            value.as_deref(),
            MAX_DESCRIPTION_CHARS,
            "description must be at most 1000 characters.",
        )?,
        None => current.try_get("description")?,
    };
    let subject_id = match &body.subject_id {
        Some(value) => validate_optional_text(
            value.as_deref(),
            64,
            "subjectId must be a subject of this center.",
        )?,
        None => current.try_get("subject_id")?,
    };
    if let Some(subject_id) = subject_id.as_deref() {
        ensure_subject(&mut tx, &center_id, subject_id).await?;
    }
    ensure_group_name_free(&mut tx, &center_id, &name, Some(&group_id)).await?;
    sqlx::query(
        "UPDATE teacher_groups \
         SET name = $3, description = $4, subject_id = $5::uuid, \
             updated_at = now(), updated_by = $6::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&group_id)
    .bind(&center_id)
    .bind(&name)
    .bind(description.as_deref())
    .bind(subject_id.as_deref())
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_meta(
        &mut tx,
        &center_id,
        caller.user_id(),
        "teacher_group.updated",
        "teacher_groups",
        &group_id,
        serde_json::json!({ "name": name }),
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_group(&state.pool, &center_id, caller.user_id(), &roles, &group_id).await?,
    ))
}

#[utoipa::path(
    delete,
    path = "/api/v1/teacher-groups/{id}",
    tag = "teacher-groups",
    description = "Soft-delete a teacher group (owner or ACADEMIC_MANAGER). Memberships and pending requests end with it; classes and shared-class grants sourced from the group are kept, so no class data is lost. Requires permission teacher-groups:create.",
    params(("id" = String, Path, description = "Teacher group id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Deleted teacher group", body = Envelope<TeacherGroup>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_teacher_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(group_id): Path<String>,
) -> Result<Json<Envelope<TeacherGroup>>, ApiError> {
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "teacher-groups:create", &WRITE_ROLES).await?;
    let before = load_group(&state.pool, &center_id, caller.user_id(), &roles, &group_id).await?;
    let mut tx = state.pool.begin().await?;
    let my_role = lock_group(&mut tx, &center_id, caller.user_id(), &group_id).await?;
    if !has_role(&roles, &MANAGER_ROLES) && my_role.as_deref() != Some("owner") {
        return Err(permission_denied());
    }
    for table in ["teacher_group_members", "teacher_group_requests"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET deleted_at = now(), \
                 deleted_by = $2::uuid, updated_at = now(), \
                 updated_by = $2::uuid \
             WHERE group_id = $1::uuid AND deleted_at IS NULL"
        )))
        .bind(&group_id)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE teacher_groups \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&group_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_meta(
        &mut tx,
        &center_id,
        caller.user_id(),
        "teacher_group.deleted",
        "teacher_groups",
        &group_id,
        serde_json::json!({ "name": before.name }),
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(before))
}

#[utoipa::path(
    get,
    path = "/api/v1/teacher-groups/{id}/members",
    tag = "teacher-groups",
    description = "List active members of a teacher group (members, ACADEMIC_MANAGER and SUPER_ADMIN oversight). Requires permission teacher-groups:read.",
    params(("id" = String, Path, description = "Teacher group id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Group members", body = Envelope<Vec<TeacherGroupMember>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_teacher_group_members(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(group_id): Path<String>,
) -> Result<Json<Envelope<Vec<TeacherGroupMember>>>, ApiError> {
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "teacher-groups:read", &READ_ROLES).await?;
    let group = load_group(&state.pool, &center_id, caller.user_id(), &roles, &group_id).await?;
    if group.my_role_in_group.is_none() && !has_role(&roles, &["SUPER_ADMIN", "ACADEMIC_MANAGER"]) {
        return Err(permission_denied());
    }
    let rows = sqlx::query(
        "SELECT m.id::text AS id, m.user_id::text AS user_id, \
             u.full_name, u.email, m.role_in_group, \
             m.joined_at::text AS joined_at \
         FROM teacher_group_members m \
         JOIN users u ON u.id = m.user_id \
         WHERE m.group_id = $1::uuid AND m.center_id = $2::uuid \
           AND m.deleted_at IS NULL \
         ORDER BY CASE m.role_in_group \
             WHEN 'owner' THEN 0 WHEN 'admin' THEN 1 ELSE 2 END, \
             lower(u.full_name), m.id",
    )
    .bind(&group_id)
    .bind(&center_id)
    .fetch_all(&state.pool)
    .await?;
    let mut members = Vec::with_capacity(rows.len());
    for row in &rows {
        members.push(TeacherGroupMember {
            id: row.try_get("id")?,
            user_id: row.try_get("user_id")?,
            full_name: row.try_get("full_name")?,
            email: row.try_get("email")?,
            role_in_group: row.try_get("role_in_group")?,
            joined_at: row.try_get("joined_at")?,
        });
    }
    Ok(Envelope::ok(members))
}

#[utoipa::path(
    put,
    path = "/api/v1/teacher-groups/{id}/members/{userId}",
    tag = "teacher-groups",
    description = "Change one member's role in the group (group owner or ACADEMIC_MANAGER; the last owner cannot be demoted, 409 TEACHER_GROUP_LAST_OWNER). Requires permission teacher-groups:approve.",
    params(("id" = String, Path, description = "Teacher group id"), ("userId" = String, Path, description = "Member user id")),
    request_body = UpdateGroupMemberRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated member", body = Envelope<TeacherGroupMember>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_teacher_group_member(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((group_id, user_id)): Path<(String, String)>,
    Json(body): Json<UpdateGroupMemberRequest>,
) -> Result<Json<Envelope<TeacherGroupMember>>, ApiError> {
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "teacher-groups:approve", &WRITE_ROLES).await?;
    let new_role = validate_group_role(&body.role_in_group)?;
    if uuid::Uuid::parse_str(&user_id).is_err() {
        return Err(member_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let my_role = lock_group(&mut tx, &center_id, caller.user_id(), &group_id).await?;
    if !has_role(&roles, &MANAGER_ROLES) && my_role.as_deref() != Some("owner") {
        return Err(permission_denied());
    }
    let target = sqlx::query(
        "SELECT m.id::text AS id, m.role_in_group, u.full_name, u.email, \
             m.joined_at::text AS joined_at, \
             (SELECT count(*) FROM teacher_group_members o \
              WHERE o.group_id = m.group_id AND o.role_in_group = 'owner' \
                AND o.deleted_at IS NULL) AS owner_count \
         FROM teacher_group_members m \
         JOIN users u ON u.id = m.user_id \
         WHERE m.group_id = $1::uuid AND m.user_id = $2::uuid \
           AND m.center_id = $3::uuid AND m.deleted_at IS NULL \
         FOR UPDATE OF m",
    )
    .bind(&group_id)
    .bind(&user_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(target) = target else {
        return Err(member_not_found());
    };
    let current_role: String = target.try_get("role_in_group")?;
    let owner_count: i64 = target.try_get("owner_count")?;
    if new_role != "owner" && is_last_owner(&current_role, owner_count) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_GROUP_LAST_OWNER",
            "The last owner cannot be demoted; promote another owner first.",
        ));
    }
    sqlx::query(
        "UPDATE teacher_group_members \
         SET role_in_group = $3, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE group_id = $1::uuid AND user_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&group_id)
    .bind(&user_id)
    .bind(&new_role)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_meta(
        &mut tx,
        &center_id,
        caller.user_id(),
        "teacher_group.member_role_changed",
        "teacher_group_members",
        &target.try_get::<String, _>("id")?,
        serde_json::json!({
            "groupId": group_id, "userId": user_id,
            "from": current_role, "to": new_role,
        }),
    )
    .await?;
    let member = TeacherGroupMember {
        id: target.try_get("id")?,
        user_id: user_id.clone(),
        full_name: target.try_get("full_name")?,
        email: target.try_get("email")?,
        role_in_group: new_role,
        joined_at: target.try_get("joined_at")?,
    };
    tx.commit().await?;
    Ok(Envelope::ok(member))
}

#[utoipa::path(
    delete,
    path = "/api/v1/teacher-groups/{id}/members/{userId}",
    tag = "teacher-groups",
    description = "Remove one member from the group, or leave it when userId is the caller. Owners/admins and ACADEMIC_MANAGER remove others (only an owner or the manager removes an owner); the last owner cannot leave or be removed (409 TEACHER_GROUP_LAST_OWNER). Class data and shared-class grants are kept. Requires permission teacher-groups:approve, or teacher-groups:read when leaving.",
    params(("id" = String, Path, description = "Teacher group id"), ("userId" = String, Path, description = "Member user id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Removed member", body = Envelope<TeacherGroupMember>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn remove_teacher_group_member(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((group_id, user_id)): Path<(String, String)>,
) -> Result<Json<Envelope<TeacherGroupMember>>, ApiError> {
    // Leaving needs only read; removing somebody else also
    // needs the approve permission, checked below once the
    // target is known to differ from the caller.
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "teacher-groups:read", &READ_ROLES).await?;
    if uuid::Uuid::parse_str(&user_id).is_err() {
        return Err(member_not_found());
    }
    let leaving = user_id == caller.user_id();
    if !leaving {
        rbac::require_permission(&state, &headers, "teacher-groups:approve").await?;
        if !has_role(&roles, &WRITE_ROLES) {
            return Err(permission_denied());
        }
    }
    let mut tx = state.pool.begin().await?;
    let my_role = lock_group(&mut tx, &center_id, caller.user_id(), &group_id).await?;
    let target = sqlx::query(
        "SELECT m.id::text AS id, m.role_in_group, u.full_name, u.email, \
             m.joined_at::text AS joined_at, \
             (SELECT count(*) FROM teacher_group_members o \
              WHERE o.group_id = m.group_id AND o.role_in_group = 'owner' \
                AND o.deleted_at IS NULL) AS owner_count \
         FROM teacher_group_members m \
         JOIN users u ON u.id = m.user_id \
         WHERE m.group_id = $1::uuid AND m.user_id = $2::uuid \
           AND m.center_id = $3::uuid AND m.deleted_at IS NULL \
         FOR UPDATE OF m",
    )
    .bind(&group_id)
    .bind(&user_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(target) = target else {
        return Err(member_not_found());
    };
    let target_role: String = target.try_get("role_in_group")?;
    let owner_count: i64 = target.try_get("owner_count")?;
    if !leaving {
        let manager = has_role(&roles, &MANAGER_ROLES);
        let allowed = manager
            || my_role.as_deref() == Some("owner")
            || (my_role.as_deref() == Some("admin") && target_role != "owner");
        if !allowed {
            return Err(permission_denied());
        }
    }
    if is_last_owner(&target_role, owner_count) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_GROUP_LAST_OWNER",
            "The last owner cannot leave or be removed; promote another owner or delete the group first.",
        ));
    }
    sqlx::query(
        "UPDATE teacher_group_members \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE group_id = $1::uuid AND user_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&group_id)
    .bind(&user_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_meta(
        &mut tx,
        &center_id,
        caller.user_id(),
        if leaving {
            "teacher_group.member_left"
        } else {
            "teacher_group.member_removed"
        },
        "teacher_group_members",
        &target.try_get::<String, _>("id")?,
        serde_json::json!({ "groupId": group_id, "userId": user_id }),
    )
    .await?;
    let member = TeacherGroupMember {
        id: target.try_get("id")?,
        user_id: user_id.clone(),
        full_name: target.try_get("full_name")?,
        email: target.try_get("email")?,
        role_in_group: target_role,
        joined_at: target.try_get("joined_at")?,
    };
    tx.commit().await?;
    Ok(Envelope::ok(member))
}

#[utoipa::path(
    post,
    path = "/api/v1/teacher-groups/{id}/invitations",
    tag = "teacher-groups",
    description = "Invite one active teacher of the same center to the group (group owner/admin or ACADEMIC_MANAGER). A current member answers 409 TEACHER_GROUP_MEMBER_ALREADY_EXISTS, a second pending request 409 TEACHER_GROUP_REQUEST_ALREADY_PENDING, an ineligible account 404 USER_NOT_FOUND. Requires permission teacher-groups:invite.",
    params(("id" = String, Path, description = "Teacher group id")),
    request_body = InviteToGroupRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Pending invitation", body = Envelope<TeacherGroupRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn invite_to_teacher_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(group_id): Path<String>,
    Json(body): Json<InviteToGroupRequest>,
) -> Result<Json<Envelope<TeacherGroupRequest>>, ApiError> {
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "teacher-groups:invite", &WRITE_ROLES).await?;
    let message = validate_optional_text(
        body.message.as_deref(),
        MAX_MESSAGE_CHARS,
        "message must be at most 500 characters.",
    )?;
    let mut tx = state.pool.begin().await?;
    let my_role = lock_group(&mut tx, &center_id, caller.user_id(), &group_id).await?;
    if !can_manage_group(&roles, my_role.as_deref()) {
        return Err(permission_denied());
    }
    ensure_teacher_user(&mut tx, &center_id, body.user_id.trim()).await?;
    let request_id = create_pending_request(
        &mut tx,
        &center_id,
        caller.user_id(),
        &group_id,
        body.user_id.trim(),
        "invite",
        message.as_deref(),
    )
    .await?;
    audit_meta(
        &mut tx,
        &center_id,
        caller.user_id(),
        "teacher_group.invited",
        "teacher_group_requests",
        &request_id,
        serde_json::json!({ "groupId": group_id, "userId": body.user_id.trim() }),
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_request(&state.pool, &center_id, &request_id).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/teacher-groups/{id}/join-requests",
    tag = "teacher-groups",
    description = "Ask to join a teacher group of the caller's center; an owner/admin or ACADEMIC_MANAGER then approves or rejects. Requires permission teacher-groups:read (ACADEMIC_MANAGER/TEACHER).",
    params(("id" = String, Path, description = "Teacher group id")),
    request_body = JoinGroupRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Pending join request", body = Envelope<TeacherGroupRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn request_join_teacher_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(group_id): Path<String>,
    Json(body): Json<JoinGroupRequest>,
) -> Result<Json<Envelope<TeacherGroupRequest>>, ApiError> {
    let (caller, center_id, _roles) =
        require_groups(&state, &headers, "teacher-groups:read", &WRITE_ROLES).await?;
    let message = validate_optional_text(
        body.message.as_deref(),
        MAX_MESSAGE_CHARS,
        "message must be at most 500 characters.",
    )?;
    let mut tx = state.pool.begin().await?;
    lock_group(&mut tx, &center_id, caller.user_id(), &group_id).await?;
    let request_id = create_pending_request(
        &mut tx,
        &center_id,
        caller.user_id(),
        &group_id,
        caller.user_id(),
        "join_request",
        message.as_deref(),
    )
    .await?;
    audit_meta(
        &mut tx,
        &center_id,
        caller.user_id(),
        "teacher_group.join_requested",
        "teacher_group_requests",
        &request_id,
        serde_json::json!({ "groupId": group_id }),
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_request(&state.pool, &center_id, &request_id).await?,
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/teacher-group-requests",
    tag = "teacher-groups",
    description = "List invitations and join requests. With groupId: that group's requests for its owners/admins or ACADEMIC_MANAGER. Without: requests involving the caller (invitations to them and their join requests). Optional status filter. Requires permission teacher-groups:read.",
    params(TeacherGroupRequestsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of requests", body = Envelope<Vec<TeacherGroupRequest>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_teacher_group_requests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TeacherGroupRequestsQuery>,
) -> Result<Json<Envelope<Vec<TeacherGroupRequest>>>, ApiError> {
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "teacher-groups:read", &READ_ROLES).await?;
    let status = match query.status.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value)
            if ["pending", "accepted", "approved", "rejected", "declined"].contains(&value) =>
        {
            Some(value.to_string())
        }
        Some(_) => {
            return Err(ApiError::validation(
                "status must be pending, accepted, approved, rejected or declined.",
            ));
        }
    };
    let group_id = match query.group_id.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) => {
            let group =
                load_group(&state.pool, &center_id, caller.user_id(), &roles, value).await?;
            if !can_manage_group(&roles, group.my_role_in_group.as_deref()) {
                return Err(permission_denied());
            }
            Some(value.to_string())
        }
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let filter = "WHERE r.center_id = $1::uuid AND r.deleted_at IS NULL \
         AND ($2::uuid IS NULL OR r.group_id = $2::uuid) \
         AND ($2::uuid IS NOT NULL OR r.user_id = $3::uuid) \
         AND ($4::text IS NULL OR r.status = $4)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM teacher_group_requests r \
         JOIN teacher_groups g ON g.id = r.group_id \
           AND g.deleted_at IS NULL {filter}"
    )))
    .bind(&center_id)
    .bind(group_id.as_deref())
    .bind(caller.user_id())
    .bind(status.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{REQUEST_SELECT} {filter} \
         ORDER BY r.created_at DESC, r.id LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(group_id.as_deref())
    .bind(caller.user_id())
    .bind(status.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(request_from_row(row)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

/// Shared implementation of accept/decline/approve/reject:
/// locks the request and its group, resolves the caller's
/// relation, applies the pure lifecycle rule, adds the
/// membership on accept/approve and audits the decision in
/// the same transaction. A decided request answers
/// `TEACHER_GROUP_REQUEST_NOT_PENDING`; an actor the rule
/// refuses answers `PERMISSION_DENIED` when they are the
/// subject or a group admin, and the same not-found as a
/// missing request otherwise.
async fn decide_teacher_group_request(
    state: &AppState,
    headers: &HeaderMap,
    request_id: &str,
    decision: RequestDecision,
) -> Result<TeacherGroupRequest, ApiError> {
    let permission = match decision {
        RequestDecision::Approve | RequestDecision::Reject => "teacher-groups:approve",
        RequestDecision::Accept | RequestDecision::Decline => "teacher-groups:read",
    };
    let (caller, center_id, roles) =
        require_groups(state, headers, permission, &WRITE_ROLES).await?;
    if uuid::Uuid::parse_str(request_id).is_err() {
        return Err(request_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let row = sqlx::query(
        "SELECT r.group_id::text AS group_id, \
             r.user_id::text AS user_id, r.kind, r.status \
         FROM teacher_group_requests r \
         JOIN teacher_groups g ON g.id = r.group_id \
           AND g.deleted_at IS NULL \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL \
         FOR UPDATE OF r",
    )
    .bind(request_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(request_not_found());
    };
    let group_id: String = row.try_get("group_id")?;
    let subject_user_id: String = row.try_get("user_id")?;
    let kind: String = row.try_get("kind")?;
    let status: String = row.try_get("status")?;
    let my_role = lock_group(&mut tx, &center_id, caller.user_id(), &group_id).await?;
    let actor = if caller.user_id() == subject_user_id {
        RequestActor::Subject
    } else if can_manage_group(&roles, my_role.as_deref()) {
        RequestActor::GroupAdmin
    } else {
        RequestActor::Other
    };
    // A group admin who is also the subject (invited by
    // another admin) still decides as the subject for
    // invitations and as an admin for join requests of
    // others; self-approval of a join request stays refused
    // because the subject relation wins above.
    let Some(new_status) = decide_request(&kind, actor, decision) else {
        return Err(if actor == RequestActor::Other {
            request_not_found()
        } else {
            permission_denied()
        });
    };
    if status != "pending" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TEACHER_GROUP_REQUEST_NOT_PENDING",
            "This invitation or join request was already decided.",
        ));
    }
    if matches!(new_status, "accepted" | "approved") {
        ensure_teacher_user(&mut tx, &center_id, &subject_user_id).await?;
        add_member(
            &mut tx,
            &center_id,
            caller.user_id(),
            &group_id,
            &subject_user_id,
            "member",
        )
        .await?;
    }
    sqlx::query(
        "UPDATE teacher_group_requests \
         SET status = $3, decided_by = $4::uuid, decided_at = now(), \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'pending' AND deleted_at IS NULL",
    )
    .bind(request_id)
    .bind(&center_id)
    .bind(new_status)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_meta(
        &mut tx,
        &center_id,
        caller.user_id(),
        match new_status {
            "accepted" => "teacher_group.invitation_accepted",
            "approved" => "teacher_group.join_approved",
            "rejected" => "teacher_group.join_rejected",
            _ => "teacher_group.request_declined",
        },
        "teacher_group_requests",
        request_id,
        serde_json::json!({
            "groupId": group_id, "userId": subject_user_id, "kind": kind,
        }),
    )
    .await?;
    tx.commit().await?;
    load_request(&state.pool, &center_id, request_id).await
}

#[utoipa::path(
    post,
    path = "/api/v1/teacher-group-requests/{id}/accept",
    tag = "teacher-groups",
    description = "Accept an invitation addressed to the caller and join the group as member. Requires permission teacher-groups:read.",
    params(("id" = String, Path, description = "Request id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Accepted invitation", body = Envelope<TeacherGroupRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn accept_teacher_group_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Json<Envelope<TeacherGroupRequest>>, ApiError> {
    Ok(Envelope::ok(
        decide_teacher_group_request(&state, &headers, &request_id, RequestDecision::Accept)
            .await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/teacher-group-requests/{id}/decline",
    tag = "teacher-groups",
    description = "Decline an invitation addressed to the caller, or withdraw the caller's own pending join request. Requires permission teacher-groups:read.",
    params(("id" = String, Path, description = "Request id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Declined or withdrawn request", body = Envelope<TeacherGroupRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn decline_teacher_group_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Json<Envelope<TeacherGroupRequest>>, ApiError> {
    Ok(Envelope::ok(
        decide_teacher_group_request(&state, &headers, &request_id, RequestDecision::Decline)
            .await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/teacher-group-requests/{id}/approve",
    tag = "teacher-groups",
    description = "Approve a pending join request (group owner/admin or ACADEMIC_MANAGER); the requester joins as member. Requires permission teacher-groups:approve.",
    params(("id" = String, Path, description = "Request id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Approved join request", body = Envelope<TeacherGroupRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn approve_teacher_group_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Json<Envelope<TeacherGroupRequest>>, ApiError> {
    Ok(Envelope::ok(
        decide_teacher_group_request(&state, &headers, &request_id, RequestDecision::Approve)
            .await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/teacher-group-requests/{id}/reject",
    tag = "teacher-groups",
    description = "Reject a pending join request (group owner/admin or ACADEMIC_MANAGER). Requires permission teacher-groups:approve.",
    params(("id" = String, Path, description = "Request id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Rejected join request", body = Envelope<TeacherGroupRequest>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn reject_teacher_group_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Json<Envelope<TeacherGroupRequest>>, ApiError> {
    Ok(Envelope::ok(
        decide_teacher_group_request(&state, &headers, &request_id, RequestDecision::Reject)
            .await?,
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/teacher-group-candidates",
    tag = "teacher-groups",
    description = "Active TEACHER/ACADEMIC_MANAGER accounts of the caller's center (excluding the caller) who can be invited to a group or granted shared-class access, searchable by name or email. Requires permission teacher-groups:read.",
    params(TeacherCandidatesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Candidate colleagues", body = Envelope<Vec<TeacherCandidate>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_teacher_candidates(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TeacherCandidatesQuery>,
) -> Result<Json<Envelope<Vec<TeacherCandidate>>>, ApiError> {
    let (caller, center_id, _roles) =
        require_groups(&state, &headers, "teacher-groups:read", &READ_ROLES).await?;
    let search = validate_optional_text(
        query.q.as_deref(),
        MAX_SEARCH_CHARS,
        "q must be at most 200 characters.",
    )?;
    let rows = sqlx::query(
        "SELECT u.id::text AS user_id, u.full_name, u.email, \
             array_agg(DISTINCT r.code) AS roles \
         FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id \
         WHERE u.center_id = $1::uuid AND u.status = 'active' \
           AND u.id <> $2::uuid AND r.code = ANY($4) \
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
    .bind(MEMBER_ROLES.as_slice())
    .fetch_all(&state.pool)
    .await?;
    let mut candidates = Vec::with_capacity(rows.len());
    for row in &rows {
        candidates.push(TeacherCandidate {
            user_id: row.try_get("user_id")?,
            full_name: row.try_get("full_name")?,
            email: row.try_get("email")?,
            roles: row.try_get("roles")?,
        });
    }
    Ok(Envelope::ok(candidates))
}

// ---------------------------------------------------------------------
// Shared class endpoints
// ---------------------------------------------------------------------

const SHARED_CLASS_SELECT: &str = "SELECT c.id::text AS class_id, c.code AS class_code, \
     c.name AS class_name, c.status AS class_status, \
     co.name AS course_name, c.teacher_id::text AS teacher_id, \
     t.full_name AS teacher_name, \
     (SELECT s.access_level FROM shared_class_teachers s \
      WHERE s.class_id = c.id AND s.user_id = $2::uuid \
        AND s.deleted_at IS NULL) AS my_access_level, \
     (SELECT count(*) FROM shared_class_teachers s \
      WHERE s.class_id = c.id AND s.deleted_at IS NULL) \
         AS shared_teacher_count \
     FROM classes c \
     JOIN courses co ON co.id = c.course_id \
     LEFT JOIN users t ON t.id = c.teacher_id";

fn shared_class_from_row(
    row: &sqlx::postgres::PgRow,
    caller_user_id: &str,
    roles: &[String],
) -> Result<SharedClass, ApiError> {
    let teacher_id: Option<String> = row.try_get("teacher_id")?;
    let my_access_level: Option<String> = row.try_get("my_access_level")?;
    let my_relation = if has_role(roles, &["SUPER_ADMIN", "ACADEMIC_MANAGER"]) {
        "manager"
    } else if teacher_id.as_deref() == Some(caller_user_id) {
        "main_teacher"
    } else {
        "shared"
    };
    Ok(SharedClass {
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        class_status: row.try_get("class_status")?,
        course_name: row.try_get("course_name")?,
        teacher_id,
        teacher_name: row.try_get("teacher_name")?,
        my_relation: my_relation.to_string(),
        my_access_level: if my_relation == "shared" {
            my_access_level
        } else {
            None
        },
        shared_teacher_count: row.try_get("shared_teacher_count")?,
    })
}

/// Loads one live class the caller manages, teaches or is
/// shared into. A class outside that scope (including
/// another center's) answers `SHARED_CLASS_NOT_FOUND`.
async fn load_shared_class(
    pool: &sqlx::PgPool,
    center_id: &str,
    caller_user_id: &str,
    roles: &[String],
    class_id: &str,
) -> Result<SharedClass, ApiError> {
    if uuid::Uuid::parse_str(class_id).is_err() {
        return Err(shared_class_not_found());
    }
    let manager = has_role(roles, &["SUPER_ADMIN", "ACADEMIC_MANAGER"]);
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SHARED_CLASS_SELECT} WHERE c.id = $1::uuid \
           AND c.center_id = $3::uuid AND c.deleted_at IS NULL \
           AND ($4 OR c.teacher_id = $2::uuid OR EXISTS( \
               SELECT 1 FROM shared_class_teachers s \
               WHERE s.class_id = c.id AND s.user_id = $2::uuid \
                 AND s.deleted_at IS NULL))"
    )))
    .bind(class_id)
    .bind(caller_user_id)
    .bind(center_id)
    .bind(manager)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => shared_class_from_row(&row, caller_user_id, roles),
        None => Err(shared_class_not_found()),
    }
}

async fn load_shared_teachers(
    pool: &sqlx::PgPool,
    center_id: &str,
    class_id: &str,
) -> Result<Vec<SharedClassTeacher>, ApiError> {
    let rows = sqlx::query(
        "SELECT s.id::text AS id, s.user_id::text AS user_id, \
             u.full_name, u.email, s.access_level, \
             s.group_id::text AS group_id, g.name AS group_name, \
             s.created_at::text AS created_at, \
             s.updated_at::text AS updated_at \
         FROM shared_class_teachers s \
         JOIN users u ON u.id = s.user_id \
         LEFT JOIN teacher_groups g \
           ON g.id = s.group_id AND g.deleted_at IS NULL \
         WHERE s.class_id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL \
         ORDER BY CASE s.access_level \
             WHEN 'admin' THEN 0 WHEN 'grade' THEN 1 ELSE 2 END, \
             lower(u.full_name), s.id",
    )
    .bind(class_id)
    .bind(center_id)
    .fetch_all(pool)
    .await?;
    let mut teachers = Vec::with_capacity(rows.len());
    for row in &rows {
        teachers.push(SharedClassTeacher {
            id: row.try_get("id")?,
            user_id: row.try_get("user_id")?,
            full_name: row.try_get("full_name")?,
            email: row.try_get("email")?,
            access_level: row.try_get("access_level")?,
            group_id: row.try_get("group_id")?,
            group_name: row.try_get("group_name")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        });
    }
    Ok(teachers)
}

/// Locks one live class inside a write transaction and
/// returns its main teacher id plus the caller's shared
/// access level, after checking the caller may manage its
/// shared teachers. A caller with no relation to the class
/// reads the same not-found as a missing class; a
/// `view`/`grade` holder is refused with
/// `PERMISSION_DENIED` because the class is known to them.
async fn lock_class_for_sharing(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    caller_user_id: &str,
    roles: &[String],
    class_id: &str,
) -> Result<Option<String>, ApiError> {
    if uuid::Uuid::parse_str(class_id).is_err() {
        return Err(shared_class_not_found());
    }
    let row = sqlx::query(
        "SELECT c.teacher_id::text AS teacher_id, \
             (SELECT s.access_level FROM shared_class_teachers s \
              WHERE s.class_id = c.id AND s.user_id = $3::uuid \
                AND s.deleted_at IS NULL) AS my_access_level \
         FROM classes c \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL \
         FOR UPDATE OF c",
    )
    .bind(class_id)
    .bind(center_id)
    .bind(caller_user_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Err(shared_class_not_found());
    };
    let teacher_id: Option<String> = row.try_get("teacher_id")?;
    let my_access_level: Option<String> = row.try_get("my_access_level")?;
    let is_main_teacher = teacher_id.as_deref() == Some(caller_user_id);
    if !can_manage_shared_class(roles, is_main_teacher, my_access_level.as_deref()) {
        return Err(if is_main_teacher || my_access_level.is_some() {
            permission_denied()
        } else {
            shared_class_not_found()
        });
    }
    Ok(teacher_id)
}

#[utoipa::path(
    get,
    path = "/api/v1/shared-classes",
    tag = "teacher-groups",
    description = "List classes the caller manages (SUPER_ADMIN/ACADEMIC_MANAGER: whole center), teaches as main teacher, or is shared into with an in-class access level (view/grade/admin). Optional code/name search. Requires permission shared-classes:read.",
    params(SharedClassesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of shared classes", body = Envelope<Vec<SharedClass>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_shared_classes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SharedClassesQuery>,
) -> Result<Json<Envelope<Vec<SharedClass>>>, ApiError> {
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "shared-classes:read", &READ_ROLES).await?;
    let search = validate_optional_text(
        query.q.as_deref(),
        MAX_SEARCH_CHARS,
        "q must be at most 200 characters.",
    )?;
    let manager = has_role(&roles, &["SUPER_ADMIN", "ACADEMIC_MANAGER"]);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let filter = "WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
         AND ($3::text IS NULL OR c.code ILIKE '%' || $3 || '%' \
              OR c.name ILIKE '%' || $3 || '%') \
         AND ($4 OR c.teacher_id = $2::uuid OR EXISTS( \
             SELECT 1 FROM shared_class_teachers s \
             WHERE s.class_id = c.id AND s.user_id = $2::uuid \
               AND s.deleted_at IS NULL))";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM classes c {filter}"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(search.as_deref())
    .bind(manager)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SHARED_CLASS_SELECT} {filter} \
         ORDER BY c.code, c.id LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(search.as_deref())
    .bind(manager)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(shared_class_from_row(row, caller.user_id(), &roles)?);
    }
    Ok(Envelope::paged(items, page_meta(page, per_page, total)))
}

#[utoipa::path(
    get,
    path = "/api/v1/shared-classes/{classId}",
    tag = "teacher-groups",
    description = "One shared class with every granted colleague and access level. Managers, the main teacher and shared teachers may read it; anybody else reads SHARED_CLASS_NOT_FOUND. Requires permission shared-classes:read.",
    params(("classId" = String, Path, description = "Class id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Shared class detail", body = Envelope<SharedClassDetail>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_shared_class(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
) -> Result<Json<Envelope<SharedClassDetail>>, ApiError> {
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "shared-classes:read", &READ_ROLES).await?;
    let shared_class =
        load_shared_class(&state.pool, &center_id, caller.user_id(), &roles, &class_id).await?;
    let teachers = load_shared_teachers(&state.pool, &center_id, &class_id).await?;
    Ok(Envelope::ok(SharedClassDetail {
        shared_class,
        teachers,
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/shared-classes/{classId}/teachers",
    tag = "teacher-groups",
    description = "Grant one colleague in-class access (view/grade/admin) to a class, or update the level when already granted. ACADEMIC_MANAGER, the class main teacher or an in-class admin holder only; view/grade never manage. Optional groupId records the teacher group the grant is made through (recipient must belong to it). The main teacher needs no grant (409 SHARED_CLASS_MAIN_TEACHER). Requires permission shared-classes:manage.",
    params(("classId" = String, Path, description = "Class id")),
    request_body = GrantSharedTeacherRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Granted shared teacher", body = Envelope<SharedClassTeacher>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn grant_shared_class_teacher(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
    Json(body): Json<GrantSharedTeacherRequest>,
) -> Result<Json<Envelope<SharedClassTeacher>>, ApiError> {
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "shared-classes:manage", &WRITE_ROLES).await?;
    let access_level = validate_access_level(&body.access_level)?;
    let user_id = body.user_id.trim();
    let group_id = validate_optional_text(body.group_id.as_deref(), 64, "groupId is invalid.")?;
    let mut tx = state.pool.begin().await?;
    let teacher_id =
        lock_class_for_sharing(&mut tx, &center_id, caller.user_id(), &roles, &class_id).await?;
    ensure_teacher_user(&mut tx, &center_id, user_id).await?;
    if teacher_id.as_deref() == Some(user_id) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "SHARED_CLASS_MAIN_TEACHER",
            "The main teacher already holds full access to the class and needs no shared grant.",
        ));
    }
    if let Some(group_id) = group_id.as_deref() {
        if uuid::Uuid::parse_str(group_id).is_err() {
            return Err(group_not_found());
        }
        let member = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS( \
                 SELECT 1 FROM teacher_group_members m \
                 JOIN teacher_groups g ON g.id = m.group_id \
                   AND g.deleted_at IS NULL \
                 WHERE m.group_id = $1::uuid AND m.user_id = $2::uuid \
                   AND m.center_id = $3::uuid \
                   AND m.deleted_at IS NULL)",
        )
        .bind(group_id)
        .bind(user_id)
        .bind(&center_id)
        .fetch_one(&mut *tx)
        .await?;
        if !member {
            return Err(member_not_found());
        }
    }
    let existing = sqlx::query_scalar::<_, String>(
        "SELECT id::text FROM shared_class_teachers \
         WHERE class_id = $1::uuid AND user_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&class_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let grant_id = match existing {
        Some(id) => {
            sqlx::query(
                "UPDATE shared_class_teachers \
                 SET access_level = $2, group_id = $3::uuid, \
                     updated_at = now(), updated_by = $4::uuid \
                 WHERE id = $1::uuid AND deleted_at IS NULL",
            )
            .bind(&id)
            .bind(&access_level)
            .bind(group_id.as_deref())
            .bind(caller.user_id())
            .execute(&mut *tx)
            .await?;
            id
        }
        None => {
            sqlx::query_scalar::<_, String>(
                "INSERT INTO shared_class_teachers \
                     (center_id, class_id, user_id, access_level, \
                      group_id, created_by, updated_by) \
                 VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid, \
                         $6::uuid, $6::uuid) \
                 RETURNING id::text",
            )
            .bind(&center_id)
            .bind(&class_id)
            .bind(user_id)
            .bind(&access_level)
            .bind(group_id.as_deref())
            .bind(caller.user_id())
            .fetch_one(&mut *tx)
            .await?
        }
    };
    audit_meta(
        &mut tx,
        &center_id,
        caller.user_id(),
        "shared_class.teacher_granted",
        "shared_class_teachers",
        &grant_id,
        serde_json::json!({
            "classId": class_id, "userId": user_id,
            "accessLevel": access_level, "groupId": group_id,
        }),
    )
    .await?;
    tx.commit().await?;
    let teachers = load_shared_teachers(&state.pool, &center_id, &class_id).await?;
    let granted = teachers
        .into_iter()
        .find(|teacher| teacher.user_id == user_id)
        .ok_or_else(shared_teacher_not_found)?;
    Ok(Envelope::ok(granted))
}

#[utoipa::path(
    put,
    path = "/api/v1/shared-classes/{classId}/teachers/{userId}",
    tag = "teacher-groups",
    description = "Change one granted colleague's in-class access level (view/grade/admin). ACADEMIC_MANAGER, the class main teacher or an in-class admin holder only. Requires permission shared-classes:manage.",
    params(("classId" = String, Path, description = "Class id"), ("userId" = String, Path, description = "Granted user id")),
    request_body = UpdateSharedTeacherRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated shared teacher", body = Envelope<SharedClassTeacher>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_shared_class_teacher(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((class_id, user_id)): Path<(String, String)>,
    Json(body): Json<UpdateSharedTeacherRequest>,
) -> Result<Json<Envelope<SharedClassTeacher>>, ApiError> {
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "shared-classes:manage", &WRITE_ROLES).await?;
    let access_level = validate_access_level(&body.access_level)?;
    if uuid::Uuid::parse_str(&user_id).is_err() {
        return Err(shared_teacher_not_found());
    }
    let mut tx = state.pool.begin().await?;
    lock_class_for_sharing(&mut tx, &center_id, caller.user_id(), &roles, &class_id).await?;
    let updated = sqlx::query(
        "UPDATE shared_class_teachers \
         SET access_level = $3, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE class_id = $1::uuid AND user_id = $2::uuid \
           AND center_id = $5::uuid AND deleted_at IS NULL \
         RETURNING id::text",
    )
    .bind(&class_id)
    .bind(&user_id)
    .bind(&access_level)
    .bind(caller.user_id())
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = updated else {
        return Err(shared_teacher_not_found());
    };
    let grant_id: String = row.try_get("id")?;
    audit_meta(
        &mut tx,
        &center_id,
        caller.user_id(),
        "shared_class.teacher_access_changed",
        "shared_class_teachers",
        &grant_id,
        serde_json::json!({
            "classId": class_id, "userId": user_id,
            "accessLevel": access_level,
        }),
    )
    .await?;
    tx.commit().await?;
    let teachers = load_shared_teachers(&state.pool, &center_id, &class_id).await?;
    let updated = teachers
        .into_iter()
        .find(|teacher| teacher.user_id == user_id)
        .ok_or_else(shared_teacher_not_found)?;
    Ok(Envelope::ok(updated))
}

#[utoipa::path(
    delete,
    path = "/api/v1/shared-classes/{classId}/teachers/{userId}",
    tag = "teacher-groups",
    description = "Revoke one colleague's shared access to a class (soft delete; grades they already gave stay). ACADEMIC_MANAGER, the class main teacher or an in-class admin holder only. Requires permission shared-classes:manage.",
    params(("classId" = String, Path, description = "Class id"), ("userId" = String, Path, description = "Granted user id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Revoked shared teacher", body = Envelope<SharedClassTeacher>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn revoke_shared_class_teacher(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((class_id, user_id)): Path<(String, String)>,
) -> Result<Json<Envelope<SharedClassTeacher>>, ApiError> {
    let (caller, center_id, roles) =
        require_groups(&state, &headers, "shared-classes:manage", &WRITE_ROLES).await?;
    if uuid::Uuid::parse_str(&user_id).is_err() {
        return Err(shared_teacher_not_found());
    }
    let before = load_shared_teachers(&state.pool, &center_id, &class_id)
        .await?
        .into_iter()
        .find(|teacher| teacher.user_id == user_id)
        .ok_or_else(shared_teacher_not_found)?;
    let mut tx = state.pool.begin().await?;
    lock_class_for_sharing(&mut tx, &center_id, caller.user_id(), &roles, &class_id).await?;
    let revoked = sqlx::query(
        "UPDATE shared_class_teachers \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE class_id = $1::uuid AND user_id = $2::uuid \
           AND center_id = $4::uuid AND deleted_at IS NULL",
    )
    .bind(&class_id)
    .bind(&user_id)
    .bind(caller.user_id())
    .bind(&center_id)
    .execute(&mut *tx)
    .await?;
    if revoked.rows_affected() != 1 {
        return Err(shared_teacher_not_found());
    }
    audit_meta(
        &mut tx,
        &center_id,
        caller.user_id(),
        "shared_class.teacher_revoked",
        "shared_class_teachers",
        &before.id,
        serde_json::json!({ "classId": class_id, "userId": user_id }),
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(before))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn invitation_is_decided_by_the_invitee_only() {
        use RequestActor::*;
        use RequestDecision::*;
        assert_eq!(decide_request("invite", Subject, Accept), Some("accepted"));
        assert_eq!(decide_request("invite", Subject, Decline), Some("declined"));
        // An admin cannot accept or decline on behalf of the
        // invitee, and approve/reject do not apply to invites.
        assert_eq!(decide_request("invite", GroupAdmin, Accept), None);
        assert_eq!(decide_request("invite", GroupAdmin, Decline), None);
        assert_eq!(decide_request("invite", GroupAdmin, Approve), None);
        assert_eq!(decide_request("invite", Subject, Approve), None);
        assert_eq!(decide_request("invite", Other, Accept), None);
    }

    #[test]
    fn join_request_is_approved_by_admins_and_withdrawn_by_requester() {
        use RequestActor::*;
        use RequestDecision::*;
        assert_eq!(
            decide_request("join_request", GroupAdmin, Approve),
            Some("approved")
        );
        assert_eq!(
            decide_request("join_request", GroupAdmin, Reject),
            Some("rejected")
        );
        assert_eq!(
            decide_request("join_request", Subject, Decline),
            Some("declined")
        );
        // No self-approval, no admin accepting a join request
        // through the invitation path, no outsider decisions.
        assert_eq!(decide_request("join_request", Subject, Approve), None);
        assert_eq!(decide_request("join_request", Subject, Reject), None);
        assert_eq!(decide_request("join_request", GroupAdmin, Accept), None);
        assert_eq!(decide_request("join_request", Other, Approve), None);
        assert_eq!(decide_request("bogus", GroupAdmin, Approve), None);
    }

    #[test]
    fn in_class_access_levels_are_ordered() {
        assert!(access_at_least(Some("view"), "view"));
        assert!(!access_at_least(Some("view"), "grade"));
        assert!(!access_at_least(Some("view"), "admin"));
        assert!(access_at_least(Some("grade"), "view"));
        assert!(access_at_least(Some("grade"), "grade"));
        assert!(!access_at_least(Some("grade"), "admin"));
        assert!(access_at_least(Some("admin"), "view"));
        assert!(access_at_least(Some("admin"), "grade"));
        assert!(access_at_least(Some("admin"), "admin"));
        assert!(!access_at_least(None, "view"));
        assert!(!access_at_least(Some("bogus"), "view"));
    }

    #[test]
    fn only_admin_level_manages_shared_teachers() {
        let teacher = roles(&["TEACHER"]);
        assert!(can_manage_shared_class(&teacher, true, None));
        assert!(can_manage_shared_class(&teacher, false, Some("admin")));
        assert!(!can_manage_shared_class(&teacher, false, Some("grade")));
        assert!(!can_manage_shared_class(&teacher, false, Some("view")));
        assert!(!can_manage_shared_class(&teacher, false, None));
        assert!(can_manage_shared_class(
            &roles(&["ACADEMIC_MANAGER"]),
            false,
            None
        ));
        // SUPER_ADMIN oversight never manages tenant classes.
        assert!(!can_manage_shared_class(
            &roles(&["SUPER_ADMIN"]),
            false,
            None
        ));
    }

    #[test]
    fn group_management_needs_owner_admin_or_manager() {
        let teacher = roles(&["TEACHER"]);
        assert!(can_manage_group(&teacher, Some("owner")));
        assert!(can_manage_group(&teacher, Some("admin")));
        assert!(!can_manage_group(&teacher, Some("member")));
        assert!(!can_manage_group(&teacher, None));
        assert!(can_manage_group(&roles(&["ACADEMIC_MANAGER"]), None));
        assert!(!can_manage_group(&roles(&["SUPER_ADMIN"]), None));
    }

    #[test]
    fn last_owner_is_protected() {
        assert!(is_last_owner("owner", 1));
        assert!(is_last_owner("owner", 0));
        assert!(!is_last_owner("owner", 2));
        assert!(!is_last_owner("admin", 1));
        assert!(!is_last_owner("member", 1));
    }

    #[test]
    fn validation_rejects_bad_names_levels_and_roles() {
        assert!(validate_group_name(" Tổ Toán ").is_ok());
        assert!(validate_group_name("x").is_err());
        assert!(validate_group_name(&"a".repeat(121)).is_err());
        assert_eq!(validate_access_level("grade").expect("level"), "grade");
        assert!(validate_access_level("edit").is_err());
        assert_eq!(validate_group_role("admin").expect("role"), "admin");
        assert!(validate_group_role("super").is_err());
        assert!(validate_optional_text(Some("  "), 10, "too long")
            .expect("blank clears")
            .is_none());
        assert!(validate_optional_text(Some("12345678901"), 10, "too long").is_err());
    }

    #[test]
    fn read_and_write_roles_match_the_matrix() {
        assert_eq!(READ_ROLES, ["SUPER_ADMIN", "ACADEMIC_MANAGER", "TEACHER"]);
        assert_eq!(WRITE_ROLES, ["ACADEMIC_MANAGER", "TEACHER"]);
        for excluded in ["TA", "EXAMINER", "CLASS_COORDINATOR", "STUDENT", "PARENT"] {
            assert!(!READ_ROLES.contains(&excluded), "{excluded} reads nothing");
            assert!(
                !WRITE_ROLES.contains(&excluded),
                "{excluded} writes nothing"
            );
        }
        assert!(!WRITE_ROLES.contains(&"SUPER_ADMIN"));
        assert!(!READ_ROLES.contains(&"PLATFORM_ADMIN"));
    }
}
