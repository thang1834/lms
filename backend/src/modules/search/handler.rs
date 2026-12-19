//! HTTP handler for global search & quick actions
//! (phase 1, feature 61): `GET /api/v1/search` searches
//! the record types registered below and returns hits
//! grouped by type, each with a navigation path for the
//! web/desktop/mobile command palette (Ctrl/Cmd+K).
//!
//! Registered types: `student`, `parent`, `staff`,
//! `class`, `course`, `subject`, `assignment` and
//! `invoice`. Class sessions are not registered yet
//! (they carry no stable title of their own; the class
//! hit is the navigation target), and a new record type
//! joins search by registering here, per
//! platform-rules.md section 2.1.
//!
//! Privacy and scope (section 2.2): every query filters
//! by the caller's `center_id` and by role scope inside
//! the query, so out-of-scope records never appear, not
//! even as a count. Managers
//! (`SUPER_ADMIN`/`ACADEMIC_MANAGER`/`CLASS_COORDINATOR`) see
//! every type center-wide. TEACHER/TA see students of
//! classes they teach/assist, staff names, their own
//! classes and those classes' assignments. STUDENT sees
//! their enrolled classes, published courses, active
//! subjects, published assignments of enrolled classes
//! and their own invoices. PARENT sees linked children,
//! those children's classes/assignments/invoices and the
//! published catalog. EXAMINER sees only the published
//! catalog (courses/subjects). Nobody searches parents
//! except managers, and invoices stay with managers,
//! the owning student and linked parents. This per-role
//! grant is an assumption pending the owner's word.
//!
//! Contact data: email is matched and shown (masked)
//! only for managers; other roles match people by name
//! only and never receive an email. Phone numbers are
//! not stored on users yet, so phone search waits for
//! that column. The keyword is never logged or audited
//! (it may contain a person's name, section 2.2).
//!
//! Anti-scan: the folded keyword must be 2-100
//! characters, `limit` is per group (default 5, clamped
//! 1-10), LIKE wildcards in the keyword are escaped,
//! and the whole search runs in one read transaction
//! with a 2-second statement timeout. A dedicated
//! per-user rate limit is still owed (platform-rules
//! section 6); the auth limiter does not cover this
//! authenticated read.
//!
//! Matching is diacritic-insensitive: the query is
//! folded in Rust and stored text through the
//! `search_fold` SQL function (migration 0072), with
//! trigram indexes on the folded expressions. Ranking:
//! exact code/name first, then name prefix, then
//! substring; active records before archived ones.

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Record types registered for global search, in the
/// order groups are returned.
const SEARCH_TYPES: [&str; 8] = [
    "student",
    "parent",
    "staff",
    "class",
    "course",
    "subject",
    "assignment",
    "invoice",
];
/// Roles that search every type center-wide.
const MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Every center role may use search; the handler
/// narrows types and rows per role. `PLATFORM_ADMIN` is
/// absent on purpose (tenant business data).
const SEARCH_ROLES: [&str; 8] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "EXAMINER",
    "STUDENT",
    "PARENT",
];
/// Staff role codes behind the `staff` type.
const STAFF_ROLES: [&str; 6] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "EXAMINER",
];
/// Folded keyword length bounds (anti-scan).
const MIN_QUERY_CHARS: usize = 2;
const MAX_QUERY_CHARS: usize = 100;
/// Per-group result bounds (anti-scan).
const DEFAULT_LIMIT: i64 = 5;
const MAX_LIMIT: i64 = 10;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Global search query: `q` is required, `types` is a
/// comma-separated subset of the registered types, and
/// `limit` caps each group (default 5, max 10).
#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct GlobalSearchQuery {
    pub q: Option<String>,
    pub types: Option<String>,
    pub limit: Option<i64>,
}

/// One search hit: enough to render a palette row and
/// navigate, never sensitive fields.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub id: String,
    /// One of `student`, `parent`, `staff`, `class`,
    /// `course`, `subject`, `assignment`, `invoice`.
    #[serde(rename = "type")]
    pub hit_type: String,
    pub title: String,
    /// Secondary line (code, status, masked email for
    /// managers); may be empty.
    pub subtitle: String,
    /// In-app navigation path for the caller's role.
    pub path: String,
}

