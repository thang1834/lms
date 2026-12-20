//! Service layer for grade appeals (phase 7,
//! feature 44): the filing window, read/review scopes,
//! decision validation and the transactions that file,
//! decide and withdraw an appeal. Handlers authenticate
//! and check the permission; this layer re-checks the
//! matrix role scope from the caller's roles plus the
//! repository scope facts, so a custom role holding a
//! permission alone reaches nothing.
//!
//! Assumptions pending the owner's word: the 14-day
//! filing window after publication, re-appealing after a
//! decision while the window is open, an adjustment must
//! change the score, EXAMINER reviewers only reach
//! assignment appeals they are assigned to grade, the
//! class teacher (not the assistant/TA) reviews, and
//! `CLASS_COORDINATOR` reads center-wide but never decides.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::grade_appeals::repository::{self, AppealRow, EligibleTargetRow, ReadScopes};

/// Days after publication (assignment grades published,
/// quiz attempt submitted) in which a student may file.
pub const APPEAL_WINDOW_DAYS: i64 = 14;
const APPEAL_WINDOW_SECONDS: i64 = APPEAL_WINDOW_DAYS * 24 * 60 * 60;

pub const TARGET_TYPES: [&str; 2] = ["assignment_submission", "quiz_attempt"];
pub const STATUSES: [&str; 4] = ["pending", "adjusted", "upheld", "withdrawn"];

/// Authenticated caller with matrix roles, built by the
/// handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|held| held == role)
    }

    fn is_center_manager(&self) -> bool {
        self.has_role("SUPER_ADMIN") || self.has_role("ACADEMIC_MANAGER")
    }
}

// ---------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------

fn appeal_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "GRADE_APPEAL_NOT_FOUND",
        "The requested grade appeal does not exist.",
    )
}

fn target_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "GRADE_APPEAL_TARGET_NOT_FOUND",
        "The requested grade does not exist.",
    )
}

// ---------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------

/// Canonical UUID text form, so a malformed id answers
/// the same not-found as a foreign one.
pub fn valid_uuid(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.chars().all(|ch| ch.is_ascii_hexdigit()))
}

fn clean_required_text(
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

/// Whether the filing window is still open `seconds`
/// after publication (the boundary instant counts).
fn window_open(seconds_since_publication: i64) -> bool {
    seconds_since_publication <= APPEAL_WINDOW_SECONDS
}

/// Filing gate over the target facts: the grade must be
/// published to the student, the window open and no
/// other appeal pending on the same target.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "publication and pending-appeal are the two boolean target facts"
)]
fn filing_gate(
    published: bool,
    score: Option<f64>,
    seconds_since_publication: Option<i64>,
    has_pending_appeal: bool,
) -> Result<f64, ApiError> {
    let (true, Some(score)) = (published, score) else {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "GRADE_APPEAL_NOT_PUBLISHED",
            "This grade has not been published yet, so it cannot be appealed.",
        ));
    };
    if seconds_since_publication.is_some_and(|seconds| !window_open(seconds)) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "GRADE_APPEAL_WINDOW_CLOSED",
            "The grade appeal window for this grade has closed.",
        ));
    }
    if has_pending_appeal {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "GRADE_APPEAL_ALREADY_OPEN",
            "An open grade appeal already exists for this grade.",
        ));
    }
    Ok(score)
}

/// Read scopes the caller's roles open (unioned in the
/// list query, re-checked per row on detail reads).
fn read_scopes(caller: &Caller) -> ReadScopes {
    ReadScopes {
        center_wide: caller.is_center_manager() || caller.has_role("CLASS_COORDINATOR"),
        class_teacher: caller.has_role("TEACHER"),
        assigned_examiner: caller.has_role("EXAMINER"),
        own: caller.has_role("STUDENT"),
        linked_parent: caller.has_role("PARENT"),
    }
}

/// Whether the caller may see one appeal: center staff,
/// the class teacher, an examiner assigned to the
/// assignment, the student themself, or a parent linked
/// to the student. Role and scope fact must agree.
fn can_read(caller: &Caller, appeal: &AppealRow) -> bool {
    let scopes = read_scopes(caller);
    scopes.center_wide
        || (scopes.class_teacher && appeal.caller_is_class_teacher)
        || (scopes.assigned_examiner && appeal.caller_is_assigned_examiner)
        || (scopes.own && appeal.student_id == caller.user_id)
        || (scopes.linked_parent && appeal.caller_is_linked_parent)
}

