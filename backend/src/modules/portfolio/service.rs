//! Service layer for the digital competency
//! portfolio (phase 7, feature 71): entry
//! validation, the draft/published/archived
//! lifecycle, teacher endorsements and the
//! transactions that keep each write together with
//! its audit row. Handlers authenticate and check
//! the permission; this layer re-checks the matrix
//! role from the caller's roles, so a custom role
//! holding a permission alone reaches nothing.
//!
//! Assumptions pending the owner's word: categories
//! `skill`/`project`/`achievement`/`language`/
//! `other`, proficiency levels `beginner`/
//! `intermediate`/`advanced`/`expert`, lifecycle
//! `draft` -> `published` -> `archived` (archive
//! also from draft, archived is final and locked
//! for edits, soft-delete only a draft or archived
//! entry), a published entry is visible inside the
//! center to reader roles while draft/archived stay
//! with the owner plus staff oversight, one live
//! endorsement per endorser per entry, no
//! self-endorsement, and the roles in the
//! migration. This slice stores no file, publishes
//! nothing outside the center and sends nothing.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::portfolio::repository::{
    self, EndorsementRow, EntryFields, EntryFilter, EntryRow, ReadScope, SummaryRow,
};

pub const CATEGORIES: [&str; 5] = ["skill", "project", "achievement", "language", "other"];
pub const PROFICIENCY_LEVELS: [&str; 4] = ["beginner", "intermediate", "advanced", "expert"];
pub const ENTRY_STATUSES: [&str; 3] = ["draft", "published", "archived"];

/// Roles with center-wide portfolio oversight.
const OVERSIGHT_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may endorse a published entry.
const ENDORSER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "TEACHER"];

/// Authenticated caller with matrix roles, built by
/// the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn has_role(&self, roles: &[&str]) -> bool {
        self.roles.iter().any(|role| roles.contains(&role.as_str()))
    }

    fn is_oversight(&self) -> bool {
        self.has_role(&OVERSIGHT_ROLES)
    }

    fn is_teacher(&self) -> bool {
        self.roles.iter().any(|role| role == "TEACHER")
    }

    fn is_student(&self) -> bool {
        self.roles.iter().any(|role| role == "STUDENT")
    }

    fn is_endorser(&self) -> bool {
        self.has_role(&ENDORSER_ROLES)
    }

    /// Read scope for entry reads, or `None` when the
    /// caller holds no reader matrix role.
    fn read_scope(&self) -> Option<ReadScope<'_>> {
        if self.is_oversight() {
            Some(ReadScope::Center)
        } else if self.is_student() {
            Some(ReadScope::OwnOrPublished(&self.user_id))
        } else if self.is_teacher() {
            Some(ReadScope::Published)
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn entry_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "PORTFOLIO_ENTRY_NOT_FOUND",
        "The requested portfolio entry does not exist.",
    )
}

fn endorsement_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "PORTFOLIO_ENDORSEMENT_NOT_FOUND",
        "The requested portfolio endorsement does not exist.",
    )
}

fn invalid_transition(code: &'static str, message: &'static str, status: &str) -> ApiError {
    let mut error = ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, code, message);
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn entry_invalid_transition(status: &str) -> ApiError {
    invalid_transition(
        "PORTFOLIO_ENTRY_INVALID_TRANSITION",
        "The portfolio entry is not in a status that allows this action.",
        status,
    )
}

fn entry_locked(status: &str) -> ApiError {
    invalid_transition(
        "PORTFOLIO_ENTRY_LOCKED",
        "An archived portfolio entry can no longer be edited.",
        status,
    )
}

// ---------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------

/// Canonical UUID text form, so a malformed id
/// answers the same not-found as a foreign one.
pub fn valid_uuid(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.chars().all(|ch| ch.is_ascii_hexdigit()))
}

