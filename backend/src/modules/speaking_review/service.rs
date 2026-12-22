//! Service layer for the speaking grading /
//! AI review registry (feature 63): speaking
//! rubrics with criteria and maximum scores,
//! and grading sessions with an optional
//! student and class reference, a recording
//! reference plus SHA-256 hash, one
//! staff-recorded score and comment per
//! criterion, and a draft / submitted /
//! reviewed / returned / cancelled lifecycle.
//! Handlers authenticate and check the
//! permission; this layer re-checks the matrix
//! role from the caller's roles, so a custom
//! role holding a permission alone reaches
//! nothing.
//!
//! Boundary: the registry performs no speech
//! recognition, calls no external AI provider,
//! stores no audio file and asserts no
//! automatic score. Assignment rubrics,
//! examiner grading and the AI tutor keep their
//! own modules and are not duplicated here.
//!
//! Assumptions pending the owner's word: the
//! language codes, integer criterion scores,
//! criteria freezing once a rubric leaves
//! draft, student/class references stored as
//! ids without a foreign key, submit requiring
//! every criterion scored, and the roles.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::speaking_review::repository::{
    self, CriterionFields, CriterionRow, RubricFields, RubricRow, ScoreRow, SessionFields,
    SessionRow, SummaryRow,
};

pub const LANGUAGE_CODES: [&str; 6] = ["en", "vi", "zh", "ja", "ko", "other"];
pub const RUBRIC_STATUSES: [&str; 3] = ["draft", "active", "disabled"];
pub const SESSION_STATUSES: [&str; 5] = ["draft", "submitted", "reviewed", "returned", "cancelled"];

/// Roles that may read the registry.
const READER_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "EXAMINER",
];
/// Roles that may manage rubrics and grade
/// sessions.
const MANAGER_ROLES: [&str; 4] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "TEACHER", "EXAMINER"];

/// Authenticated caller with matrix roles, built
/// by the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn has_role(&self, roles: &[&str]) -> bool {
        self.roles.iter().any(|role| roles.contains(&role.as_str()))
    }

    fn is_reader(&self) -> bool {
        self.has_role(&READER_ROLES)
    }

    pub fn is_manager(&self) -> bool {
        self.has_role(&MANAGER_ROLES)
    }
}

fn require_reader(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_reader() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

fn require_manager(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_manager() {
        Ok(())
    } else {
        Err(permission_denied())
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

fn rubric_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SPEAKING_RUBRIC_NOT_FOUND",
        "The requested speaking rubric does not exist.",
    )
}

fn criterion_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SPEAKING_CRITERION_NOT_FOUND",
        "The requested rubric criterion does not exist.",
    )
}

fn session_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SPEAKING_SESSION_NOT_FOUND",
        "The requested speaking grading session does not exist.",
    )
}

fn score_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SPEAKING_SCORE_NOT_FOUND",
        "The requested criterion score does not exist.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SPEAKING_REVIEW_INVALID_TRANSITION",
        "The rubric, criterion or session cannot move to that state from its current state.",
    )
}

fn code_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "SPEAKING_RUBRIC_CODE_ALREADY_EXISTS",
        "Another speaking rubric of this center already uses that code.",
    )
}

fn criterion_order_taken() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "SPEAKING_CRITERION_ORDER_ALREADY_EXISTS",
        "Another criterion of this rubric already holds that sort order.",
    )
}

fn rubric_not_ready() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SPEAKING_RUBRIC_NOT_READY",
        "Add at least one criterion before activating the rubric.",
    )
}

fn rubric_not_active() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SPEAKING_RUBRIC_NOT_ACTIVE",
        "The rubric is not active; only an active rubric can grade a new session.",
    )
}

fn session_not_ready() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SPEAKING_SESSION_NOT_READY",
        "Score every criterion of the rubric before submitting the session.",
    )
}

fn score_out_of_range() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "SPEAKING_SCORE_OUT_OF_RANGE",
        "Score must be between 0 and the criterion maximum.",
    )
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

/// One speaking rubric stated by staff.
pub struct RubricInput {
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    pub language_code: Option<String>,
}

/// One criterion of a rubric, with its maximum
/// integer score.
pub struct CriterionInput {
    pub name: String,
    pub description: Option<String>,
    pub max_score: i32,
    pub sort_order: Option<i32>,
}

/// One grading session. The recording itself is
/// never uploaded here: only its reference and
/// SHA-256 hash are registered, and both must
/// be present together. Student and class are
/// optional references by id.
pub struct SessionInput {
    pub rubric_id: String,
    pub title: String,
    pub prompt_text: Option<String>,
    pub student_id: Option<String>,
    pub student_name: Option<String>,
    pub class_id: Option<String>,
    pub class_name: Option<String>,
    pub recording_reference: Option<String>,
    pub recording_hash_sha256: Option<String>,
    pub duration_seconds: Option<i32>,
}

/// One criterion score recorded by staff.
pub struct ScoreInput {
    pub score: i32,
    pub comment: Option<String>,
}

/// A review outcome: the optional overall
/// comment stays out of the audit row.
pub struct ReviewInput {
    pub overall_comment: Option<String>,
}

/// A return outcome; the reason is required and
/// stays out of the audit row.
pub struct ReturnInput {
    pub return_reason: String,
}

// ---------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------

fn clean_label(value: &str, max: usize, message: &'static str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if cleaned.is_empty() || cleaned.chars().count() > max {
        return Err(ApiError::validation(message));
    }
    Ok(cleaned)
}

fn clean_optional(
    value: Option<String>,
    max: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if cleaned.is_empty() {
                Ok(None)
            } else if cleaned.chars().count() > max {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(cleaned))
            }
        }
    }
}

fn clean_choice(
    value: Option<String>,
    allowed: &[&str],
    default: &str,
    message: &'static str,
) -> Result<String, ApiError> {
    match value {
        None => Ok(default.to_string()),
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if allowed.contains(&cleaned.as_str()) {
                Ok(cleaned)
            } else {
                Err(ApiError::validation(message))
            }
        }
    }
}

fn clean_required_choice(
    value: &str,
    allowed: &[&str],
    message: &'static str,
) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if allowed.contains(&cleaned.as_str()) {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(message))
    }
}

fn parse_id(value: &str) -> Result<String, ApiError> {
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation("The id must be a UUID."))
    }
}