/// Hits of one record type. `hasMore` says the group
/// was truncated at the per-group limit; no total
/// match count is returned.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SearchGroup {
    #[serde(rename = "type")]
    pub group_type: String,
    pub items: Vec<SearchHit>,
    pub has_more: bool,
}

/// Grouped global search result. Groups the caller may
/// not see are absent entirely, as are empty groups.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GlobalSearchResult {
    pub query: String,
    pub groups: Vec<SearchGroup>,
    /// Hits actually returned across all groups.
    pub total_returned: i64,
}

// ---------------------------------------------------------------------
// Pure helpers (unit-tested without a database)
// ---------------------------------------------------------------------

/// Folds text for matching: lower-case, strip
/// Vietnamese diacritics (precomposed) and combining
/// marks. Mirrors the `search_fold` SQL function
/// (migration 0072); keep the mapping in sync.
fn fold(input: &str) -> String {
    let mut folded = String::with_capacity(input.len());
    for ch in input.chars() {
        for lower in ch.to_lowercase() {
            // Combining diacritical marks (decomposed
            // input) carry no base letter of their own.
            if ('\u{0300}'..='\u{036f}').contains(&lower) {
                continue;
            }
            folded.push(match lower {
                'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ấ'
                | 'ầ' | 'ẩ' | 'ẫ' | 'ậ' => 'a',
                'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' => {
                    'e'
                }
                'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' => 'i',
                'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ớ'
                | 'ờ' | 'ở' | 'ỡ' | 'ợ' => 'o',
                'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' => {
                    'u'
                }
                'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
                'đ' => 'd',
                other => other,
            });
        }
    }
    folded
}

/// Escapes LIKE wildcards so a keyword can never widen
/// the match (`%`, `_` and the escape character itself
/// match literally, with `ESCAPE '\'` in the query).
fn escape_like(folded: &str) -> String {
    let mut escaped = String::with_capacity(folded.len());
    for ch in folded.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// Masks an email for search subtitles: first character
/// of the local part plus the domain (`a***@example.vn`).
fn mask_email(email: &str) -> String {
    match email.split_once('@') {
        Some((local, domain)) if !local.is_empty() && !domain.is_empty() => {
            let first = local.chars().next().unwrap_or('*');
            format!("{first}***@{domain}")
        }
        _ => "***".to_string(),
    }
}

/// Percent-encodes a query-string value (unreserved
/// characters pass through).
fn encode_query_value(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(char::from(byte));
            }
            _ => {
                use std::fmt::Write as _;
                let _ = write!(encoded, "%{byte:02X}");
            }
        }
    }
    encoded
}

/// Which record types a role set may search at all.
/// Row scope is narrowed further inside each query.
fn allowed_types(roles: &[String]) -> Vec<&'static str> {
    let has = |code: &str| roles.iter().any(|role| role == code);
    if MANAGER_ROLES.iter().any(|role| has(role)) {
        return SEARCH_TYPES.to_vec();
    }
    let mut allowed: Vec<&'static str> = Vec::new();
    if has("TEACHER") || has("TA") {
        allowed.extend([
            "student",
            "staff",
            "class",
            "course",
            "subject",
            "assignment",
        ]);
    }
    if has("STUDENT") {
        allowed.extend(["class", "course", "subject", "assignment", "invoice"]);
    }
    if has("PARENT") {
        allowed.extend([
            "student",
            "class",
            "course",
            "subject",
            "assignment",
            "invoice",
        ]);
    }
    if has("EXAMINER") {
        allowed.extend(["course", "subject"]);
    }
    SEARCH_TYPES
        .iter()
        .copied()
        .filter(|search_type| allowed.contains(search_type))
        .collect()
}

/// Validated search parameters.
struct ValidatedQuery {
    keyword: String,
    folded: String,
    types: Vec<&'static str>,
    limit: i64,
}