/// Whether a `YYYY-MM-DD` date is a real calendar
/// date, so a malformed date is a validation error
/// instead of a database error.
pub fn valid_date(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let number = |start: usize, len: usize| -> Option<i64> {
        let slice = raw.get(start..start + len)?;
        if slice.chars().all(|ch| ch.is_ascii_digit()) {
            slice.parse().ok()
        } else {
            None
        }
    };
    let (Some(year), Some(month), Some(day)) = (number(0, 4), number(5, 2), number(8, 2)) else {
        return false;
    };
    if !(1900..=2200).contains(&year) || !(1..=12).contains(&month) || day < 1 {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        _ => 28,
    };
    day <= days_in_month
}

/// Lifecycle moves the owner may make: publish a
/// draft, archive a draft or published entry.
/// Archived is final.
fn transition_allowed(from: &str, action: &str) -> bool {
    match action {
        "publish" => from == "draft",
        "archive" => matches!(from, "draft" | "published"),
        _ => false,
    }
}

fn clean_required(
    value: &str,
    max_chars: usize,
    message: &'static str,
) -> Result<String, ApiError> {
    let trimmed = value.trim().to_string();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        Err(ApiError::validation(message))
    } else {
        Ok(trimmed)
    }
}

fn clean_optional(
    value: Option<String>,
    max_chars: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.chars().count() > max_chars {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(trimmed))
            }
        }
    }
}

fn clean_optional_uuid(
    value: Option<String>,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    let cleaned = clean_optional(value, 36, message)?;
    match cleaned {
        Some(raw) if valid_uuid(&raw) => Ok(Some(raw)),
        Some(_) => Err(ApiError::validation(message)),
        None => Ok(None),
    }
}

fn require_reader(caller: &Caller) -> Result<ReadScope<'_>, ApiError> {
    caller.read_scope().ok_or_else(permission_denied)
}

fn require_student(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_student() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

// ---------------------------------------------------------------------
// Entries
// ---------------------------------------------------------------------

/// Validated entry input from the handler DTO.
pub struct EntryInput {
    pub course_id: Option<String>,
    pub category: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub proficiency_level: Option<String>,
    pub evidence_url: Option<String>,
    pub occurred_on: Option<String>,
}

struct CleanedEntry {
    course_id: Option<String>,
    category: String,
    title: String,
    description: Option<String>,
    proficiency_level: Option<String>,
    evidence_url: Option<String>,
    occurred_on: Option<String>,
}

fn clean_entry(input: EntryInput) -> Result<CleanedEntry, ApiError> {
    let category = input
        .category
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or("skill")
        .to_string();
    if !CATEGORIES.contains(&category.as_str()) {
        return Err(ApiError::validation(
            "category must be skill, project, achievement, language or other.",
        ));
    }
    let proficiency_level = clean_optional(
        input.proficiency_level,
        20,
        "proficiencyLevel must be beginner, intermediate, advanced or expert.",
    )?;
    if proficiency_level
        .as_deref()
        .is_some_and(|raw| !PROFICIENCY_LEVELS.contains(&raw))
    {
        return Err(ApiError::validation(
            "proficiencyLevel must be beginner, intermediate, advanced or expert.",
        ));
    }
    let evidence_url = clean_optional(
        input.evidence_url,
        1000,
        "evidenceUrl must be at most 1000 characters.",
    )?;
    if evidence_url
        .as_deref()
        .is_some_and(|raw| !raw.starts_with("https://"))
    {
        return Err(ApiError::validation(
            "evidenceUrl must start with https://.",
        ));
    }
    let occurred_on = clean_optional(
        input.occurred_on,
        10,
        "occurredOn must be a YYYY-MM-DD date.",
    )?;
    if occurred_on.as_deref().is_some_and(|raw| !valid_date(raw)) {
        return Err(ApiError::validation(
            "occurredOn must be a YYYY-MM-DD date.",
        ));
    }
    Ok(CleanedEntry {
        course_id: clean_optional_uuid(
            input.course_id,
            "courseId must be a course of this center.",
        )?,
        category,
        title: clean_required(&input.title, 200, "title must be 1-200 characters.")?,
        description: clean_optional(
            input.description,
            5000,
            "description must be at most 5000 characters.",
        )?,
        proficiency_level,
        evidence_url,
        occurred_on,
    })
}

impl CleanedEntry {
    fn fields(&self) -> EntryFields<'_> {
        EntryFields {
            course_id: self.course_id.as_deref(),
            category: &self.category,
            title: &self.title,
            description: self.description.as_deref(),
            proficiency_level: self.proficiency_level.as_deref(),
            evidence_url: self.evidence_url.as_deref(),
            occurred_on: self.occurred_on.as_deref(),
        }
    }
}