/// Whether the caller may review one appeal: a center
/// manager, the class teacher, or an examiner assigned
/// to grade the assignment. `CLASS_COORDINATOR` oversight
/// never decides.
fn can_review(caller: &Caller, appeal: &AppealRow) -> bool {
    caller.is_center_manager()
        || (caller.has_role("TEACHER") && appeal.caller_is_class_teacher)
        || (caller.has_role("EXAMINER") && appeal.caller_is_assigned_examiner)
}

fn round_two_decimals(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// A validated decision, ready to apply.
#[derive(Debug)]
struct CleanedDecision {
    status: &'static str,
    new_score: Option<f64>,
    reason: String,
}

/// Decision gate: `adjusted` needs a new score inside
/// the scale that actually changes the current score,
/// `upheld` keeps it; both need a reason. Only a
/// pending appeal can be decided.
fn validate_decision(
    appeal_status: &str,
    decision: &str,
    new_score: Option<f64>,
    current_score: f64,
    max_score: f64,
    decision_reason: &str,
) -> Result<CleanedDecision, ApiError> {
    if appeal_status != "pending" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "GRADE_APPEAL_INVALID_TRANSITION",
            "Only a pending grade appeal can be decided or withdrawn.",
        ));
    }
    let reason = clean_required_text(
        decision_reason,
        2000,
        "decisionReason must be 1-2000 characters.",
    )?;
    match decision {
        "upheld" => Ok(CleanedDecision {
            status: "upheld",
            new_score: None,
            reason,
        }),
        "adjusted" => {
            let Some(raw_score) = new_score else {
                return Err(ApiError::validation(
                    "newScore is required when adjusting a grade.",
                ));
            };
            if !raw_score.is_finite() || raw_score < 0.0 {
                return Err(ApiError::validation("newScore must be at least 0."));
            }
            let score = round_two_decimals(raw_score);
            if score > max_score {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "GRADE_OUT_OF_RANGE",
                    "Score must not exceed the max score.",
                ));
            }
            if (score - current_score).abs() < f64::EPSILON {
                return Err(ApiError::validation(
                    "newScore must differ from the current score; uphold the grade instead.",
                ));
            }
            Ok(CleanedDecision {
                status: "adjusted",
                new_score: Some(score),
                reason,
            })
        }
        _ => Err(ApiError::validation("decision must be adjusted or upheld.")),
    }
}

// ---------------------------------------------------------------------
// Use cases
// ---------------------------------------------------------------------

/// File one appeal for the caller's own published grade.
pub async fn create_appeal(
    pool: &PgPool,
    caller: &Caller,
    target_type: &str,
    target_id: &str,
    reason: &str,
) -> Result<AppealRow, ApiError> {
    if !TARGET_TYPES.contains(&target_type) {
        return Err(ApiError::validation(
            "targetType must be assignment_submission or quiz_attempt.",
        ));
    }
    let reason = clean_required_text(reason, 2000, "reason must be 1-2000 characters.")?;
    if !valid_uuid(target_id) {
        return Err(target_not_found());
    }
    let mut tx = pool.begin().await?;
    let facts = if target_type == "assignment_submission" {
        repository::fetch_submission_target(&mut tx, &caller.center_id, target_id, &caller.user_id)
            .await?
    } else {
        repository::fetch_attempt_target(&mut tx, &caller.center_id, target_id, &caller.user_id)
            .await?
    }
    .ok_or_else(target_not_found)?;
    let has_pending = repository::has_pending_appeal(&mut tx, target_type, target_id).await?;
    let score = filing_gate(
        facts.published,
        facts.score,
        facts.seconds_since_publication,
        has_pending,
    )?;
    let appeal_id = repository::insert_appeal(
        &mut tx,
        &repository::NewAppeal {
            center_id: &caller.center_id,
            class_id: &facts.class_id,
            student_id: &caller.user_id,
            target_type,
            target_id,
            submission_version: facts.submission_version,
            reason: &reason,
            original_score: score,
            max_score: facts.max_score,
        },
    )
    .await
    .map_err(|error| match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "GRADE_APPEAL_ALREADY_OPEN",
            "An open grade appeal already exists for this grade.",
        ),
        other => ApiError::from(other),
    })?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "grade_appeal.created",
        &appeal_id,
        target_type,
        "pending",
    )
    .await?;
    tx.commit().await?;
    get_appeal(pool, caller, &appeal_id).await
}