fn clean_optional_id(
    value: Option<String>,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match clean_optional(value, 36, message)? {
        None => Ok(None),
        Some(cleaned) if uuid::Uuid::parse_str(&cleaned).is_ok() => Ok(Some(cleaned)),
        Some(_) => Err(ApiError::validation(message)),
    }
}

/// Rubric codes are stable registry numbers:
/// letters, digits, underscores and dashes,
/// starting with a letter or digit, kept in the
/// case staff stated (for example `SPK-IELTS-01`).
pub fn clean_code(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    let valid = (2..=80).contains(&cleaned.chars().count())
        && cleaned.chars().all(|ch| {
            ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '/' || ch == '.'
        })
        && cleaned
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric());
    if valid {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "code must be 2-80 letters, digits, underscores, dashes, slashes or dots.",
        ))
    }
}

/// A SHA-256 hash is exactly 64 hexadecimal
/// characters; it is normalized to lowercase so
/// the same recording always registers
/// identically.
pub fn clean_sha256(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_ascii_lowercase();
    if cleaned.len() == 64 && cleaned.chars().all(|ch| ch.is_ascii_hexdigit()) {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "recordingHashSha256 must be 64 hexadecimal characters.",
        ))
    }
}

/// Whether an integer criterion score fits the
/// criterion maximum.
pub fn score_in_range(score: i32, max_score: i32) -> bool {
    (0..=max_score).contains(&score)
}

async fn validate_rubric_fields(
    pool: &PgPool,
    caller: &Caller,
    input: RubricInput,
    except_id: Option<&str>,
) -> Result<RubricFields, ApiError> {
    let code = clean_code(&input.code)?;
    if repository::code_taken(pool, &caller.center_id, &code, except_id).await? {
        return Err(code_already_exists());
    }
    Ok(RubricFields {
        code,
        title: clean_label(&input.title, 200, "title must be 1-200 characters.")?,
        description: clean_optional(
            input.description,
            500,
            "description must be at most 500 characters.",
        )?,
        language_code: clean_choice(
            input.language_code,
            &LANGUAGE_CODES,
            "en",
            "languageCode must be en, vi, zh, ja, ko or other.",
        )?,
    })
}

async fn validate_criterion_fields(
    pool: &PgPool,
    caller: &Caller,
    rubric_id: &str,
    input: CriterionInput,
    except_id: Option<&str>,
) -> Result<CriterionFields, ApiError> {
    if !(1..=100).contains(&input.max_score) {
        return Err(ApiError::validation("maxScore must be between 1 and 100."));
    }
    let sort_order = input.sort_order.unwrap_or(1);
    if !(1..=50).contains(&sort_order) {
        return Err(ApiError::validation("sortOrder must be between 1 and 50."));
    }
    if repository::criterion_order_taken(pool, &caller.center_id, rubric_id, sort_order, except_id)
        .await?
    {
        return Err(criterion_order_taken());
    }
    Ok(CriterionFields {
        name: clean_label(&input.name, 160, "name must be 1-160 characters.")?,
        description: clean_optional(
            input.description,
            500,
            "description must be at most 500 characters.",
        )?,
        max_score: input.max_score,
        sort_order,
    })
}

fn validate_session_fields(input: SessionInput) -> Result<SessionFields, ApiError> {
    let recording_reference = clean_optional(
        input.recording_reference,
        500,
        "recordingReference must be at most 500 characters.",
    )?;
    let recording_hash_sha256 = match clean_optional(
        input.recording_hash_sha256,
        64,
        "recordingHashSha256 must be 64 hexadecimal characters.",
    )? {
        None => None,
        Some(raw) => Some(clean_sha256(&raw)?),
    };
    if recording_reference.is_none() != recording_hash_sha256.is_none() {
        return Err(ApiError::validation(
            "recordingReference and recordingHashSha256 must be stated together.",
        ));
    }
    if let Some(duration) = input.duration_seconds {
        if !(1..=86400).contains(&duration) {
            return Err(ApiError::validation(
                "durationSeconds must be between 1 and 86400.",
            ));
        }
    }
    Ok(SessionFields {
        rubric_id: parse_id(&input.rubric_id).map_err(|_| rubric_not_found())?,
        title: clean_label(&input.title, 200, "title must be 1-200 characters.")?,
        prompt_text: clean_optional(
            input.prompt_text,
            2000,
            "promptText must be at most 2000 characters.",
        )?,
        student_id: clean_optional_id(input.student_id, "studentId must be a UUID.")?,
        student_name: clean_optional(
            input.student_name,
            160,
            "studentName must be at most 160 characters.",
        )?,
        class_id: clean_optional_id(input.class_id, "classId must be a UUID.")?,
        class_name: clean_optional(
            input.class_name,
            160,
            "className must be at most 160 characters.",
        )?,
        recording_reference,
        recording_hash_sha256,
        duration_seconds: input.duration_seconds,
    })
}

// ---------------------------------------------------------------------
// Rubrics
// ---------------------------------------------------------------------

pub async fn list_rubrics(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RubricRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &RUBRIC_STATUSES,
            "status must be draft, active or disabled.",
        )?;
    }
    repository::list_rubrics(pool, &caller.center_id, status, limit, offset).await
}

pub async fn get_rubric(
    pool: &PgPool,
    caller: &Caller,
    rubric_id: &str,
) -> Result<RubricRow, ApiError> {
    require_reader(caller)?;
    let rubric_id = parse_id(rubric_id).map_err(|_| rubric_not_found())?;
    repository::get_rubric(pool, &caller.center_id, &rubric_id)
        .await?
        .ok_or_else(rubric_not_found)
}

pub async fn create_rubric(
    pool: &PgPool,
    caller: &Caller,
    input: RubricInput,
) -> Result<RubricRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_rubric_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let rubric_id =
        repository::insert_rubric_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.rubric_created",
        "speaking_rubric",
        &rubric_id,
        serde_json::json!({
            "languageCode": fields.language_code,
            "status": "draft",
        }),
    )
    .await?;
    tx.commit().await?;
    get_rubric(pool, caller, &rubric_id).await
}