/// Validates and normalizes the query parameters.
fn validate_query(query: GlobalSearchQuery) -> Result<ValidatedQuery, ApiError> {
    let raw = query.q.unwrap_or_default();
    let keyword = raw.trim().to_string();
    let folded = fold(&keyword);
    let folded_chars = folded.chars().count();
    if !(MIN_QUERY_CHARS..=MAX_QUERY_CHARS).contains(&folded_chars) {
        return Err(ApiError::validation(
            "q must be 2-100 characters after trimming.",
        ));
    }
    let requested: Vec<&'static str> = match query.types.as_deref() {
        None => SEARCH_TYPES.to_vec(),
        Some(raw_types) => {
            let mut parsed: Vec<&'static str> = Vec::new();
            for part in raw_types.split(',') {
                let part = part.trim();
                if part.is_empty() {
                    continue;
                }
                let Some(search_type) = SEARCH_TYPES.iter().copied().find(|t| *t == part) else {
                    return Err(ApiError::validation(
                        "types must be a comma-separated subset of student, parent, staff, \
                         class, course, subject, assignment, invoice.",
                    ));
                };
                if !parsed.contains(&search_type) {
                    parsed.push(search_type);
                }
            }
            if parsed.is_empty() {
                SEARCH_TYPES.to_vec()
            } else {
                // Keep registry order whatever the client sent.
                SEARCH_TYPES
                    .iter()
                    .copied()
                    .filter(|t| parsed.contains(t))
                    .collect()
            }
        }
    };
    let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    Ok(ValidatedQuery {
        keyword,
        folded,
        types: requested,
        limit,
    })
}

/// Vietnamese subtitle label for a role code.
fn role_label(code: &str) -> &str {
    match code {
        "SUPER_ADMIN" => "Quản trị trung tâm",
        "ACADEMIC_MANAGER" => "Quản lý đào tạo",
        "CLASS_COORDINATOR" => "Chuyên viên vận hành lớp",
        "TEACHER" => "Giáo viên",
        "TA" => "Trợ giảng",
        "EXAMINER" => "Giám khảo",
        "STUDENT" => "Học viên",
        "PARENT" => "Phụ huynh",
        _ => "Nhân sự",
    }
}

/// Vietnamese subtitle label for a class status.
fn class_status_label(status: &str) -> &str {
    match status {
        "planned" => "Sắp khai giảng",
        "ongoing" => "Đang học",
        "completed" => "Đã kết thúc",
        "cancelled" => "Đã huỷ",
        _ => status,
    }
}