/// Appeals visible to the caller, newest first.
pub async fn list_appeals(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    target_type: Option<&str>,
    per_page: i64,
    offset: i64,
) -> Result<(Vec<AppealRow>, i64), ApiError> {
    if status.is_some_and(|value| !STATUSES.contains(&value)) {
        return Err(ApiError::validation(
            "status must be pending, adjusted, upheld or withdrawn.",
        ));
    }
    if target_type.is_some_and(|value| !TARGET_TYPES.contains(&value)) {
        return Err(ApiError::validation(
            "targetType must be assignment_submission or quiz_attempt.",
        ));
    }
    repository::list_appeals(
        pool,
        &caller.center_id,
        &caller.user_id,
        read_scopes(caller),
        status,
        target_type,
        per_page,
        offset,
    )
    .await
}

/// One appeal inside the caller's read scope; outside it
/// answers the same not-found as a missing appeal.
pub async fn get_appeal(
    pool: &PgPool,
    caller: &Caller,
    appeal_id: &str,
) -> Result<AppealRow, ApiError> {
    if !valid_uuid(appeal_id) {
        return Err(appeal_not_found());
    }
    let appeal = repository::fetch_appeal(pool, &caller.center_id, &caller.user_id, appeal_id)
        .await?
        .ok_or_else(appeal_not_found)?;
    if can_read(caller, &appeal) {
        Ok(appeal)
    } else {
        Err(appeal_not_found())
    }
}

/// The caller's own grades still inside the window.
pub async fn list_eligible_targets(
    pool: &PgPool,
    caller: &Caller,
) -> Result<Vec<EligibleTargetRow>, ApiError> {
    repository::list_eligible_targets(pool, &caller.center_id, &caller.user_id, APPEAL_WINDOW_DAYS)
        .await
}

/// Decide one pending appeal. Adjusting writes the real
/// score (and clears any rubric split) in the same
/// transaction as the decision and its audit row. A
/// reviewer never decides their own appeal, and a target
/// resubmitted/voided since filing blocks the decision.
pub async fn decide_appeal(
    pool: &PgPool,
    caller: &Caller,
    appeal_id: &str,
    decision: &str,
    new_score: Option<f64>,
    decision_reason: &str,
) -> Result<AppealRow, ApiError> {
    if !valid_uuid(appeal_id) {
        return Err(appeal_not_found());
    }
    let mut tx = pool.begin().await?;
    let appeal = repository::lock_appeal(&mut tx, &caller.center_id, &caller.user_id, appeal_id)
        .await?
        .ok_or_else(appeal_not_found)?;
    if !can_review(caller, &appeal) {
        return Err(appeal_not_found());
    }
    if appeal.student_id == caller.user_id {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "GRADE_APPEAL_SELF_REVIEW",
            "You cannot review your own grade appeal.",
        ));
    }
    let target = repository::fetch_target_state(
        &mut tx,
        &caller.center_id,
        &appeal.target_type,
        &appeal.target_id,
    )
    .await?
    .ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "GRADE_APPEAL_TARGET_CHANGED",
            "The appealed grade changed since the appeal was filed.",
        )
    })?;
    let target_changed = target.score.is_none()
        || (appeal.target_type == "assignment_submission"
            && target.submission_version != appeal.submission_version)
        || (appeal.target_type == "quiz_attempt"
            && target.attempt_status.as_deref() != Some("submitted"));
    if target_changed {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "GRADE_APPEAL_TARGET_CHANGED",
            "The appealed grade changed since the appeal was filed.",
        ));
    }
    let current_score = target.score.unwrap_or(appeal.original_score);
    let cleaned = validate_decision(
        &appeal.status,
        decision,
        new_score,
        current_score,
        appeal.max_score,
        decision_reason,
    )?;
    if let Some(score) = cleaned.new_score {
        repository::apply_adjusted_score(
            &mut tx,
            &caller.center_id,
            &appeal.target_type,
            &appeal.target_id,
            score,
            &caller.user_id,
        )
        .await?;
    }
    repository::update_appeal_decision(
        &mut tx,
        &caller.center_id,
        appeal_id,
        cleaned.status,
        cleaned.new_score,
        &cleaned.reason,
        &caller.user_id,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "grade_appeal.decided",
        appeal_id,
        &appeal.target_type,
        cleaned.status,
    )
    .await?;
    tx.commit().await?;
    get_appeal(pool, caller, appeal_id).await
}