/// Replaces one draft rubric. Once active, the
/// rubric and its criteria freeze so recorded
/// scores keep the maximum they were graded
/// against.
pub async fn update_rubric(
    pool: &PgPool,
    caller: &Caller,
    rubric_id: &str,
    input: RubricInput,
) -> Result<RubricRow, ApiError> {
    require_manager(caller)?;
    let rubric_id = parse_id(rubric_id).map_err(|_| rubric_not_found())?;
    let fields = validate_rubric_fields(pool, caller, input, Some(&rubric_id)).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_rubric_tx(&mut tx, &caller.center_id, &rubric_id)
        .await?
        .ok_or_else(rubric_not_found)?;
    if locked.status != "draft" {
        return Err(invalid_transition());
    }
    repository::update_rubric_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &rubric_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.rubric_updated",
        "speaking_rubric",
        &rubric_id,
        serde_json::json!({
            "languageCode": fields.language_code,
            "status": locked.status,
            "criteriaTotal": locked.criteria_total,
        }),
    )
    .await?;
    tx.commit().await?;
    get_rubric(pool, caller, &rubric_id).await
}

/// Activates one draft or disabled rubric; it
/// needs at least one criterion.
pub async fn activate_rubric(
    pool: &PgPool,
    caller: &Caller,
    rubric_id: &str,
) -> Result<RubricRow, ApiError> {
    require_manager(caller)?;
    let rubric_id = parse_id(rubric_id).map_err(|_| rubric_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_rubric_tx(&mut tx, &caller.center_id, &rubric_id)
        .await?
        .ok_or_else(rubric_not_found)?;
    if !matches!(locked.status.as_str(), "draft" | "disabled") {
        return Err(invalid_transition());
    }
    if locked.criteria_total < 1 {
        return Err(rubric_not_ready());
    }
    repository::set_rubric_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &rubric_id,
        "active",
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.rubric_activated",
        "speaking_rubric",
        &rubric_id,
        serde_json::json!({
            "languageCode": locked.language_code,
            "status": "active",
            "criteriaTotal": locked.criteria_total,
        }),
    )
    .await?;
    tx.commit().await?;
    get_rubric(pool, caller, &rubric_id).await
}

/// Disables one active rubric; sessions already
/// graded against it stay as history.
pub async fn disable_rubric(
    pool: &PgPool,
    caller: &Caller,
    rubric_id: &str,
) -> Result<RubricRow, ApiError> {
    require_manager(caller)?;
    let rubric_id = parse_id(rubric_id).map_err(|_| rubric_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_rubric_tx(&mut tx, &caller.center_id, &rubric_id)
        .await?
        .ok_or_else(rubric_not_found)?;
    if locked.status != "active" {
        return Err(invalid_transition());
    }
    repository::set_rubric_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &rubric_id,
        "disabled",
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.rubric_disabled",
        "speaking_rubric",
        &rubric_id,
        serde_json::json!({
            "languageCode": locked.language_code,
            "status": "disabled",
            "sessionsTotal": locked.sessions_total,
        }),
    )
    .await?;
    tx.commit().await?;
    get_rubric(pool, caller, &rubric_id).await
}