/// Vietnamese subtitle label for an invoice status.
fn invoice_status_label(status: &str) -> &str {
    match status {
        "unpaid" => "Chưa thanh toán",
        "partially_paid" => "Đã thanh toán một phần",
        "paid" => "Đã thanh toán",
        "void" => "Đã huỷ",
        _ => status,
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

struct Caller {
    authorized: Authorized,
    center_id: String,
    roles: Vec<String>,
}

impl Caller {
    fn has_role(&self, code: &str) -> bool {
        self.roles.iter().any(|role| role == code)
    }

    fn is_manager(&self) -> bool {
        MANAGER_ROLES.iter().any(|role| self.has_role(role))
    }

    fn is_teacher_like(&self) -> bool {
        self.has_role("TEACHER") || self.has_role("TA")
    }

    fn is_student(&self) -> bool {
        self.has_role("STUDENT")
    }

    fn is_parent(&self) -> bool {
        self.has_role("PARENT")
    }
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing, and
/// a platform-level account has no tenant to search.
async fn authorize(state: &AppState, headers: &HeaderMap) -> Result<Caller, ApiError> {
    let authorized = rbac::require_permission(state, headers, "search:use").await?;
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
        .any(|role| SEARCH_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        authorized,
        center_id,
        roles,
    })
}

// ---------------------------------------------------------------------
// Per-type queries. Each returns (id, title, subtitle
// parts...) rows already scoped; the caller fetches
// limit + 1 rows to compute hasMore.
// ---------------------------------------------------------------------

type PeopleRow = (String, String, Option<String>, String);
type CodedRow = (String, String, String, String);
type AssignmentRow = (String, String, String, String, String);
type InvoiceRow = (String, String, String, String, Option<String>);

/// Shared match parameters for one search.
struct MatchParams {
    /// `%folded%` with wildcards escaped.
    contains: String,
    /// `folded%` with wildcards escaped.
    prefix: String,
    /// The folded keyword itself (exact code/name rank).
    exact: String,
}

/// People (student/parent/staff) by folded name; email
/// matches and is returned only for managers. Student
/// rows are additionally scoped for TEACHER/TA (own
/// classes) and PARENT (linked children); parent and
/// staff rows never reach those roles because
/// `allowed_types` already excluded them.
async fn search_people(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    search_type: &str,
    params: &MatchParams,
    fetch_limit: i64,
) -> Result<Vec<SearchHit>, ApiError> {
    let role_codes: &[&str] = match search_type {
        "student" => &["STUDENT"],
        "parent" => &["PARENT"],
        _ => &STAFF_ROLES,
    };
    let rows = sqlx::query_as::<_, PeopleRow>(
        "SELECT u.id::text, u.full_name, \
                CASE WHEN $6 THEN u.email END, \
                (SELECT min(r2.code) FROM user_roles ur2 \
                 JOIN roles r2 ON r2.id = ur2.role_id \
                 WHERE ur2.user_id = u.id AND r2.code = ANY($7)) \
         FROM users u \
         WHERE u.center_id = $1::uuid AND u.status = 'active' \
           AND EXISTS (SELECT 1 FROM user_roles ur \
                       JOIN roles r ON r.id = ur.role_id \
                       WHERE ur.user_id = u.id AND r.code = ANY($7)) \
           AND (search_fold(u.full_name) LIKE $2 ESCAPE '\\' \
                OR ($6 AND search_fold(u.email) LIKE $2 ESCAPE '\\')) \
           AND ($6 \
                OR ($8 AND $9 AND EXISTS ( \
                    SELECT 1 FROM enrollments e \
                    JOIN classes c ON c.id = e.class_id \
                    WHERE e.center_id = $1::uuid \
                      AND e.student_id = u.id \
                      AND e.status = 'active' AND e.deleted_at IS NULL \
                      AND c.deleted_at IS NULL \
                      AND (c.teacher_id = $5::uuid \
                           OR c.assistant_id = $5::uuid))) \
                OR ($8 AND $10 AND EXISTS ( \
                    SELECT 1 FROM parent_student_links l \
                    WHERE l.center_id = $1::uuid \
                      AND l.parent_user_id = $5::uuid \
                      AND l.student_user_id = u.id \
                      AND l.deleted_at IS NULL)) \
                OR NOT $8) \
         ORDER BY CASE WHEN search_fold(u.full_name) = $4 THEN 0 \
                       WHEN search_fold(u.full_name) LIKE $3 ESCAPE '\\' THEN 1 \
                       ELSE 2 END, \
                  u.full_name ASC \
         LIMIT $11",
    )
    .bind(&caller.center_id)
    .bind(&params.contains)
    .bind(&params.prefix)
    .bind(&params.exact)
    .bind(caller.authorized.user_id())
    .bind(caller.is_manager())
    .bind(role_codes)
    .bind(search_type == "student")
    .bind(caller.is_teacher_like())
    .bind(caller.is_parent())
    .bind(fetch_limit)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, email, role_code)| {
            let subtitle = match email {
                Some(email) => format!("{} · {}", role_label(&role_code), mask_email(&email)),
                None => role_label(&role_code).to_string(),
            };
            let path = if caller.is_manager() {
                format!(
                    "/dashboard/admin/users?search={}",
                    encode_query_value(&title)
                )
            } else if search_type == "student" && caller.is_parent() {
                "/dashboard/digests".to_string()
            } else {
                "/dashboard/classes".to_string()
            };
            SearchHit {
                id,
                hit_type: search_type.to_string(),
                title,
                subtitle,
                path,
            }
        })
        .collect())
}