/// Withdraw the caller's own pending appeal.
pub async fn withdraw_appeal(
    pool: &PgPool,
    caller: &Caller,
    appeal_id: &str,
) -> Result<AppealRow, ApiError> {
    if !valid_uuid(appeal_id) {
        return Err(appeal_not_found());
    }
    let mut tx = pool.begin().await?;
    let appeal = repository::lock_appeal(&mut tx, &caller.center_id, &caller.user_id, appeal_id)
        .await?
        .ok_or_else(appeal_not_found)?;
    if appeal.student_id != caller.user_id {
        return Err(appeal_not_found());
    }
    if appeal.status != "pending" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "GRADE_APPEAL_INVALID_TRANSITION",
            "Only a pending grade appeal can be decided or withdrawn.",
        ));
    }
    repository::update_appeal_withdrawn(&mut tx, &caller.center_id, appeal_id, &caller.user_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "grade_appeal.withdrawn",
        appeal_id,
        &appeal.target_type,
        "withdrawn",
    )
    .await?;
    tx.commit().await?;
    get_appeal(pool, caller, appeal_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller(user_id: &str, roles: &[&str]) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: "center".to_string(),
            roles: roles.iter().map(|role| (*role).to_string()).collect(),
        }
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the three scope facts are the fixture under test"
    )]
    fn appeal(student_id: &str, class_teacher: bool, examiner: bool, parent: bool) -> AppealRow {
        AppealRow {
            id: "appeal".to_string(),
            class_id: "class".to_string(),
            class_code: "C1".to_string(),
            class_name: "Class 1".to_string(),
            student_id: student_id.to_string(),
            student_name: "Student".to_string(),
            target_type: "assignment_submission".to_string(),
            target_id: "target".to_string(),
            target_title: "Homework".to_string(),
            submission_version: Some(1),
            reason: "reason".to_string(),
            status: "pending".to_string(),
            original_score: 6.0,
            max_score: 10.0,
            current_score: Some(6.0),
            decided_score: None,
            decision_reason: None,
            decided_by: None,
            decided_by_name: None,
            decided_at: None,
            created_at: "2026-12-20".to_string(),
            updated_at: "2026-12-20".to_string(),
            caller_is_class_teacher: class_teacher,
            caller_is_assigned_examiner: examiner,
            caller_is_linked_parent: parent,
        }
    }

    #[test]
    fn filing_gate_requires_publication_window_and_no_open_appeal() {
        // Unpublished or ungraded grades cannot be appealed.
        assert_eq!(
            filing_gate(false, Some(6.0), Some(0), false)
                .expect_err("unpublished must be refused")
                .code,
            "GRADE_APPEAL_NOT_PUBLISHED"
        );
        assert_eq!(
            filing_gate(true, None, Some(0), false)
                .expect_err("ungraded must be refused")
                .code,
            "GRADE_APPEAL_NOT_PUBLISHED"
        );
        // Inside the window, boundary included.
        assert!(window_open(0));
        assert!(window_open(APPEAL_WINDOW_SECONDS));
        assert!(!window_open(APPEAL_WINDOW_SECONDS + 1));
        assert_eq!(
            filing_gate(true, Some(6.0), Some(APPEAL_WINDOW_SECONDS + 1), false)
                .expect_err("closed window must be refused")
                .code,
            "GRADE_APPEAL_WINDOW_CLOSED"
        );
        // One open appeal per target.
        assert_eq!(
            filing_gate(true, Some(6.0), Some(0), true)
                .expect_err("duplicate open appeal must be refused")
                .code,
            "GRADE_APPEAL_ALREADY_OPEN"
        );
        assert_eq!(
            filing_gate(true, Some(6.0), Some(60), false).expect("valid filing passes"),
            6.0
        );
    }

    #[test]
    fn read_scope_unions_role_and_fact() {
        let row = appeal("student-1", false, false, false);
        assert!(can_read(&caller("sa", &["SUPER_ADMIN"]), &row));
        assert!(can_read(&caller("cc", &["CLASS_COORDINATOR"]), &row));
        assert!(can_read(&caller("student-1", &["STUDENT"]), &row));
        assert!(!can_read(&caller("student-2", &["STUDENT"]), &row));
        assert!(!can_read(&caller("teacher", &["TEACHER"]), &row));
        assert!(!can_read(&caller("parent", &["PARENT"]), &row));

        let taught = appeal("student-1", true, false, false);
        assert!(can_read(&caller("teacher", &["TEACHER"]), &taught));
        // The class-teacher fact alone opens nothing for
        // another role.
        assert!(!can_read(&caller("ta", &["TA"]), &taught));

        let examined = appeal("student-1", false, true, false);
        assert!(can_read(&caller("examiner", &["EXAMINER"]), &examined));
        assert!(!can_read(&caller("teacher", &["TEACHER"]), &examined));

        let linked = appeal("student-1", false, false, true);
        assert!(can_read(&caller("parent", &["PARENT"]), &linked));
        assert!(!can_read(&caller("student-2", &["STUDENT"]), &linked));
    }

    #[test]
    fn review_scope_excludes_coordinator_and_unassigned_staff() {
        let row = appeal("student-1", false, false, false);
        assert!(can_review(&caller("sa", &["SUPER_ADMIN"]), &row));
        assert!(can_review(&caller("am", &["ACADEMIC_MANAGER"]), &row));
        assert!(!can_review(&caller("cc", &["CLASS_COORDINATOR"]), &row));
        assert!(!can_review(&caller("teacher", &["TEACHER"]), &row));
        assert!(!can_review(&caller("examiner", &["EXAMINER"]), &row));

        let taught = appeal("student-1", true, false, false);
        assert!(can_review(&caller("teacher", &["TEACHER"]), &taught));
        let examined = appeal("student-1", false, true, false);
        assert!(can_review(&caller("examiner", &["EXAMINER"]), &examined));
    }

    #[test]
    fn decision_validation() {
        // Uphold keeps the score, reason mandatory.
        let upheld = validate_decision("pending", "upheld", None, 6.0, 10.0, "Đã rà soát.")
            .expect("uphold with reason passes");
        assert_eq!(upheld.status, "upheld");
        assert_eq!(upheld.new_score, None);
        assert!(validate_decision("pending", "upheld", None, 6.0, 10.0, "  ").is_err());

        // Adjust needs a changed in-scale score.
        let adjusted =
            validate_decision("pending", "adjusted", Some(8.5), 6.0, 10.0, "Chấm sót ý.")
                .expect("adjust with new score passes");
        assert_eq!(adjusted.new_score, Some(8.5));
        assert!(validate_decision("pending", "adjusted", None, 6.0, 10.0, "x").is_err());
        assert_eq!(
            validate_decision("pending", "adjusted", Some(11.0), 6.0, 10.0, "x")
                .expect_err("out of scale must be refused")
                .code,
            "GRADE_OUT_OF_RANGE"
        );
        assert!(validate_decision("pending", "adjusted", Some(6.0), 6.0, 10.0, "x").is_err());
        assert!(validate_decision("pending", "adjusted", Some(-1.0), 6.0, 10.0, "x").is_err());

        // Decided/withdrawn appeals are final.
        for status in ["adjusted", "upheld", "withdrawn"] {
            assert_eq!(
                validate_decision(status, "upheld", None, 6.0, 10.0, "x")
                    .expect_err("final appeal must not move")
                    .code,
                "GRADE_APPEAL_INVALID_TRANSITION"
            );
        }
        assert!(validate_decision("pending", "rejected", None, 6.0, 10.0, "x").is_err());
    }

    #[test]
    fn uuid_shape_gates_not_found() {
        assert!(valid_uuid("123e4567-e89b-12d3-a456-426614174000"));
        assert!(!valid_uuid("not-a-uuid"));
        assert!(!valid_uuid("123e4567e89b12d3a456426614174000"));
    }
}