/// Soft-deletes one draft or disabled rubric.
pub async fn delete_rubric(
    pool: &PgPool,
    caller: &Caller,
    rubric_id: &str,
) -> Result<RubricRow, ApiError> {
    require_manager(caller)?;
    let rubric_id = parse_id(rubric_id).map_err(|_| rubric_not_found())?;
    let rubric = get_rubric(pool, caller, &rubric_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_rubric_tx(&mut tx, &caller.center_id, &rubric_id)
        .await?
        .ok_or_else(rubric_not_found)?;
    if !matches!(locked.status.as_str(), "draft" | "disabled") {
        return Err(invalid_transition());
    }
    repository::delete_rubric_tx(&mut tx, &caller.center_id, &caller.user_id, &rubric_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.rubric_deleted",
        "speaking_rubric",
        &rubric_id,
        serde_json::json!({
            "languageCode": locked.language_code,
            "status": locked.status,
            "criteriaTotal": locked.criteria_total,
            "sessionsTotal": locked.sessions_total,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(rubric)
}

// ---------------------------------------------------------------------
// Criteria
// ---------------------------------------------------------------------

pub async fn list_criteria(
    pool: &PgPool,
    caller: &Caller,
    rubric_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<CriterionRow>, i64), ApiError> {
    require_reader(caller)?;
    let rubric = get_rubric(pool, caller, rubric_id).await?;
    repository::list_criteria(pool, &caller.center_id, &rubric.id, limit, offset).await
}

pub async fn get_criterion(
    pool: &PgPool,
    caller: &Caller,
    criterion_id: &str,
) -> Result<CriterionRow, ApiError> {
    require_reader(caller)?;
    let criterion_id = parse_id(criterion_id).map_err(|_| criterion_not_found())?;
    repository::get_criterion(pool, &caller.center_id, &criterion_id)
        .await?
        .ok_or_else(criterion_not_found)
}

/// Adds one criterion to a draft rubric; the
/// criterion list freezes once the rubric is
/// activated.
pub async fn create_criterion(
    pool: &PgPool,
    caller: &Caller,
    rubric_id: &str,
    input: CriterionInput,
) -> Result<CriterionRow, ApiError> {
    require_manager(caller)?;
    let rubric_id = parse_id(rubric_id).map_err(|_| rubric_not_found())?;
    let fields = validate_criterion_fields(pool, caller, &rubric_id, input, None).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_rubric_tx(&mut tx, &caller.center_id, &rubric_id)
        .await?
        .ok_or_else(rubric_not_found)?;
    if locked.status != "draft" {
        return Err(invalid_transition());
    }
    let criterion_id = repository::insert_criterion_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &rubric_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.criterion_added",
        "speaking_rubric_criterion",
        &criterion_id,
        serde_json::json!({
            "languageCode": locked.language_code,
            "sortOrder": fields.sort_order,
        }),
    )
    .await?;
    tx.commit().await?;
    get_criterion(pool, caller, &criterion_id).await
}

/// Replaces one criterion of a draft rubric.
pub async fn update_criterion(
    pool: &PgPool,
    caller: &Caller,
    criterion_id: &str,
    input: CriterionInput,
) -> Result<CriterionRow, ApiError> {
    require_manager(caller)?;
    let criterion_id = parse_id(criterion_id).map_err(|_| criterion_not_found())?;
    let existing = get_criterion(pool, caller, &criterion_id).await?;
    let fields = validate_criterion_fields(
        pool,
        caller,
        &existing.rubric_id,
        input,
        Some(&criterion_id),
    )
    .await?;
    let mut tx = pool.begin().await?;
    let locked_criterion = repository::lock_criterion_tx(&mut tx, &caller.center_id, &criterion_id)
        .await?
        .ok_or_else(criterion_not_found)?;
    let locked =
        repository::lock_rubric_tx(&mut tx, &caller.center_id, &locked_criterion.rubric_id)
            .await?
            .ok_or_else(rubric_not_found)?;
    if locked.status != "draft" {
        return Err(invalid_transition());
    }
    repository::update_criterion_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &criterion_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.criterion_updated",
        "speaking_rubric_criterion",
        &criterion_id,
        serde_json::json!({
            "languageCode": locked.language_code,
            "sortOrder": fields.sort_order,
        }),
    )
    .await?;
    tx.commit().await?;
    get_criterion(pool, caller, &criterion_id).await
}

/// Soft-deletes one criterion of a draft rubric.
pub async fn delete_criterion(
    pool: &PgPool,
    caller: &Caller,
    criterion_id: &str,
) -> Result<CriterionRow, ApiError> {
    require_manager(caller)?;
    let criterion_id = parse_id(criterion_id).map_err(|_| criterion_not_found())?;
    let criterion = get_criterion(pool, caller, &criterion_id).await?;
    let mut tx = pool.begin().await?;
    let locked_criterion = repository::lock_criterion_tx(&mut tx, &caller.center_id, &criterion_id)
        .await?
        .ok_or_else(criterion_not_found)?;
    let locked =
        repository::lock_rubric_tx(&mut tx, &caller.center_id, &locked_criterion.rubric_id)
            .await?
            .ok_or_else(rubric_not_found)?;
    if locked.status != "draft" {
        return Err(invalid_transition());
    }
    repository::delete_criterion_tx(&mut tx, &caller.center_id, &caller.user_id, &criterion_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.criterion_deleted",
        "speaking_rubric_criterion",
        &criterion_id,
        serde_json::json!({
            "languageCode": locked.language_code,
            "sortOrder": locked_criterion.sort_order,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(criterion)
}

// ---------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------

pub async fn list_sessions(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    rubric_id: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SessionRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &SESSION_STATUSES,
            "status must be draft, submitted, reviewed, returned or cancelled.",
        )?;
    }
    let rubric_id = match rubric_id {
        None => None,
        Some(raw) => Some(parse_id(raw).map_err(|_| rubric_not_found())?),
    };
    repository::list_sessions(
        pool,
        &caller.center_id,
        status,
        rubric_id.as_deref(),
        limit,
        offset,
    )
    .await
}

pub async fn get_session(
    pool: &PgPool,
    caller: &Caller,
    session_id: &str,
) -> Result<SessionRow, ApiError> {
    require_reader(caller)?;
    let session_id = parse_id(session_id).map_err(|_| session_not_found())?;
    repository::get_session(pool, &caller.center_id, &session_id)
        .await?
        .ok_or_else(session_not_found)
}

/// Creates one draft session against an active
/// rubric.
pub async fn create_session(
    pool: &PgPool,
    caller: &Caller,
    input: SessionInput,
) -> Result<SessionRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_session_fields(input)?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_rubric_tx(&mut tx, &caller.center_id, &fields.rubric_id)
        .await?
        .ok_or_else(rubric_not_found)?;
    if locked.status != "active" {
        return Err(rubric_not_active());
    }
    let session_id =
        repository::insert_session_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.session_created",
        "speaking_review_session",
        &session_id,
        serde_json::json!({
            "languageCode": locked.language_code,
            "status": "draft",
            "criteriaTotal": locked.criteria_total,
            "hasRecording": fields.recording_reference.is_some(),
            "hasStudent": fields.student_id.is_some()
                || fields.student_name.is_some(),
            "hasClass": fields.class_id.is_some()
                || fields.class_name.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_session(pool, caller, &session_id).await
}

/// Replaces one draft or returned session. The
/// rubric never changes: scores already
/// recorded point at its criteria.
pub async fn update_session(
    pool: &PgPool,
    caller: &Caller,
    session_id: &str,
    input: SessionInput,
) -> Result<SessionRow, ApiError> {
    require_manager(caller)?;
    let session_id = parse_id(session_id).map_err(|_| session_not_found())?;
    let fields = validate_session_fields(input)?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_session_tx(&mut tx, &caller.center_id, &session_id)
        .await?
        .ok_or_else(session_not_found)?;
    if fields.rubric_id != locked.rubric_id {
        return Err(ApiError::validation(
            "rubricId cannot change after the session is created.",
        ));
    }
    if !matches!(locked.status.as_str(), "draft" | "returned") {
        return Err(invalid_transition());
    }
    repository::update_session_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &session_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.session_updated",
        "speaking_review_session",
        &session_id,
        serde_json::json!({
            "status": locked.status,
            "criteriaTotal": locked.criteria_total,
            "scoresTotal": locked.scores_total,
            "hasRecording": fields.recording_reference.is_some(),
            "hasStudent": fields.student_id.is_some()
                || fields.student_name.is_some(),
            "hasClass": fields.class_id.is_some()
                || fields.class_name.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_session(pool, caller, &session_id).await
}

/// Submits one draft or returned session for
/// review; every criterion of the rubric must
/// carry a score.
pub async fn submit_session(
    pool: &PgPool,
    caller: &Caller,
    session_id: &str,
) -> Result<SessionRow, ApiError> {
    require_manager(caller)?;
    let session_id = parse_id(session_id).map_err(|_| session_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_session_tx(&mut tx, &caller.center_id, &session_id)
        .await?
        .ok_or_else(session_not_found)?;
    if !matches!(locked.status.as_str(), "draft" | "returned") {
        return Err(invalid_transition());
    }
    if locked.criteria_total < 1 || locked.scores_total < locked.criteria_total {
        return Err(session_not_ready());
    }
    repository::set_session_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &session_id,
        "submitted",
        None,
        None,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.session_submitted",
        "speaking_review_session",
        &session_id,
        serde_json::json!({
            "status": "submitted",
            "criteriaTotal": locked.criteria_total,
            "scoresTotal": locked.scores_total,
        }),
    )
    .await?;
    tx.commit().await?;
    get_session(pool, caller, &session_id).await
}

/// Reviews one submitted session, optionally
/// recording the overall comment.
pub async fn review_session(
    pool: &PgPool,
    caller: &Caller,
    session_id: &str,
    input: ReviewInput,
) -> Result<SessionRow, ApiError> {
    require_manager(caller)?;
    let overall_comment = clean_optional(
        input.overall_comment,
        2000,
        "overallComment must be at most 2000 characters.",
    )?;
    let session_id = parse_id(session_id).map_err(|_| session_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_session_tx(&mut tx, &caller.center_id, &session_id)
        .await?
        .ok_or_else(session_not_found)?;
    if locked.status != "submitted" {
        return Err(invalid_transition());
    }
    repository::set_session_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &session_id,
        "reviewed",
        overall_comment.as_deref(),
        None,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.session_reviewed",
        "speaking_review_session",
        &session_id,
        serde_json::json!({
            "status": "reviewed",
            "criteriaTotal": locked.criteria_total,
            "scoresTotal": locked.scores_total,
            "hasOverallComment": overall_comment.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_session(pool, caller, &session_id).await
}

/// Returns one submitted session for rework,
/// with the required reason.
pub async fn return_session(
    pool: &PgPool,
    caller: &Caller,
    session_id: &str,
    input: ReturnInput,
) -> Result<SessionRow, ApiError> {
    require_manager(caller)?;
    let return_reason = clean_label(
        &input.return_reason,
        500,
        "returnReason must be 1-500 characters.",
    )?;
    let session_id = parse_id(session_id).map_err(|_| session_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_session_tx(&mut tx, &caller.center_id, &session_id)
        .await?
        .ok_or_else(session_not_found)?;
    if locked.status != "submitted" {
        return Err(invalid_transition());
    }
    repository::set_session_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &session_id,
        "returned",
        None,
        Some(&return_reason),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.session_returned",
        "speaking_review_session",
        &session_id,
        serde_json::json!({
            "status": "returned",
            "criteriaTotal": locked.criteria_total,
            "scoresTotal": locked.scores_total,
        }),
    )
    .await?;
    tx.commit().await?;
    get_session(pool, caller, &session_id).await
}

/// Cancels one draft, submitted or returned
/// session; a reviewed session is history.
pub async fn cancel_session(
    pool: &PgPool,
    caller: &Caller,
    session_id: &str,
) -> Result<SessionRow, ApiError> {
    require_manager(caller)?;
    let session_id = parse_id(session_id).map_err(|_| session_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_session_tx(&mut tx, &caller.center_id, &session_id)
        .await?
        .ok_or_else(session_not_found)?;
    if !matches!(locked.status.as_str(), "draft" | "submitted" | "returned") {
        return Err(invalid_transition());
    }
    repository::set_session_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &session_id,
        "cancelled",
        None,
        None,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.session_cancelled",
        "speaking_review_session",
        &session_id,
        serde_json::json!({
            "status": "cancelled",
            "criteriaTotal": locked.criteria_total,
            "scoresTotal": locked.scores_total,
        }),
    )
    .await?;
    tx.commit().await?;
    get_session(pool, caller, &session_id).await
}

/// Soft-deletes one draft or cancelled session.
pub async fn delete_session(
    pool: &PgPool,
    caller: &Caller,
    session_id: &str,
) -> Result<SessionRow, ApiError> {
    require_manager(caller)?;
    let session_id = parse_id(session_id).map_err(|_| session_not_found())?;
    let session = get_session(pool, caller, &session_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_session_tx(&mut tx, &caller.center_id, &session_id)
        .await?
        .ok_or_else(session_not_found)?;
    if !matches!(locked.status.as_str(), "draft" | "cancelled") {
        return Err(invalid_transition());
    }
    repository::delete_session_tx(&mut tx, &caller.center_id, &caller.user_id, &session_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.session_deleted",
        "speaking_review_session",
        &session_id,
        serde_json::json!({
            "status": locked.status,
            "criteriaTotal": locked.criteria_total,
            "scoresTotal": locked.scores_total,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(session)
}

// ---------------------------------------------------------------------
// Scores
// ---------------------------------------------------------------------

pub async fn list_scores(
    pool: &PgPool,
    caller: &Caller,
    session_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ScoreRow>, i64), ApiError> {
    require_reader(caller)?;
    let session = get_session(pool, caller, session_id).await?;
    repository::list_scores(pool, &caller.center_id, &session.id, limit, offset).await
}

pub async fn get_score(
    pool: &PgPool,
    caller: &Caller,
    score_id: &str,
) -> Result<ScoreRow, ApiError> {
    require_reader(caller)?;
    let score_id = parse_id(score_id).map_err(|_| score_not_found())?;
    repository::get_score(pool, &caller.center_id, &score_id)
        .await?
        .ok_or_else(score_not_found)
}

/// Creates or replaces the score of one
/// criterion of a draft or returned session.
/// The criterion must belong to the session
/// rubric and the score must fit its maximum.
pub async fn upsert_score(
    pool: &PgPool,
    caller: &Caller,
    session_id: &str,
    criterion_id: &str,
    input: ScoreInput,
) -> Result<ScoreRow, ApiError> {
    require_manager(caller)?;
    let comment = clean_optional(
        input.comment,
        1000,
        "comment must be at most 1000 characters.",
    )?;
    let session_id = parse_id(session_id).map_err(|_| session_not_found())?;
    let criterion_id = parse_id(criterion_id).map_err(|_| criterion_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_session_tx(&mut tx, &caller.center_id, &session_id)
        .await?
        .ok_or_else(session_not_found)?;
    if !matches!(locked.status.as_str(), "draft" | "returned") {
        return Err(invalid_transition());
    }
    let locked_criterion = repository::lock_criterion_tx(&mut tx, &caller.center_id, &criterion_id)
        .await?
        .ok_or_else(criterion_not_found)?;
    if locked_criterion.rubric_id != locked.rubric_id {
        return Err(criterion_not_found());
    }
    if !score_in_range(input.score, locked_criterion.max_score) {
        return Err(score_out_of_range());
    }
    let score_id = repository::upsert_score_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &session_id,
        &criterion_id,
        input.score,
        comment.as_deref(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.score_recorded",
        "speaking_review_score",
        &score_id,
        serde_json::json!({
            "status": locked.status,
            "sortOrder": locked_criterion.sort_order,
            "hasComment": comment.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_score(pool, caller, &score_id).await
}

/// Soft-deletes one score of a draft or
/// returned session.
pub async fn delete_score(
    pool: &PgPool,
    caller: &Caller,
    score_id: &str,
) -> Result<ScoreRow, ApiError> {
    require_manager(caller)?;
    let score_id = parse_id(score_id).map_err(|_| score_not_found())?;
    let score = get_score(pool, caller, &score_id).await?;
    let mut tx = pool.begin().await?;
    let locked_score = repository::lock_score_tx(&mut tx, &caller.center_id, &score_id)
        .await?
        .ok_or_else(score_not_found)?;
    let locked = repository::lock_session_tx(&mut tx, &caller.center_id, &locked_score.session_id)
        .await?
        .ok_or_else(session_not_found)?;
    if !matches!(locked.status.as_str(), "draft" | "returned") {
        return Err(invalid_transition());
    }
    repository::delete_score_tx(&mut tx, &caller.center_id, &caller.user_id, &score_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "speaking_review.score_deleted",
        "speaking_review_score",
        &score_id,
        serde_json::json!({
            "status": locked.status,
            "scoresTotal": locked.scores_total,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(score)
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_validation() {
        assert_eq!(clean_code(" SPK-IELTS-01 ").unwrap(), "SPK-IELTS-01");
        assert_eq!(clean_code("SPK/2026.12").unwrap(), "SPK/2026.12");
        assert!(clean_code("-leading").is_err());
        assert!(clean_code("có dấu").is_err());
        assert!(clean_code("x").is_err());
        assert!(clean_code("has space").is_err());
    }

    #[test]
    fn sha256_validation() {
        let hash = "a".repeat(64);
        assert_eq!(clean_sha256(&hash.to_ascii_uppercase()).unwrap(), hash);
        assert!(clean_sha256(&"a".repeat(63)).is_err());
        assert!(clean_sha256(&"g".repeat(64)).is_err());
        assert!(clean_sha256("").is_err());
    }

    #[test]
    fn score_range_validation() {
        assert!(score_in_range(0, 25));
        assert!(score_in_range(25, 25));
        assert!(!score_in_range(26, 25));
        assert!(!score_in_range(-1, 25));
    }

    #[test]
    fn optional_id_validation() {
        let id = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            clean_optional_id(Some(id.clone()), "studentId must be a UUID.")
                .unwrap()
                .as_deref(),
            Some(id.as_str())
        );
        assert_eq!(
            clean_optional_id(Some("  ".to_string()), "studentId must be a UUID.").unwrap(),
            None
        );
        assert!(
            clean_optional_id(Some("not-a-uuid".to_string()), "studentId must be a UUID.").is_err()
        );
    }

    #[test]
    fn session_recording_pair_validation() {
        let base = || SessionInput {
            rubric_id: uuid::Uuid::new_v4().to_string(),
            title: "Speaking part 1".to_string(),
            prompt_text: None,
            student_id: None,
            student_name: None,
            class_id: None,
            class_name: None,
            recording_reference: None,
            recording_hash_sha256: None,
            duration_seconds: None,
        };
        assert!(validate_session_fields(base()).is_ok());
        let mut only_reference = base();
        only_reference.recording_reference = Some("drive://speaking/a.m4a".to_string());
        assert!(validate_session_fields(only_reference).is_err());
        let mut only_hash = base();
        only_hash.recording_hash_sha256 = Some("a".repeat(64));
        assert!(validate_session_fields(only_hash).is_err());
        let mut bad_duration = base();
        bad_duration.duration_seconds = Some(0);
        assert!(validate_session_fields(bad_duration).is_err());
    }
}

/// Database-backed scenario tests. They are
/// ignored in the plain unit run and executed by
/// the CI `Integration (real PostgreSQL)` job
/// against its ephemeral database
/// (`DATABASE_URL`), where startup has already
/// applied every migration. Each test seeds its
/// own center so tests stay parallel-safe.
#[cfg(test)]
mod integration_tests {
    use super::*;

    #[expect(
        clippy::struct_field_names,
        reason = "every fixture field is the id of the seeded row it names"
    )]
    struct Fixture {
        center_id: String,
        teacher_id: String,
        coordinator_id: String,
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
        let slug = format!("speaking-review-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Speaking Review Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [("teacher", "TEACHER"), ("coordinator", "CLASS_COORDINATOR")] {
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
            teacher_id: user_ids[0].clone(),
            coordinator_id: user_ids[1].clone(),
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, role: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec![role.to_string()],
        }
    }

    fn rubric_input(code: &str) -> RubricInput {
        RubricInput {
            code: code.to_string(),
            title: "IELTS Speaking".to_string(),
            description: None,
            language_code: Some("en".to_string()),
        }
    }

    fn criterion_input(name: &str, max_score: i32, order: i32) -> CriterionInput {
        CriterionInput {
            name: name.to_string(),
            description: None,
            max_score,
            sort_order: Some(order),
        }
    }

    fn session_input(rubric_id: &str) -> SessionInput {
        SessionInput {
            rubric_id: rubric_id.to_string(),
            title: "Speaking part 1".to_string(),
            prompt_text: Some("Describe your hometown.".to_string()),
            student_id: Some(uuid::Uuid::new_v4().to_string()),
            student_name: Some("Nguyễn Văn A".to_string()),
            class_id: Some(uuid::Uuid::new_v4().to_string()),
            class_name: Some("IELTS 6.5".to_string()),
            recording_reference: Some("drive://speaking/a.m4a".to_string()),
            recording_hash_sha256: Some("a".repeat(64)),
            duration_seconds: Some(180),
        }
    }

    /// Builds an active rubric with two criteria
    /// (25 + 25) and returns rubric and criteria.
    async fn active_rubric(
        pool: &PgPool,
        teacher: &Caller,
        code: &str,
    ) -> (RubricRow, CriterionRow, CriterionRow) {
        let rubric = create_rubric(pool, teacher, rubric_input(code))
            .await
            .expect("create rubric");
        let fluency =
            create_criterion(pool, teacher, &rubric.id, criterion_input("Fluency", 25, 1))
                .await
                .expect("add criterion");
        let pronunciation = create_criterion(
            pool,
            teacher,
            &rubric.id,
            criterion_input("Pronunciation", 25, 2),
        )
        .await
        .expect("add criterion");
        let rubric = activate_rubric(pool, teacher, &rubric.id)
            .await
            .expect("activate rubric");
        (rubric, fluency, pronunciation)
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn grading_lifecycle_flow() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let teacher = caller(&fixture, &fixture.teacher_id, "TEACHER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // Coordinators read but never manage.
        let denied = create_rubric(&pool, &coordinator, rubric_input("SPK-01"))
            .await
            .expect_err("coordinator cannot manage rubrics");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let rubric = create_rubric(&pool, &teacher, rubric_input("SPK-01"))
            .await
            .expect("create rubric");
        assert_eq!(rubric.status, "draft");
        let duplicate = create_rubric(&pool, &teacher, rubric_input("SPK-01"))
            .await
            .expect_err("duplicate code rejected");
        assert_eq!(duplicate.code, "SPEAKING_RUBRIC_CODE_ALREADY_EXISTS");

        // Activation needs at least one criterion,
        // and a draft rubric grades nothing.
        let not_ready = activate_rubric(&pool, &teacher, &rubric.id)
            .await
            .expect_err("rubric without criteria cannot activate");
        assert_eq!(not_ready.code, "SPEAKING_RUBRIC_NOT_READY");
        let not_active = create_session(&pool, &teacher, session_input(&rubric.id))
            .await
            .expect_err("draft rubric cannot grade a session");
        assert_eq!(not_active.code, "SPEAKING_RUBRIC_NOT_ACTIVE");

        let fluency = create_criterion(
            &pool,
            &teacher,
            &rubric.id,
            criterion_input("Fluency", 25, 1),
        )
        .await
        .expect("add criterion");
        let pronunciation = create_criterion(
            &pool,
            &teacher,
            &rubric.id,
            criterion_input("Pronunciation", 25, 2),
        )
        .await
        .expect("add criterion");
        let taken = create_criterion(
            &pool,
            &teacher,
            &rubric.id,
            criterion_input("Vocabulary", 25, 2),
        )
        .await
        .expect_err("duplicate sort order rejected");
        assert_eq!(taken.code, "SPEAKING_CRITERION_ORDER_ALREADY_EXISTS");

        let rubric = activate_rubric(&pool, &teacher, &rubric.id)
            .await
            .expect("activate rubric");
        assert_eq!(rubric.status, "active");
        assert_eq!(rubric.criteria_total, 2);
        assert_eq!(rubric.max_total_score, 50);

        // The rubric and its criteria freeze once
        // active.
        let frozen = create_criterion(
            &pool,
            &teacher,
            &rubric.id,
            criterion_input("Vocabulary", 25, 3),
        )
        .await
        .expect_err("active rubric rejects new criteria");
        assert_eq!(frozen.code, "SPEAKING_REVIEW_INVALID_TRANSITION");
        let frozen = update_rubric(&pool, &teacher, &rubric.id, rubric_input("SPK-02"))
            .await
            .expect_err("active rubric cannot be edited");
        assert_eq!(frozen.code, "SPEAKING_REVIEW_INVALID_TRANSITION");

        let session = create_session(&pool, &teacher, session_input(&rubric.id))
            .await
            .expect("create session");
        assert_eq!(session.status, "draft");
        assert_eq!(session.criteria_total, 2);
        assert_eq!(session.max_total_score, 50);
        assert_eq!(session.total_score, 0);

        // Submitting needs every criterion scored,
        // and a score must fit its maximum.
        let not_ready = submit_session(&pool, &teacher, &session.id)
            .await
            .expect_err("unscored session cannot submit");
        assert_eq!(not_ready.code, "SPEAKING_SESSION_NOT_READY");
        let out_of_range = upsert_score(
            &pool,
            &teacher,
            &session.id,
            &fluency.id,
            ScoreInput {
                score: 26,
                comment: None,
            },
        )
        .await
        .expect_err("score above maximum rejected");
        assert_eq!(out_of_range.code, "SPEAKING_SCORE_OUT_OF_RANGE");

        upsert_score(
            &pool,
            &teacher,
            &session.id,
            &fluency.id,
            ScoreInput {
                score: 20,
                comment: Some("Trôi chảy".to_string()),
            },
        )
        .await
        .expect("score fluency");
        let not_ready = submit_session(&pool, &teacher, &session.id)
            .await
            .expect_err("half-scored session cannot submit");
        assert_eq!(not_ready.code, "SPEAKING_SESSION_NOT_READY");
        upsert_score(
            &pool,
            &teacher,
            &session.id,
            &pronunciation.id,
            ScoreInput {
                score: 18,
                comment: None,
            },
        )
        .await
        .expect("score pronunciation");
        // Re-scoring the same criterion replaces
        // the live score instead of adding a row.
        upsert_score(
            &pool,
            &teacher,
            &session.id,
            &pronunciation.id,
            ScoreInput {
                score: 19,
                comment: Some("Cải thiện rõ".to_string()),
            },
        )
        .await
        .expect("re-score pronunciation");
        let graded = get_session(&pool, &coordinator, &session.id)
            .await
            .expect("coordinator reads session");
        assert_eq!(graded.scores_total, 2);
        assert_eq!(graded.total_score, 39);

        let submitted = submit_session(&pool, &teacher, &session.id)
            .await
            .expect("submit session");
        assert_eq!(submitted.status, "submitted");
        assert!(submitted.submitted_at.is_some());

        // A submitted session is frozen for scores
        // and edits until it is returned.
        let frozen = upsert_score(
            &pool,
            &teacher,
            &session.id,
            &fluency.id,
            ScoreInput {
                score: 21,
                comment: None,
            },
        )
        .await
        .expect_err("submitted session rejects score changes");
        assert_eq!(frozen.code, "SPEAKING_REVIEW_INVALID_TRANSITION");

        let returned = return_session(
            &pool,
            &teacher,
            &session.id,
            ReturnInput {
                return_reason: "Chấm lại phát âm".to_string(),
            },
        )
        .await
        .expect("return session");
        assert_eq!(returned.status, "returned");
        assert_eq!(returned.return_reason.as_deref(), Some("Chấm lại phát âm"));

        upsert_score(
            &pool,
            &teacher,
            &session.id,
            &pronunciation.id,
            ScoreInput {
                score: 20,
                comment: None,
            },
        )
        .await
        .expect("re-score after return");
        submit_session(&pool, &teacher, &session.id)
            .await
            .expect("resubmit session");
        let reviewed = review_session(
            &pool,
            &teacher,
            &session.id,
            ReviewInput {
                overall_comment: Some("Đạt yêu cầu".to_string()),
            },
        )
        .await
        .expect("review session");
        assert_eq!(reviewed.status, "reviewed");
        assert!(reviewed.reviewed_at.is_some());
        assert_eq!(reviewed.total_score, 40);
        assert_eq!(reviewed.return_reason, None);

        // A reviewed session is history: no cancel,
        // no delete.
        let blocked = cancel_session(&pool, &teacher, &session.id)
            .await
            .expect_err("reviewed session cannot be cancelled");
        assert_eq!(blocked.code, "SPEAKING_REVIEW_INVALID_TRANSITION");
        let blocked = delete_session(&pool, &teacher, &session.id)
            .await
            .expect_err("reviewed session cannot be deleted");
        assert_eq!(blocked.code, "SPEAKING_REVIEW_INVALID_TRANSITION");

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.rubrics_total, 1);
        assert_eq!(summary.rubrics_active, 1);
        assert_eq!(summary.criteria_total, 2);
        assert_eq!(summary.sessions_total, 1);
        assert_eq!(summary.sessions_reviewed, 1);
        assert_eq!(summary.scores_total, 2);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn disable_cancel_and_delete_flow() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let teacher = caller(&fixture, &fixture.teacher_id, "TEACHER");

        let (rubric, fluency, _pronunciation) = active_rubric(&pool, &teacher, "SPK-01").await;
        let session = create_session(&pool, &teacher, session_input(&rubric.id))
            .await
            .expect("create session");
        let score = upsert_score(
            &pool,
            &teacher,
            &session.id,
            &fluency.id,
            ScoreInput {
                score: 10,
                comment: None,
            },
        )
        .await
        .expect("score criterion");
        delete_score(&pool, &teacher, &score.id)
            .await
            .expect("delete score");
        let cleared = get_session(&pool, &teacher, &session.id)
            .await
            .expect("session after score delete");
        assert_eq!(cleared.scores_total, 0);
        assert_eq!(cleared.total_score, 0);

        let cancelled = cancel_session(&pool, &teacher, &session.id)
            .await
            .expect("cancel draft session");
        assert_eq!(cancelled.status, "cancelled");
        delete_session(&pool, &teacher, &session.id)
            .await
            .expect("delete cancelled session");
        let gone = get_session(&pool, &teacher, &session.id)
            .await
            .expect_err("deleted session hidden");
        assert_eq!(gone.code, "SPEAKING_SESSION_NOT_FOUND");

        // A disabled rubric grades no new session
        // and can be deleted; an active one cannot.
        let blocked = delete_rubric(&pool, &teacher, &rubric.id)
            .await
            .expect_err("active rubric cannot be deleted");
        assert_eq!(blocked.code, "SPEAKING_REVIEW_INVALID_TRANSITION");
        let disabled = disable_rubric(&pool, &teacher, &rubric.id)
            .await
            .expect("disable rubric");
        assert_eq!(disabled.status, "disabled");
        let not_active = create_session(&pool, &teacher, session_input(&rubric.id))
            .await
            .expect_err("disabled rubric cannot grade a session");
        assert_eq!(not_active.code, "SPEAKING_RUBRIC_NOT_ACTIVE");
        delete_rubric(&pool, &teacher, &rubric.id)
            .await
            .expect("delete disabled rubric");
        let gone = get_rubric(&pool, &teacher, &rubric.id)
            .await
            .expect_err("deleted rubric hidden");
        assert_eq!(gone.code, "SPEAKING_RUBRIC_NOT_FOUND");

        let summary = summary(&pool, &teacher).await.expect("summary");
        assert_eq!(summary.rubrics_total, 0);
        assert_eq!(summary.sessions_total, 0);
        assert_eq!(summary.scores_total, 0);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn other_center_is_isolated() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let teacher = caller(&fixture, &fixture.teacher_id, "TEACHER");
        let other_teacher = caller(&other, &other.teacher_id, "TEACHER");

        let (rubric, fluency, _pronunciation) = active_rubric(&pool, &teacher, "SPK-01").await;
        let session = create_session(&pool, &teacher, session_input(&rubric.id))
            .await
            .expect("create session");
        let score = upsert_score(
            &pool,
            &teacher,
            &session.id,
            &fluency.id,
            ScoreInput {
                score: 15,
                comment: None,
            },
        )
        .await
        .expect("score criterion");

        let hidden = get_rubric(&pool, &other_teacher, &rubric.id)
            .await
            .expect_err("other center cannot see the rubric");
        assert_eq!(hidden.code, "SPEAKING_RUBRIC_NOT_FOUND");
        let hidden = get_criterion(&pool, &other_teacher, &fluency.id)
            .await
            .expect_err("other center cannot see the criterion");
        assert_eq!(hidden.code, "SPEAKING_CRITERION_NOT_FOUND");
        let hidden = get_session(&pool, &other_teacher, &session.id)
            .await
            .expect_err("other center cannot see the session");
        assert_eq!(hidden.code, "SPEAKING_SESSION_NOT_FOUND");
        let hidden = get_score(&pool, &other_teacher, &score.id)
            .await
            .expect_err("other center cannot see the score");
        assert_eq!(hidden.code, "SPEAKING_SCORE_NOT_FOUND");

        // A criterion of another rubric of the same
        // center is not scorable on this session.
        let (_other_rubric, other_criterion, _p) = active_rubric(&pool, &teacher, "SPK-02").await;
        let mismatched = upsert_score(
            &pool,
            &teacher,
            &session.id,
            &other_criterion.id,
            ScoreInput {
                score: 10,
                comment: None,
            },
        )
        .await
        .expect_err("criterion of another rubric rejected");
        assert_eq!(mismatched.code, "SPEAKING_CRITERION_NOT_FOUND");
    }
}