/// Classes by folded code/name, scoped to the caller's
/// relation (manager center-wide, teacher/assistant own
/// classes, student/parent enrolled classes).
async fn search_classes(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    params: &MatchParams,
    fetch_limit: i64,
) -> Result<Vec<SearchHit>, ApiError> {
    let rows = sqlx::query_as::<_, CodedRow>(
        "SELECT c.id::text, c.name, c.code, c.status \
         FROM classes c \
         WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
           AND (search_fold(c.code) LIKE $2 ESCAPE '\\' \
                OR search_fold(c.name) LIKE $2 ESCAPE '\\') \
           AND ($6 \
                OR ($7 AND (c.teacher_id = $5::uuid \
                            OR c.assistant_id = $5::uuid)) \
                OR ($8 AND EXISTS ( \
                    SELECT 1 FROM enrollments e \
                    WHERE e.center_id = $1::uuid AND e.class_id = c.id \
                      AND e.student_id = $5::uuid \
                      AND e.status = 'active' AND e.deleted_at IS NULL)) \
                OR ($9 AND EXISTS ( \
                    SELECT 1 FROM enrollments e \
                    JOIN parent_student_links l \
                      ON l.student_user_id = e.student_id \
                    WHERE e.center_id = $1::uuid AND e.class_id = c.id \
                      AND e.status = 'active' AND e.deleted_at IS NULL \
                      AND l.center_id = $1::uuid \
                      AND l.parent_user_id = $5::uuid \
                      AND l.deleted_at IS NULL))) \
         ORDER BY CASE WHEN search_fold(c.code) = $4 \
                         OR search_fold(c.name) = $4 THEN 0 \
                       WHEN search_fold(c.name) LIKE $3 ESCAPE '\\' \
                         OR search_fold(c.code) LIKE $3 ESCAPE '\\' THEN 1 \
                       ELSE 2 END, \
                  (c.status IN ('planned', 'ongoing')) DESC, \
                  c.name ASC \
         LIMIT $10",
    )
    .bind(&caller.center_id)
    .bind(&params.contains)
    .bind(&params.prefix)
    .bind(&params.exact)
    .bind(caller.authorized.user_id())
    .bind(caller.is_manager())
    .bind(caller.is_teacher_like())
    .bind(caller.is_student())
    .bind(caller.is_parent())
    .bind(fetch_limit)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, code, status)| SearchHit {
            path: format!("/dashboard/classes?search={}", encode_query_value(&code)),
            subtitle: format!("{code} · {}", class_status_label(&status)),
            id,
            hit_type: "class".to_string(),
            title,
        })
        .collect())
}

/// Courses/subjects by folded code/name. Managers see
/// every live row; other roles only the published
/// catalog (courses `published`, subjects `active`),
/// matching the catalog handlers' narrowing.
async fn search_catalog(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    search_type: &str,
    params: &MatchParams,
    fetch_limit: i64,
) -> Result<Vec<SearchHit>, ApiError> {
    // Table and visible status are chosen from a fixed
    // pair, never from client input.
    let (table, visible_status) = if search_type == "course" {
        ("courses", "published")
    } else {
        ("subjects", "active")
    };
    let rows = sqlx::query_as::<_, CodedRow>(sqlx::AssertSqlSafe(format!(
        "SELECT t.id::text, t.name, t.code, t.status \
         FROM {table} t \
         WHERE t.center_id = $1::uuid AND t.deleted_at IS NULL \
           AND ($5 OR t.status = $6) \
           AND (search_fold(t.code) LIKE $2 ESCAPE '\\' \
                OR search_fold(t.name) LIKE $2 ESCAPE '\\') \
         ORDER BY CASE WHEN search_fold(t.code) = $4 \
                         OR search_fold(t.name) = $4 THEN 0 \
                       WHEN search_fold(t.name) LIKE $3 ESCAPE '\\' \
                         OR search_fold(t.code) LIKE $3 ESCAPE '\\' THEN 1 \
                       ELSE 2 END, \
                  (t.status = $6) DESC, t.name ASC \
         LIMIT $7"
    )))
    .bind(&caller.center_id)
    .bind(&params.contains)
    .bind(&params.prefix)
    .bind(&params.exact)
    .bind(caller.is_manager())
    .bind(visible_status)
    .bind(fetch_limit)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, code, _status)| {
            let path = if search_type == "course" {
                format!(
                    "/dashboard/subjects?courseSearch={}",
                    encode_query_value(&code)
                )
            } else {
                format!("/dashboard/subjects?search={}", encode_query_value(&code))
            };
            SearchHit {
                subtitle: code,
                id,
                hit_type: search_type.to_string(),
                title,
                path,
            }
        })
        .collect())
}