/// Database-backed scenario tests. They are ignored in
/// the plain unit run and executed by the CI
/// `Integration (real PostgreSQL)` job against its
/// ephemeral database (`DATABASE_URL`), where startup has
/// already applied every migration. Each test seeds its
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
        student_id: String,
        other_student_id: String,
        teacher_id: String,
        examiner_id: String,
        parent_id: String,
        manager_id: String,
        submission_id: String,
        unpublished_submission_id: String,
        old_submission_id: String,
        other_submission_id: String,
        attempt_id: String,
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
        let slug = format!("appeal-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) VALUES ('Appeal Test', $1) \
             RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for name in [
            "student",
            "other-student",
            "teacher",
            "examiner",
            "parent",
            "manager",
        ] {
            let email = format!("{name}-{suffix}@example.com");
            user_ids.push(
                insert_id(
                    pool,
                    "INSERT INTO users (center_id, email, password_hash, full_name) \
                     VALUES ($1::uuid, $2, 'test-only', $3) RETURNING id::text",
                    &[&center_id, &email, name],
                )
                .await,
            );
        }
        let (student_id, other_student_id, teacher_id, examiner_id, parent_id, manager_id) = (
            user_ids[0].clone(),
            user_ids[1].clone(),
            user_ids[2].clone(),
            user_ids[3].clone(),
            user_ids[4].clone(),
            user_ids[5].clone(),
        );
        let campus_id = insert_id(
            pool,
            "INSERT INTO campuses (center_id, code, name) \
             VALUES ($1::uuid, 'CS1', 'Campus') RETURNING id::text",
            &[&center_id],
        )
        .await;
        let subject_id = insert_id(
            pool,
            "INSERT INTO subjects (center_id, code, name) \
             VALUES ($1::uuid, 'MATH', 'Math') RETURNING id::text",
            &[&center_id],
        )
        .await;
        let course_id = insert_id(
            pool,
            "INSERT INTO courses (center_id, subject_id, code, name) \
             VALUES ($1::uuid, $2::uuid, 'MATH-1', 'Math 1') RETURNING id::text",
            &[&center_id, &subject_id],
        )
        .await;
        let class_id = insert_id(
            pool,
            "INSERT INTO classes (center_id, course_id, campus_id, code, name, \
                                  teacher_id, start_date) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, 'C1', 'Class 1', \
                     $4::uuid, '2026-01-01') RETURNING id::text",
            &[&center_id, &course_id, &campus_id, &teacher_id],
        )
        .await;
        let assignment = |title: &'static str, published: &'static str| {
            let pool = pool.clone();
            let center_id = center_id.clone();
            let class_id = class_id.clone();
            async move {
                insert_id(
                    &pool,
                    &format!(
                        "INSERT INTO assignments (center_id, class_id, title, status, \
                                                  max_score, grades_published, \
                                                  grades_published_at) \
                         VALUES ($1::uuid, $2::uuid, '{title}', 'published', 10, \
                                 {published}) RETURNING id::text"
                    ),
                    &[&center_id, &class_id],
                )
                .await
            }
        };
        let submission = |assignment_id: String, student: String, score: &'static str| {
            let pool = pool.clone();
            let center_id = center_id.clone();
            let class_id = class_id.clone();
            let teacher_id = teacher_id.clone();
            async move {
                insert_id(
                    &pool,
                    &format!(
                        "INSERT INTO assignment_submissions \
                             (center_id, class_id, assignment_id, student_id, \
                              content_text, score, graded_by, graded_at) \
                         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, \
                                 'work', {score}, $5::uuid, now()) \
                         RETURNING id::text"
                    ),
                    &[&center_id, &class_id, &assignment_id, &student, &teacher_id],
                )
                .await
            }
        };
        let published_assignment = assignment("Homework", "true, now()").await;
        let submission_id = submission(published_assignment.clone(), student_id.clone(), "6").await;
        let other_submission_id =
            submission(published_assignment.clone(), other_student_id.clone(), "9").await;
        let unpublished_assignment = assignment("Draft grades", "false, NULL").await;
        let unpublished_submission_id =
            submission(unpublished_assignment, student_id.clone(), "5").await;
        let old_assignment = assignment("Old homework", "true, now() - interval '20 days'").await;
        let old_submission_id = submission(old_assignment, student_id.clone(), "5").await;
        insert_id(
            pool,
            "INSERT INTO assignment_examiners \
                 (center_id, class_id, assignment_id, examiner_user_id) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid) RETURNING id::text",
            &[&center_id, &class_id, &published_assignment, &examiner_id],
        )
        .await;
        insert_id(
            pool,
            "INSERT INTO parent_student_links \
                 (center_id, parent_user_id, student_user_id, relationship) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, 'mother') RETURNING id::text",
            &[&center_id, &parent_id, &student_id],
        )
        .await;
        let quiz_id = insert_id(
            pool,
            "INSERT INTO quizzes (center_id, class_id, subject_id, title, \
                                  easy_count, status) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, 'Midterm', 1, 'published') \
             RETURNING id::text",
            &[&center_id, &class_id, &subject_id],
        )
        .await;
        let attempt_id = insert_id(
            pool,
            "INSERT INTO quiz_attempts \
                 (center_id, quiz_id, class_id, student_id, attempt_number, \
                  status, paper, score, max_score, submitted_at) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, 1, 'submitted', \
                     '[]'::jsonb, 7, 20, now()) RETURNING id::text",
            &[&center_id, &quiz_id, &class_id, &student_id],
        )
        .await;
        Fixture {
            center_id,
            student_id,
            other_student_id,
            teacher_id,
            examiner_id,
            parent_id,
            manager_id,
            submission_id,
            unpublished_submission_id,
            old_submission_id,
            other_submission_id,
            attempt_id,
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, roles: &[&str]) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: roles.iter().map(|role| (*role).to_string()).collect(),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn file_duplicate_blocked_and_withdraw_frees_target() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let student = caller(&fixture, &fixture.student_id, &["STUDENT"]);

        let appeal = create_appeal(
            &pool,
            &student,
            "assignment_submission",
            &fixture.submission_id,
            "Câu 2 chấm sót ý.",
        )
        .await
        .expect("valid filing");
        assert_eq!(appeal.status, "pending");
        assert_eq!(appeal.original_score, 6.0);

        let duplicate = create_appeal(
            &pool,
            &student,
            "assignment_submission",
            &fixture.submission_id,
            "Phúc khảo lần nữa.",
        )
        .await
        .expect_err("second open appeal must be refused");
        assert_eq!(duplicate.code, "GRADE_APPEAL_ALREADY_OPEN");

        let withdrawn = withdraw_appeal(&pool, &student, &appeal.id)
            .await
            .expect("withdraw own pending appeal");
        assert_eq!(withdrawn.status, "withdrawn");

        create_appeal(
            &pool,
            &student,
            "assignment_submission",
            &fixture.submission_id,
            "Gửi lại sau khi rút.",
        )
        .await
        .expect("re-filing after withdraw");
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn unpublished_and_window_closed_are_refused() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let student = caller(&fixture, &fixture.student_id, &["STUDENT"]);

        let unpublished = create_appeal(
            &pool,
            &student,
            "assignment_submission",
            &fixture.unpublished_submission_id,
            "Chưa công bố.",
        )
        .await
        .expect_err("unpublished grade must be refused");
        assert_eq!(unpublished.code, "GRADE_APPEAL_NOT_PUBLISHED");

        let closed = create_appeal(
            &pool,
            &student,
            "assignment_submission",
            &fixture.old_submission_id,
            "Quá hạn phúc khảo.",
        )
        .await
        .expect_err("closed window must be refused");
        assert_eq!(closed.code, "GRADE_APPEAL_WINDOW_CLOSED");
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn tenant_and_idor_read_as_not_found() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other_center = seed(&pool).await;
        let student = caller(&fixture, &fixture.student_id, &["STUDENT"]);

        // Another center's submission and another
        // student's submission in the same center both
        // read as missing.
        for target in [&other_center.submission_id, &fixture.other_submission_id] {
            let error = create_appeal(
                &pool,
                &student,
                "assignment_submission",
                target,
                "Không phải bài của tôi.",
            )
            .await
            .expect_err("foreign target must be refused");
            assert_eq!(error.code, "GRADE_APPEAL_TARGET_NOT_FOUND");
        }

        let appeal = create_appeal(
            &pool,
            &student,
            "assignment_submission",
            &fixture.submission_id,
            "Xin phúc khảo.",
        )
        .await
        .expect("valid filing");
        let classmate = caller(&fixture, &fixture.other_student_id, &["STUDENT"]);
        let error = get_appeal(&pool, &classmate, &appeal.id)
            .await
            .expect_err("classmate must not read the appeal");
        assert_eq!(error.code, "GRADE_APPEAL_NOT_FOUND");
        let foreign_manager = Caller {
            user_id: other_center.manager_id.clone(),
            center_id: other_center.center_id.clone(),
            roles: vec!["SUPER_ADMIN".to_string()],
        };
        let error = get_appeal(&pool, &foreign_manager, &appeal.id)
            .await
            .expect_err("other center must not read the appeal");
        assert_eq!(error.code, "GRADE_APPEAL_NOT_FOUND");
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn decide_upheld_then_adjusted_updates_gradebook_source() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let student = caller(&fixture, &fixture.student_id, &["STUDENT"]);
        let teacher = caller(&fixture, &fixture.teacher_id, &["TEACHER"]);
        let examiner = caller(&fixture, &fixture.examiner_id, &["EXAMINER"]);

        let appeal = create_appeal(
            &pool,
            &student,
            "assignment_submission",
            &fixture.submission_id,
            "Câu 2 chấm sót ý.",
        )
        .await
        .expect("valid filing");
        let upheld = decide_appeal(
            &pool,
            &teacher,
            &appeal.id,
            "upheld",
            None,
            "Đã rà soát, điểm đúng.",
        )
        .await
        .expect("teacher upholds");
        assert_eq!(upheld.status, "upheld");
        assert_eq!(upheld.current_score, Some(6.0));

        // Re-appeal after the decision, examiner adjusts:
        // the submission score itself must move.
        let second = create_appeal(
            &pool,
            &student,
            "assignment_submission",
            &fixture.submission_id,
            "Bổ sung minh chứng câu 2.",
        )
        .await
        .expect("re-appeal after decision");
        let adjusted = decide_appeal(
            &pool,
            &examiner,
            &second.id,
            "adjusted",
            Some(8.5),
            "Chấm sót ý, cộng điểm.",
        )
        .await
        .expect("assigned examiner adjusts");
        assert_eq!(adjusted.status, "adjusted");
        assert_eq!(adjusted.decided_score, Some(8.5));
        let stored: f64 = sqlx::query_scalar(
            "SELECT score::float8 FROM assignment_submissions WHERE id = $1::uuid",
        )
        .bind(&fixture.submission_id)
        .fetch_one(&pool)
        .await
        .expect("read submission score");
        assert_eq!(stored, 8.5);

        // Quiz attempt appeal: manager adjusts the attempt
        // score the gradebook reads.
        let manager = caller(&fixture, &fixture.manager_id, &["ACADEMIC_MANAGER"]);
        let quiz_appeal = create_appeal(
            &pool,
            &student,
            "quiz_attempt",
            &fixture.attempt_id,
            "Câu trắc nghiệm đáp án sai.",
        )
        .await
        .expect("quiz filing");
        decide_appeal(
            &pool,
            &manager,
            &quiz_appeal.id,
            "adjusted",
            Some(9.0),
            "Đáp án câu 3 sai, cộng điểm.",
        )
        .await
        .expect("manager adjusts quiz score");
        let attempt_score: f64 =
            sqlx::query_scalar("SELECT score::float8 FROM quiz_attempts WHERE id = $1::uuid")
                .bind(&fixture.attempt_id)
                .fetch_one(&pool)
                .await
                .expect("read attempt score");
        assert_eq!(attempt_score, 9.0);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn self_review_and_unassigned_reviewer_are_blocked() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let student = caller(&fixture, &fixture.student_id, &["STUDENT"]);
        let appeal = create_appeal(
            &pool,
            &student,
            "assignment_submission",
            &fixture.submission_id,
            "Xin phúc khảo.",
        )
        .await
        .expect("valid filing");

        // The student also holding a manager role still
        // cannot decide their own appeal.
        let self_manager = caller(&fixture, &fixture.student_id, &["STUDENT", "SUPER_ADMIN"]);
        let error = decide_appeal(
            &pool,
            &self_manager,
            &appeal.id,
            "adjusted",
            Some(10.0),
            "Tự nâng điểm.",
        )
        .await
        .expect_err("self review must be blocked");
        assert_eq!(error.code, "GRADE_APPEAL_SELF_REVIEW");

        // A teacher of another class reads as not-found.
        let outsider = caller(&fixture, &fixture.other_student_id, &["TEACHER"]);
        let error = decide_appeal(&pool, &outsider, &appeal.id, "upheld", None, "Giữ nguyên.")
            .await
            .expect_err("unassigned teacher must be refused");
        assert_eq!(error.code, "GRADE_APPEAL_NOT_FOUND");
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn parent_reads_only_linked_child_appeals() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let student = caller(&fixture, &fixture.student_id, &["STUDENT"]);
        let appeal = create_appeal(
            &pool,
            &student,
            "assignment_submission",
            &fixture.submission_id,
            "Xin phúc khảo.",
        )
        .await
        .expect("valid filing");

        let parent = caller(&fixture, &fixture.parent_id, &["PARENT"]);
        let seen = get_appeal(&pool, &parent, &appeal.id)
            .await
            .expect("linked parent reads child appeal");
        assert_eq!(seen.id, appeal.id);
        let (listed, total) = list_appeals(&pool, &parent, None, None, 20, 0)
            .await
            .expect("parent list");
        assert_eq!(total, 1);
        assert_eq!(listed.len(), 1);

        // An unlinked parent account sees nothing.
        let unlinked = caller(&fixture, &fixture.other_student_id, &["PARENT"]);
        let error = get_appeal(&pool, &unlinked, &appeal.id)
            .await
            .expect_err("unlinked parent must not read");
        assert_eq!(error.code, "GRADE_APPEAL_NOT_FOUND");
        let (_, total) = list_appeals(&pool, &unlinked, None, None, 20, 0)
            .await
            .expect("unlinked parent list");
        assert_eq!(total, 0);
    }
}