async fn require_course_link(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    cleaned: &CleanedEntry,
) -> Result<(), ApiError> {
    if let Some(course_id) = &cleaned.course_id {
        if !repository::course_exists(tx, &caller.center_id, course_id).await? {
            return Err(ApiError::validation(
                "courseId must be a course of this center.",
            ));
        }
    }
    Ok(())
}

async fn fetch_entry_or_404(
    pool: &PgPool,
    caller: &Caller,
    entry_id: &str,
) -> Result<EntryRow, ApiError> {
    let scope = require_reader(caller)?;
    if !valid_uuid(entry_id) {
        return Err(entry_not_found());
    }
    repository::fetch_entry(pool, &caller.center_id, scope, entry_id)
        .await?
        .ok_or_else(entry_not_found)
}

/// Entry list query, already split by the handler.
/// `mine` narrows a student to their own entries;
/// `student_id` filters one learner for oversight
/// and teacher reads.
pub struct EntryListQuery<'a> {
    pub status: Option<&'a str>,
    pub category: Option<&'a str>,
    pub student_id: Option<&'a str>,
    pub mine: bool,
    pub search: Option<&'a str>,
}

pub async fn list_entries(
    pool: &PgPool,
    caller: &Caller,
    query: EntryListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<EntryRow>, i64), ApiError> {
    let scope = require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if ENTRY_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be draft, published or archived.",
            ));
        }
    };
    let category = match query.category {
        None => None,
        Some(raw) if CATEGORIES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "category must be skill, project, achievement, language or other.",
            ));
        }
    };
    let student_id = if query.mine {
        // `mine` only makes sense for the owning
        // student; other readers get their scope.
        if caller.is_student() {
            Some(caller.user_id.as_str())
        } else {
            None
        }
    } else {
        match query.student_id {
            None => None,
            Some(raw) if valid_uuid(raw) => Some(raw),
            Some(_) => {
                return Err(ApiError::validation(
                    "studentId must be a learner account of this center.",
                ));
            }
        }
    };
    let search = query.search.map(str::trim).filter(|raw| !raw.is_empty());
    repository::list_entries(
        pool,
        &caller.center_id,
        scope,
        &EntryFilter {
            status,
            category,
            student_id,
            search,
        },
        limit,
        offset,
    )
    .await
}

pub async fn get_entry(
    pool: &PgPool,
    caller: &Caller,
    entry_id: &str,
) -> Result<EntryRow, ApiError> {
    fetch_entry_or_404(pool, caller, entry_id).await
}