/// Assignments by folded title. Non-managers only see
/// published assignments of classes they teach/assist
/// or are enrolled in (directly or through a child).
async fn search_assignments(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    params: &MatchParams,
    fetch_limit: i64,
) -> Result<Vec<SearchHit>, ApiError> {
    let rows = sqlx::query_as::<_, AssignmentRow>(
        "SELECT a.id::text, a.title, c.code, c.name, a.status \
         FROM assignments a \
         JOIN classes c ON c.id = a.class_id \
         WHERE a.center_id = $1::uuid AND a.deleted_at IS NULL \
           AND c.deleted_at IS NULL \
           AND search_fold(a.title) LIKE $2 ESCAPE '\\' \
           AND ($6 \
                OR (a.status = 'published' AND ( \
                    ($7 AND (c.teacher_id = $5::uuid \
                             OR c.assistant_id = $5::uuid)) \
                    OR ($8 AND EXISTS ( \
                        SELECT 1 FROM enrollments e \
                        WHERE e.center_id = $1::uuid \
                          AND e.class_id = c.id \
                          AND e.student_id = $5::uuid \
                          AND e.status = 'active' \
                          AND e.deleted_at IS NULL)) \
                    OR ($9 AND EXISTS ( \
                        SELECT 1 FROM enrollments e \
                        JOIN parent_student_links l \
                          ON l.student_user_id = e.student_id \
                        WHERE e.center_id = $1::uuid \
                          AND e.class_id = c.id \
                          AND e.status = 'active' \
                          AND e.deleted_at IS NULL \
                          AND l.center_id = $1::uuid \
                          AND l.parent_user_id = $5::uuid \
                          AND l.deleted_at IS NULL))))) \
         ORDER BY CASE WHEN search_fold(a.title) = $4 THEN 0 \
                       WHEN search_fold(a.title) LIKE $3 ESCAPE '\\' THEN 1 \
                       ELSE 2 END, \
                  (a.status = 'published') DESC, a.title ASC \
         LIMIT $10",
    )
    .bind(&caller.center_id)
    .bind(&params.contains)
    .bind(&params.prefix)
    .bind(&params.exact)
    .bind(caller.authorized.user_id())
    .bind(caller.is_manager())
    .bind(caller.is_teacher_like())
    .bind(caller.is_student())
    .bind(caller.is_parent())
    .bind(fetch_limit)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, class_code, class_name, _status)| SearchHit {
            subtitle: format!("{class_code} · {class_name}"),
            path: "/dashboard/assignments".to_string(),
            id,
            hit_type: "assignment".to_string(),
            title,
        })
        .collect())
}

/// Invoices by folded code/title/student name. Managers
/// center-wide, STUDENT own, PARENT linked children;
/// amounts never appear in search results.
async fn search_invoices(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    params: &MatchParams,
    fetch_limit: i64,
) -> Result<Vec<SearchHit>, ApiError> {
    let rows = sqlx::query_as::<_, InvoiceRow>(
        "SELECT i.id::text, i.invoice_code, i.title, i.status, \
                CASE WHEN $6 OR $8 THEN u.full_name END \
         FROM tuition_invoices i \
         JOIN users u ON u.id = i.student_id \
         WHERE i.center_id = $1::uuid AND i.deleted_at IS NULL \
           AND (search_fold(i.invoice_code) LIKE $2 ESCAPE '\\' \
                OR search_fold(i.title) LIKE $2 ESCAPE '\\' \
                OR search_fold(u.full_name) LIKE $2 ESCAPE '\\') \
           AND ($6 \
                OR ($7 AND i.student_id = $5::uuid) \
                OR ($8 AND EXISTS ( \
                    SELECT 1 FROM parent_student_links l \
                    WHERE l.center_id = $1::uuid \
                      AND l.parent_user_id = $5::uuid \
                      AND l.student_user_id = i.student_id \
                      AND l.deleted_at IS NULL))) \
         ORDER BY CASE WHEN search_fold(i.invoice_code) = $4 THEN 0 \
                       WHEN search_fold(i.invoice_code) LIKE $3 ESCAPE '\\' \
                         OR search_fold(i.title) LIKE $3 ESCAPE '\\' THEN 1 \
                       ELSE 2 END, \
                  (i.status <> 'void') DESC, i.created_at DESC \
         LIMIT $9",
    )
    .bind(&caller.center_id)
    .bind(&params.contains)
    .bind(&params.prefix)
    .bind(&params.exact)
    .bind(caller.authorized.user_id())
    .bind(caller.is_manager())
    .bind(caller.is_student())
    .bind(caller.is_parent())
    .bind(fetch_limit)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, code, title, status, student_name)| {
            let subtitle = match student_name {
                Some(name) => format!("{title} · {name} · {}", invoice_status_label(&status)),
                None => format!("{title} · {}", invoice_status_label(&status)),
            };
            SearchHit {
                title: code,
                subtitle,
                path: "/dashboard/invoices".to_string(),
                id,
                hit_type: "invoice".to_string(),
            }
        })
        .collect())
}

// ---------------------------------------------------------------------
// Endpoint
// ---------------------------------------------------------------------

/// `GET /api/v1/search` — grouped global search over
/// the record types the caller may see.
#[utoipa::path(
    get,
    path = "/api/v1/search",
    tag = "search",
    description = "Global search & quick actions (feature 61): searches student, parent, staff, class, course, subject, assignment and invoice records of the caller's center only, diacritic-insensitive (nguyen finds Nguyễn), grouped by type with a per-group limit (default 5, max 10) and hasMore instead of a total count. q must fold to 2-100 characters; types optionally narrows to a comma-separated subset; LIKE wildcards match literally. Role scope is enforced inside every query: managers search every type center-wide, TEACHER/TA only their classes' students/assignments plus staff names and the published catalog, STUDENT their enrolled classes/assignments and own invoices, PARENT linked children and their classes/assignments/invoices, EXAMINER only the published catalog; groups outside the caller's scope are absent entirely. Email is matched and shown masked only for managers; amounts and full contact data never appear. Requires permission search:use; PLATFORM_ADMIN receives nothing.",
    params(GlobalSearchQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Grouped search hits with navigation paths", body = Envelope<GlobalSearchResult>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn global_search(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GlobalSearchQuery>,
) -> Result<Json<Envelope<GlobalSearchResult>>, ApiError> {
    let caller = authorize(&state, &headers).await?;
    let validated = validate_query(query)?;
    let keyword = validated.keyword;
    let folded = validated.folded;
    let limit = validated.limit;
    let allowed = allowed_types(&caller.roles);
    let types: Vec<&'static str> = validated
        .types
        .into_iter()
        .filter(|search_type| allowed.contains(search_type))
        .collect();
    let escaped = escape_like(&folded);
    let params = MatchParams {
        contains: format!("%{escaped}%"),
        prefix: format!("{escaped}%"),
        exact: folded,
    };
    // One read transaction with a statement timeout, so
    // a pathological keyword cannot hold the pool.
    let mut tx = state.pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '2s'")
        .execute(&mut *tx)
        .await?;
    let fetch_limit = limit + 1;
    let mut groups: Vec<SearchGroup> = Vec::new();
    let mut total_returned: i64 = 0;
    for search_type in types {
        let mut items = match search_type {
            "student" | "parent" | "staff" => {
                search_people(&mut tx, &caller, search_type, &params, fetch_limit).await?
            }
            "class" => search_classes(&mut tx, &caller, &params, fetch_limit).await?,
            "course" | "subject" => {
                search_catalog(&mut tx, &caller, search_type, &params, fetch_limit).await?
            }
            "assignment" => search_assignments(&mut tx, &caller, &params, fetch_limit).await?,
            _ => search_invoices(&mut tx, &caller, &params, fetch_limit).await?,
        };
        let has_more = i64::try_from(items.len()).unwrap_or(i64::MAX) > limit;
        items.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        if items.is_empty() {
            continue;
        }
        total_returned += i64::try_from(items.len()).unwrap_or(0);
        groups.push(SearchGroup {
            group_type: search_type.to_string(),
            items,
            has_more,
        });
    }
    tx.commit().await?;
    Ok(Envelope::ok(GlobalSearchResult {
        query: keyword,
        groups,
        total_returned,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(|code| (*code).to_string()).collect()
    }

    #[test]
    fn fold_strips_vietnamese_diacritics() {
        assert_eq!(fold("Nguyễn Văn Đặng"), "nguyen van dang");
        assert_eq!(fold("ĐẠI HỌC"), "dai hoc");
        assert_eq!(fold("Trần Thị Ơn Ữ"), "tran thi on u");
        // Decomposed input folds to the same key.
        assert_eq!(fold("Nguye\u{0302}\u{0303}n"), "nguyen");
        assert_eq!(fold("INVABC123"), "invabc123");
    }

    #[test]
    fn escape_like_neutralizes_wildcards() {
        assert_eq!(escape_like("100%_x\\y"), "100\\%\\_x\\\\y");
        assert_eq!(escape_like("nguyen"), "nguyen");
    }

    #[test]
    fn mask_email_keeps_only_first_character_and_domain() {
        assert_eq!(mask_email("an.nguyen@example.vn"), "a***@example.vn");
        assert_eq!(mask_email("not-an-email"), "***");
        assert_eq!(mask_email("@example.vn"), "***");
    }

    #[test]
    fn allowed_types_follow_role_scope() {
        assert_eq!(
            allowed_types(&roles(&["SUPER_ADMIN"])),
            SEARCH_TYPES.to_vec()
        );
        assert_eq!(
            allowed_types(&roles(&["CLASS_COORDINATOR"])),
            SEARCH_TYPES.to_vec()
        );
        let teacher = allowed_types(&roles(&["TEACHER"]));
        assert!(teacher.contains(&"student"));
        assert!(!teacher.contains(&"parent"));
        assert!(!teacher.contains(&"invoice"));
        let student = allowed_types(&roles(&["STUDENT"]));
        assert!(!student.contains(&"student"));
        assert!(!student.contains(&"staff"));
        assert!(student.contains(&"invoice"));
        let parent = allowed_types(&roles(&["PARENT"]));
        assert!(parent.contains(&"student"));
        assert!(!parent.contains(&"parent"));
        assert!(!parent.contains(&"staff"));
        assert_eq!(
            allowed_types(&roles(&["EXAMINER"])),
            vec!["course", "subject"]
        );
        assert_eq!(allowed_types(&roles(&["PLATFORM_ADMIN"])).len(), 0);
        // Combined roles union, registry order kept.
        assert_eq!(
            allowed_types(&roles(&["STUDENT", "TEACHER"])),
            vec![
                "student",
                "staff",
                "class",
                "course",
                "subject",
                "assignment",
                "invoice"
            ]
        );
    }

    #[test]
    fn validate_query_bounds_keyword_types_and_limit() {
        let ok = validate_query(GlobalSearchQuery {
            q: Some("  Nguyễn  ".to_string()),
            types: Some("invoice,student,student".to_string()),
            limit: Some(99),
        })
        .expect("valid query");
        assert_eq!(ok.keyword, "Nguyễn");
        assert_eq!(ok.folded, "nguyen");
        assert_eq!(ok.types, vec!["student", "invoice"]);
        assert_eq!(ok.limit, MAX_LIMIT);

        for invalid in [
            GlobalSearchQuery {
                q: None,
                types: None,
                limit: None,
            },
            GlobalSearchQuery {
                q: Some("a".to_string()),
                types: None,
                limit: None,
            },
            GlobalSearchQuery {
                q: Some("x".repeat(101)),
                types: None,
                limit: None,
            },
            GlobalSearchQuery {
                q: Some("nguyen".to_string()),
                types: Some("student,secret".to_string()),
                limit: None,
            },
        ] {
            assert!(validate_query(invalid).is_err());
        }

        let defaults = validate_query(GlobalSearchQuery {
            q: Some("lop".to_string()),
            types: Some(String::new()),
            limit: Some(0),
        })
        .expect("defaults");
        assert_eq!(defaults.types, SEARCH_TYPES.to_vec());
        assert_eq!(defaults.limit, 1);
    }

    #[test]
    fn encode_query_value_percent_encodes() {
        assert_eq!(encode_query_value("LOP-01"), "LOP-01");
        assert_eq!(encode_query_value("Nguyễn A"), "Nguy%E1%BB%85n%20A");
    }
}