pub async fn create_entry(
    pool: &PgPool,
    caller: &Caller,
    input: EntryInput,
) -> Result<EntryRow, ApiError> {
    require_student(caller)?;
    let cleaned = clean_entry(input)?;
    let mut tx = pool.begin().await?;
    require_course_link(&mut tx, caller, &cleaned).await?;
    let entry_id = repository::insert_entry(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &cleaned.fields(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "portfolio.entry_created",
        "portfolio_entry",
        &entry_id,
        serde_json::json!({
            "status": "draft",
            "category": cleaned.category,
            "proficiencyLevel": cleaned.proficiency_level,
            "hasCourse": cleaned.course_id.is_some(),
            "hasEvidence": cleaned.evidence_url.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_entry_or_404(pool, caller, &entry_id).await
}

/// Locks the entry and proves the caller owns it;
/// another learner's entry reads as missing.
async fn lock_own_entry(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    entry_id: &str,
) -> Result<repository::LockedEntry, ApiError> {
    if !valid_uuid(entry_id) {
        return Err(entry_not_found());
    }
    let locked = repository::lock_entry(tx, &caller.center_id, entry_id)
        .await?
        .ok_or_else(entry_not_found)?;
    if locked.student_id != caller.user_id {
        return Err(entry_not_found());
    }
    Ok(locked)
}

pub async fn update_entry(
    pool: &PgPool,
    caller: &Caller,
    entry_id: &str,
    input: EntryInput,
) -> Result<EntryRow, ApiError> {
    require_student(caller)?;
    let cleaned = clean_entry(input)?;
    let mut tx = pool.begin().await?;
    let locked = lock_own_entry(&mut tx, caller, entry_id).await?;
    if locked.status == "archived" {
        return Err(entry_locked(&locked.status));
    }
    require_course_link(&mut tx, caller, &cleaned).await?;
    repository::update_entry_fields(
        &mut tx,
        &caller.center_id,
        entry_id,
        &caller.user_id,
        &cleaned.fields(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "portfolio.entry_updated",
        "portfolio_entry",
        entry_id,
        serde_json::json!({
            "status": locked.status,
            "category": cleaned.category,
            "proficiencyLevel": cleaned.proficiency_level,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_entry_or_404(pool, caller, entry_id).await
}

/// Publish a draft, or archive a draft/published
/// entry. Archived is final.
pub async fn transition_entry(
    pool: &PgPool,
    caller: &Caller,
    entry_id: &str,
    action: &str,
) -> Result<EntryRow, ApiError> {
    require_student(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_own_entry(&mut tx, caller, entry_id).await?;
    if !transition_allowed(&locked.status, action) {
        return Err(entry_invalid_transition(&locked.status));
    }
    if action == "publish" {
        repository::publish_entry(&mut tx, &caller.center_id, entry_id, &caller.user_id).await?;
    } else {
        repository::archive_entry(&mut tx, &caller.center_id, entry_id, &caller.user_id).await?;
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        if action == "publish" {
            "portfolio.entry_published"
        } else {
            "portfolio.entry_archived"
        },
        "portfolio_entry",
        entry_id,
        serde_json::json!({
            "fromStatus": locked.status,
            "status": if action == "publish" { "published" } else { "archived" },
            "category": locked.category,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_entry_or_404(pool, caller, entry_id).await
}

/// Only a draft or archived entry may be removed; a
/// published entry is archived first so endorsements
/// keep their record.
pub async fn delete_entry(pool: &PgPool, caller: &Caller, entry_id: &str) -> Result<(), ApiError> {
    require_student(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_own_entry(&mut tx, caller, entry_id).await?;
    if locked.status == "published" {
        return Err(entry_invalid_transition(&locked.status));
    }
    repository::soft_delete_entry(&mut tx, &caller.center_id, entry_id, &caller.user_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "portfolio.entry_deleted",
        "portfolio_entry",
        entry_id,
        serde_json::json!({
            "status": locked.status,
            "category": locked.category,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Endorsements
// ---------------------------------------------------------------------

pub async fn list_endorsements(
    pool: &PgPool,
    caller: &Caller,
    entry_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<EndorsementRow>, i64), ApiError> {
    // Reading endorsements follows reading the entry.
    fetch_entry_or_404(pool, caller, entry_id).await?;
    repository::list_endorsements(pool, &caller.center_id, entry_id, limit, offset).await
}

pub async fn create_endorsement(
    pool: &PgPool,
    caller: &Caller,
    entry_id: &str,
    note: Option<String>,
) -> Result<EndorsementRow, ApiError> {
    if !caller.is_endorser() {
        return Err(permission_denied());
    }
    let note = clean_optional(note, 2000, "note must be at most 2000 characters.")?;
    if !valid_uuid(entry_id) {
        return Err(entry_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_entry(&mut tx, &caller.center_id, entry_id)
        .await?
        .ok_or_else(entry_not_found)?;
    if locked.student_id == caller.user_id {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "PORTFOLIO_ENDORSEMENT_SELF",
            "You cannot endorse your own portfolio entry.",
        ));
    }
    if locked.status != "published" {
        // A draft or archived entry is not open for
        // endorsement; teachers cannot read it either.
        if caller.is_oversight() {
            return Err(entry_invalid_transition(&locked.status));
        }
        return Err(entry_not_found());
    }
    let duplicate =
        repository::endorsement_duplicate(&mut tx, &caller.center_id, entry_id, &caller.user_id)
            .await?;
    if duplicate {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "PORTFOLIO_ENDORSEMENT_ALREADY_EXISTS",
            "You have already endorsed this portfolio entry.",
        ));
    }
    let endorsement_id = repository::insert_endorsement(
        &mut tx,
        &caller.center_id,
        entry_id,
        &caller.user_id,
        note.as_deref(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "portfolio.endorsement_created",
        "portfolio_endorsement",
        &endorsement_id,
        serde_json::json!({
            "entryId": entry_id,
            "category": locked.category,
            "hasNote": note.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    repository::fetch_endorsement(pool, &caller.center_id, &endorsement_id)
        .await?
        .ok_or_else(endorsement_not_found)
}

/// One endorsement of an entry the caller may read,
/// for the withdraw response snapshot.
pub async fn get_endorsement(
    pool: &PgPool,
    caller: &Caller,
    entry_id: &str,
    endorsement_id: &str,
) -> Result<EndorsementRow, ApiError> {
    fetch_entry_or_404(pool, caller, entry_id).await?;
    if !valid_uuid(endorsement_id) {
        return Err(endorsement_not_found());
    }
    let endorsement = repository::fetch_endorsement(pool, &caller.center_id, endorsement_id)
        .await?
        .ok_or_else(endorsement_not_found)?;
    if endorsement.entry_id != entry_id {
        return Err(endorsement_not_found());
    }
    Ok(endorsement)
}

/// Withdraw an endorsement: the endorser removes
/// their own; `SUPER_ADMIN` / `ACADEMIC_MANAGER` may
/// moderate any endorsement of the center.
pub async fn delete_endorsement(
    pool: &PgPool,
    caller: &Caller,
    entry_id: &str,
    endorsement_id: &str,
) -> Result<(), ApiError> {
    if !caller.is_endorser() {
        return Err(permission_denied());
    }
    if !valid_uuid(entry_id) || !valid_uuid(endorsement_id) {
        return Err(endorsement_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = repository::lock_endorsement(&mut tx, &caller.center_id, endorsement_id)
        .await?
        .ok_or_else(endorsement_not_found)?;
    if locked.entry_id != entry_id {
        return Err(endorsement_not_found());
    }
    let moderates = caller.has_role(&["SUPER_ADMIN", "ACADEMIC_MANAGER"]);
    if locked.endorser_id != caller.user_id && !moderates {
        return Err(endorsement_not_found());
    }
    repository::soft_delete_endorsement(
        &mut tx,
        &caller.center_id,
        endorsement_id,
        &caller.user_id,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "portfolio.endorsement_deleted",
        "portfolio_endorsement",
        endorsement_id,
        serde_json::json!({
            "entryId": entry_id,
            "moderated": locked.endorser_id != caller.user_id,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    let scope = require_reader(caller)?;
    repository::summary(pool, &caller.center_id, scope).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_moves_forward_only() {
        assert!(transition_allowed("draft", "publish"));
        assert!(transition_allowed("draft", "archive"));
        assert!(transition_allowed("published", "archive"));
        assert!(!transition_allowed("published", "publish"));
        assert!(!transition_allowed("archived", "publish"));
        assert!(!transition_allowed("archived", "archive"));
    }

    #[test]
    fn entry_validation_rules_hold() {
        let entry = |category: Option<&str>, url: Option<&str>| EntryInput {
            course_id: None,
            category: category.map(str::to_string),
            title: "React project".to_string(),
            description: None,
            proficiency_level: Some("advanced".to_string()),
            evidence_url: url.map(str::to_string),
            occurred_on: Some("2026-12-01".to_string()),
        };
        clean_entry(entry(None, Some("https://example.com/work"))).expect("valid entry");
        assert!(clean_entry(entry(Some("diploma"), None)).is_err());
        assert!(clean_entry(entry(None, Some("http://example.com"))).is_err());
        assert!(valid_date("2028-02-29"));
        assert!(!valid_date("2027-02-29"));
    }
}

/// Database-backed scenario tests. They are ignored
/// in the plain unit run and executed by the CI
/// `Integration (real PostgreSQL)` job against its
/// ephemeral database (`DATABASE_URL`), where startup
/// has already applied every migration. Each test
/// seeds its own center so tests stay parallel-safe.
#[cfg(test)]
mod integration_tests {
    use super::*;

    #[expect(
        clippy::struct_field_names,
        reason = "every fixture field is the id of the seeded row it names"
    )]
    struct Fixture {
        center_id: String,
        staff_id: String,
        teacher_id: String,
        student_id: String,
        other_student_id: String,
    }

    async fn pool() -> PgPool {
        let url = std::env::var("DATABASE_URL")
            .expect("DATABASE_URL must point at the CI PostgreSQL service");
        PgPool::connect(&url).await.expect("connect test database")
    }

    async fn insert_id(pool: &PgPool, sql: &str, binds: &[&str]) -> String {
        let mut query = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_string()));
        for bind in binds {
            query = query.bind(*bind);
        }
        query.fetch_one(pool).await.expect("seed insert")
    }

    async fn seed(pool: &PgPool) -> Fixture {
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("portfolio-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Portfolio Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [
            ("staff", "CLASS_COORDINATOR"),
            ("teacher", "TEACHER"),
            ("student", "STUDENT"),
            ("other", "STUDENT"),
        ] {
            let email = format!("{name}-{suffix}@example.com");
            let user_id = insert_id(
                pool,
                "INSERT INTO users \
                     (center_id, email, password_hash, full_name) \
                 VALUES ($1::uuid, $2, 'test-only', $3) \
                 RETURNING id::text",
                &[&center_id, &email, name],
            )
            .await;
            sqlx::query(
                "INSERT INTO user_roles (user_id, role_id) \
                 SELECT $1::uuid, id FROM roles WHERE code = $2",
            )
            .bind(&user_id)
            .bind(role)
            .execute(pool)
            .await
            .expect("seed role");
            user_ids.push(user_id);
        }
        Fixture {
            center_id,
            staff_id: user_ids[0].clone(),
            teacher_id: user_ids[1].clone(),
            student_id: user_ids[2].clone(),
            other_student_id: user_ids[3].clone(),
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, role: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec![role.to_string()],
        }
    }

    fn entry_input() -> EntryInput {
        EntryInput {
            course_id: None,
            category: Some("project".to_string()),
            title: "Capstone web application".to_string(),
            description: Some("Built and shipped a team project.".to_string()),
            proficiency_level: Some("advanced".to_string()),
            evidence_url: Some("https://example.com/capstone".to_string()),
            occurred_on: Some("2026-12-01".to_string()),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn entry_lifecycle_and_endorsement() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let staff = caller(&fixture, &fixture.staff_id, "CLASS_COORDINATOR");
        let teacher = caller(&fixture, &fixture.teacher_id, "TEACHER");
        let student = caller(&fixture, &fixture.student_id, "STUDENT");
        let other = caller(&fixture, &fixture.other_student_id, "STUDENT");

        let entry = create_entry(&pool, &student, entry_input())
            .await
            .expect("create draft entry");
        assert_eq!(entry.status, "draft");

        // A draft is invisible to a teacher and to a
        // peer student, visible to staff oversight.
        let hidden = get_entry(&pool, &teacher, &entry.id)
            .await
            .expect_err("draft hidden from teacher");
        assert_eq!(hidden.code, "PORTFOLIO_ENTRY_NOT_FOUND");
        let hidden_peer = get_entry(&pool, &other, &entry.id)
            .await
            .expect_err("draft hidden from peer");
        assert_eq!(hidden_peer.code, "PORTFOLIO_ENTRY_NOT_FOUND");
        get_entry(&pool, &staff, &entry.id)
            .await
            .expect("staff oversight reads draft");

        // Only the owner manages the entry.
        let foreign = transition_entry(&pool, &other, &entry.id, "publish")
            .await
            .expect_err("peer cannot publish");
        assert_eq!(foreign.code, "PORTFOLIO_ENTRY_NOT_FOUND");

        let published = transition_entry(&pool, &student, &entry.id, "publish")
            .await
            .expect("publish entry");
        assert_eq!(published.status, "published");
        assert!(published.published_at.is_some());
        get_entry(&pool, &teacher, &entry.id)
            .await
            .expect("teacher reads published");
        get_entry(&pool, &other, &entry.id)
            .await
            .expect("peer reads published");

        // A published entry cannot be deleted directly.
        let locked_delete = delete_entry(&pool, &student, &entry.id)
            .await
            .expect_err("published entry must be archived first");
        assert_eq!(locked_delete.code, "PORTFOLIO_ENTRY_INVALID_TRANSITION");

        let endorsement = create_endorsement(
            &pool,
            &teacher,
            &entry.id,
            Some("Strong project work.".to_string()),
        )
        .await
        .expect("teacher endorses");
        let again = create_endorsement(&pool, &teacher, &entry.id, None)
            .await
            .expect_err("second endorsement must be refused");
        assert_eq!(again.code, "PORTFOLIO_ENDORSEMENT_ALREADY_EXISTS");

        // Staff oversight does not endorse (coordinator
        // holds no endorse role in the service check).
        let denied = create_endorsement(&pool, &staff, &entry.id, None)
            .await
            .expect_err("coordinator cannot endorse");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let (endorsements, total) = list_endorsements(&pool, &student, &entry.id, 20, 0)
            .await
            .expect("list endorsements");
        assert_eq!(total, 1);
        assert_eq!(endorsements[0].id, endorsement.id);

        let summary = summary(&pool, &staff).await.expect("staff summary");
        assert_eq!(summary.entries_published, 1);
        assert_eq!(summary.endorsements_total, 1);
        assert_eq!(summary.project_count, 1);
        assert_eq!(summary.students_with_published, 1);

        // Withdraw, then endorse again.
        delete_endorsement(&pool, &teacher, &entry.id, &endorsement.id)
            .await
            .expect("endorser withdraws");
        create_endorsement(&pool, &teacher, &entry.id, None)
            .await
            .expect("endorse again after withdraw");

        let archived = transition_entry(&pool, &student, &entry.id, "archive")
            .await
            .expect("archive entry");
        assert_eq!(archived.status, "archived");
        let locked = update_entry(&pool, &student, &entry.id, entry_input())
            .await
            .expect_err("archived entry is locked");
        assert_eq!(locked.code, "PORTFOLIO_ENTRY_LOCKED");
        delete_entry(&pool, &student, &entry.id)
            .await
            .expect("delete archived entry");
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn foreign_center_is_hidden_and_self_endorsement_refused() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other_center = seed(&pool).await;
        let student = caller(&fixture, &fixture.student_id, "STUDENT");

        let entry = create_entry(&pool, &student, entry_input())
            .await
            .expect("create entry");
        transition_entry(&pool, &student, &entry.id, "publish")
            .await
            .expect("publish entry");

        let foreign = Caller {
            user_id: other_center.teacher_id.clone(),
            center_id: other_center.center_id.clone(),
            roles: vec!["TEACHER".to_string()],
        };
        let hidden = get_entry(&pool, &foreign, &entry.id)
            .await
            .expect_err("foreign entry must read as missing");
        assert_eq!(hidden.code, "PORTFOLIO_ENTRY_NOT_FOUND");

        // A teacher who is also the owning student
        // cannot endorse their own entry.
        let owner_teacher = Caller {
            user_id: fixture.student_id.clone(),
            center_id: fixture.center_id.clone(),
            roles: vec!["TEACHER".to_string(), "STUDENT".to_string()],
        };
        let self_endorse = create_endorsement(&pool, &owner_teacher, &entry.id, None)
            .await
            .expect_err("self endorsement must be refused");
        assert_eq!(self_endorse.code, "PORTFOLIO_ENDORSEMENT_SELF");
    }
}
