//! SQL repository for grade appeals (phase 7,
//! feature 44): every query is scoped by the caller's
//! `center_id`, target lookups additionally require the
//! appealing student to own the submission/attempt (so a
//! foreign or another student's target reads as missing),
//! and writes run inside the service transaction together
//! with the score update and the audit row.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// Facts about one appealable target, read under a row
/// lock inside the filing transaction.
#[derive(Debug)]
pub struct TargetFacts {
    pub class_id: String,
    pub title: String,
    pub class_code: String,
    pub class_name: String,
    pub score: Option<f64>,
    pub max_score: f64,
    /// Assignment grade published / quiz attempt
    /// submitted with a score: the moment the student can
    /// see the grade and the appeal window starts.
    pub published: bool,
    pub seconds_since_publication: Option<i64>,
    pub submission_version: Option<i32>,
}

/// One appeal row with display context and the caller's
/// scope facts against it.
#[derive(Debug)]
pub struct AppealRow {
    pub id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub student_id: String,
    pub student_name: String,
    pub target_type: String,
    pub target_id: String,
    pub target_title: String,
    pub submission_version: Option<i32>,
    pub reason: String,
    pub status: String,
    pub original_score: f64,
    pub max_score: f64,
    pub current_score: Option<f64>,
    pub decided_score: Option<f64>,
    pub decision_reason: Option<String>,
    pub decided_by: Option<String>,
    pub decided_by_name: Option<String>,
    pub decided_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub caller_is_class_teacher: bool,
    pub caller_is_assigned_examiner: bool,
    pub caller_is_linked_parent: bool,
}

/// One target the student may still appeal, for the
/// filing form picker.
#[derive(Debug)]
pub struct EligibleTargetRow {
    pub target_type: String,
    pub target_id: String,
    pub target_title: String,
    pub class_code: String,
    pub class_name: String,
    pub score: f64,
    pub max_score: f64,
    pub published_at: String,
    pub appeal_deadline_at: String,
    pub has_pending_appeal: bool,
}

/// Live state of an appeal target at decision time, used
/// to refuse deciding against resubmitted content.
#[derive(Debug)]
pub struct TargetState {
    pub score: Option<f64>,
    pub submission_version: Option<i32>,
    pub attempt_status: Option<String>,
}

const APPEAL_COLUMNS: &str = "ga.id::text AS id, \
     ga.class_id::text AS class_id, c.code AS class_code, \
     c.name AS class_name, ga.student_id::text AS student_id, \
     u.full_name AS student_name, ga.target_type, \
     COALESCE(ga.submission_id, ga.attempt_id)::text AS target_id, \
     COALESCE(a.title, q.title) AS target_title, \
     ga.submission_version, ga.reason, ga.status, \
     ga.original_score::float8 AS original_score, \
     ga.max_score::float8 AS max_score, \
     COALESCE(s.score, qa.score)::float8 AS current_score, \
     ga.decided_score::float8 AS decided_score, \
     ga.decision_reason, ga.decided_by::text AS decided_by, \
     d.full_name AS decided_by_name, \
     ga.decided_at::text AS decided_at, \
     ga.created_at::text AS created_at, \
     ga.updated_at::text AS updated_at, \
     COALESCE(c.teacher_id = $2::uuid, false) \
         AS caller_is_class_teacher, \
     EXISTS (SELECT 1 FROM assignment_examiners ae \
             WHERE ae.assignment_id = s.assignment_id \
               AND ae.examiner_user_id = $2::uuid \
               AND ae.deleted_at IS NULL) \
         AS caller_is_assigned_examiner, \
     EXISTS (SELECT 1 FROM parent_student_links l \
             WHERE l.parent_user_id = $2::uuid \
               AND l.student_user_id = ga.student_id \
               AND l.center_id = ga.center_id \
               AND l.deleted_at IS NULL) \
         AS caller_is_linked_parent";

const APPEAL_FROM: &str = "FROM grade_appeals ga \
     JOIN classes c ON c.id = ga.class_id \
     JOIN users u ON u.id = ga.student_id \
     LEFT JOIN assignment_submissions s \
         ON s.id = ga.submission_id \
     LEFT JOIN assignments a ON a.id = s.assignment_id \
     LEFT JOIN quiz_attempts qa ON qa.id = ga.attempt_id \
     LEFT JOIN quizzes q ON q.id = qa.quiz_id \
     LEFT JOIN users d ON d.id = ga.decided_by";

fn appeal_from_row(row: &sqlx::postgres::PgRow) -> Result<AppealRow, ApiError> {
    Ok(AppealRow {
        id: row.try_get("id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        target_type: row.try_get("target_type")?,
        target_id: row.try_get("target_id")?,
        target_title: row.try_get("target_title")?,
        submission_version: row.try_get("submission_version")?,
        reason: row.try_get("reason")?,
        status: row.try_get("status")?,
        original_score: row.try_get("original_score")?,
        max_score: row.try_get("max_score")?,
        current_score: row.try_get("current_score")?,
        decided_score: row.try_get("decided_score")?,
        decision_reason: row.try_get("decision_reason")?,
        decided_by: row.try_get("decided_by")?,
        decided_by_name: row.try_get("decided_by_name")?,
        decided_at: row.try_get("decided_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        caller_is_class_teacher: row.try_get("caller_is_class_teacher")?,
        caller_is_assigned_examiner: row.try_get("caller_is_assigned_examiner")?,
        caller_is_linked_parent: row.try_get("caller_is_linked_parent")?,
    })
}

/// The caller's own submission as an appeal target,
/// locked against a concurrent resubmit/regrade. Another
/// student's or another center's submission reads as
/// missing.
pub async fn fetch_submission_target(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    submission_id: &str,
    student_id: &str,
) -> Result<Option<TargetFacts>, ApiError> {
    let row = sqlx::query(
        "SELECT s.class_id::text AS class_id, a.title, \
                c.code AS class_code, c.name AS class_name, \
                s.score::float8 AS score, \
                a.max_score::float8 AS max_score, \
                (a.grades_published AND s.score IS NOT NULL) \
                    AS published, \
                CASE WHEN COALESCE(a.grades_published_at, \
                                   s.graded_at) IS NULL \
                     THEN NULL \
                     ELSE floor(extract(epoch FROM \
                         (now() - COALESCE(a.grades_published_at, \
                                           s.graded_at))))::bigint \
                END AS seconds_since_publication, \
                s.version AS submission_version \
         FROM assignment_submissions s \
         JOIN assignments a ON a.id = s.assignment_id \
         JOIN classes c ON c.id = s.class_id \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.student_id = $3::uuid \
           AND s.deleted_at IS NULL AND a.deleted_at IS NULL \
           AND c.deleted_at IS NULL \
         FOR UPDATE OF s",
    )
    .bind(submission_id)
    .bind(center_id)
    .bind(student_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok(TargetFacts {
            class_id: row.try_get("class_id")?,
            title: row.try_get("title")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            score: row.try_get("score")?,
            max_score: row.try_get("max_score")?,
            published: row.try_get("published")?,
            seconds_since_publication: row.try_get("seconds_since_publication")?,
            submission_version: row.try_get("submission_version")?,
        })
    })
    .transpose()
}

/// The caller's own quiz attempt as an appeal target,
/// locked against a concurrent force-submit/void.
pub async fn fetch_attempt_target(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    attempt_id: &str,
    student_id: &str,
) -> Result<Option<TargetFacts>, ApiError> {
    let row = sqlx::query(
        "SELECT qa.class_id::text AS class_id, q.title, \
                c.code AS class_code, c.name AS class_name, \
                qa.score::float8 AS score, \
                qa.max_score::float8 AS max_score, \
                (qa.status = 'submitted' \
                    AND qa.score IS NOT NULL) AS published, \
                CASE WHEN qa.submitted_at IS NULL THEN NULL \
                     ELSE floor(extract(epoch FROM \
                         (now() - qa.submitted_at)))::bigint \
                END AS seconds_since_publication \
         FROM quiz_attempts qa \
         JOIN quizzes q ON q.id = qa.quiz_id \
         JOIN classes c ON c.id = qa.class_id \
         WHERE qa.id = $1::uuid AND qa.center_id = $2::uuid \
           AND qa.student_id = $3::uuid \
           AND qa.deleted_at IS NULL AND q.deleted_at IS NULL \
           AND c.deleted_at IS NULL \
         FOR UPDATE OF qa",
    )
    .bind(attempt_id)
    .bind(center_id)
    .bind(student_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok(TargetFacts {
            class_id: row.try_get("class_id")?,
            title: row.try_get("title")?,
            class_code: row.try_get("class_code")?,
            class_name: row.try_get("class_name")?,
            score: row.try_get("score")?,
            max_score: row.try_get("max_score")?,
            published: row.try_get("published")?,
            seconds_since_publication: row.try_get("seconds_since_publication")?,
            submission_version: None,
        })
    })
    .transpose()
}

/// Whether a pending appeal already exists for the
/// target (the partial unique index is the backstop).
pub async fn has_pending_appeal(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    target_type: &str,
    target_id: &str,
) -> Result<bool, ApiError> {
    let found = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM grade_appeals \
         WHERE status = 'pending' AND deleted_at IS NULL \
           AND (($1 = 'assignment_submission' \
                    AND submission_id = $2::uuid) \
                OR ($1 = 'quiz_attempt' \
                    AND attempt_id = $2::uuid)))",
    )
    .bind(target_type)
    .bind(target_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(found)
}

/// Values for one new appeal row, snapshotted from the
/// target facts at filing time.
pub struct NewAppeal<'a> {
    pub center_id: &'a str,
    pub class_id: &'a str,
    pub student_id: &'a str,
    pub target_type: &'a str,
    pub target_id: &'a str,
    pub submission_version: Option<i32>,
    pub reason: &'a str,
    pub original_score: f64,
    pub max_score: f64,
}

pub async fn insert_appeal(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    appeal: &NewAppeal<'_>,
) -> Result<String, sqlx::Error> {
    let submission_id = (appeal.target_type == "assignment_submission").then_some(appeal.target_id);
    let attempt_id = (appeal.target_type == "quiz_attempt").then_some(appeal.target_id);
    sqlx::query_scalar::<_, String>(
        "INSERT INTO grade_appeals \
             (center_id, class_id, student_id, target_type, \
              submission_id, attempt_id, submission_version, \
              reason, original_score, max_score, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid, \
                 $6::uuid, $7, $8, $9::numeric, $10::numeric, \
                 $3::uuid, $3::uuid) \
         RETURNING id::text",
    )
    .bind(appeal.center_id)
    .bind(appeal.class_id)
    .bind(appeal.student_id)
    .bind(appeal.target_type)
    .bind(submission_id)
    .bind(attempt_id)
    .bind(appeal.submission_version)
    .bind(appeal.reason)
    .bind(appeal.original_score)
    .bind(appeal.max_score)
    .fetch_one(&mut **tx)
    .await
}

/// One appeal of the caller's center with scope facts;
/// the service decides visibility from the facts.
pub async fn fetch_appeal(
    pool: &PgPool,
    center_id: &str,
    caller_id: &str,
    appeal_id: &str,
) -> Result<Option<AppealRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {APPEAL_COLUMNS} {APPEAL_FROM} \
         WHERE ga.center_id = $1::uuid AND ga.id = $3::uuid \
           AND ga.deleted_at IS NULL"
    )))
    .bind(center_id)
    .bind(caller_id)
    .bind(appeal_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(appeal_from_row).transpose()
}

/// One appeal locked for a decision/withdrawal inside
/// its transaction.
pub async fn lock_appeal(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    caller_id: &str,
    appeal_id: &str,
) -> Result<Option<AppealRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {APPEAL_COLUMNS} {APPEAL_FROM} \
         WHERE ga.center_id = $1::uuid AND ga.id = $3::uuid \
           AND ga.deleted_at IS NULL \
         FOR UPDATE OF ga"
    )))
    .bind(center_id)
    .bind(caller_id)
    .bind(appeal_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.as_ref().map(appeal_from_row).transpose()
}

/// Which read scopes the caller's roles open; the list
/// query unions them so a mixed-role account sees the
/// union and pagination stays correct.
#[derive(Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per read scope, unioned in the list query"
)]
pub struct ReadScopes {
    pub center_wide: bool,
    pub class_teacher: bool,
    pub assigned_examiner: bool,
    pub own: bool,
    pub linked_parent: bool,
}

const LIST_SCOPE: &str = "ga.center_id = $1::uuid \
     AND ga.deleted_at IS NULL \
     AND ($3::boolean \
          OR ($4::boolean AND c.teacher_id = $2::uuid) \
          OR ($5::boolean AND EXISTS \
              (SELECT 1 FROM assignment_examiners ae \
               WHERE ae.assignment_id = s.assignment_id \
                 AND ae.examiner_user_id = $2::uuid \
                 AND ae.deleted_at IS NULL)) \
          OR ($6::boolean AND ga.student_id = $2::uuid) \
          OR ($7::boolean AND EXISTS \
              (SELECT 1 FROM parent_student_links l \
               WHERE l.parent_user_id = $2::uuid \
                 AND l.student_user_id = ga.student_id \
                 AND l.center_id = ga.center_id \
                 AND l.deleted_at IS NULL))) \
     AND ($8::text IS NULL OR ga.status = $8) \
     AND ($9::text IS NULL OR ga.target_type = $9)";

/// Appeals visible to the caller, newest first, with the
/// scoped total for pagination.
#[expect(
    clippy::too_many_arguments,
    reason = "center, caller, scopes, filters and paging are the list contract"
)]
pub async fn list_appeals(
    pool: &PgPool,
    center_id: &str,
    caller_id: &str,
    scopes: ReadScopes,
    status: Option<&str>,
    target_type: Option<&str>,
    per_page: i64,
    offset: i64,
) -> Result<(Vec<AppealRow>, i64), ApiError> {
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) {APPEAL_FROM} WHERE {LIST_SCOPE}"
    )))
    .bind(center_id)
    .bind(caller_id)
    .bind(scopes.center_wide)
    .bind(scopes.class_teacher)
    .bind(scopes.assigned_examiner)
    .bind(scopes.own)
    .bind(scopes.linked_parent)
    .bind(status)
    .bind(target_type)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {APPEAL_COLUMNS} {APPEAL_FROM} WHERE {LIST_SCOPE} \
         ORDER BY ga.created_at DESC, ga.id LIMIT $10 OFFSET $11"
    )))
    .bind(center_id)
    .bind(caller_id)
    .bind(scopes.center_wide)
    .bind(scopes.class_teacher)
    .bind(scopes.assigned_examiner)
    .bind(scopes.own)
    .bind(scopes.linked_parent)
    .bind(status)
    .bind(target_type)
    .bind(per_page)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let appeals = rows
        .iter()
        .map(appeal_from_row)
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok((appeals, total))
}

/// The student's own published grades still inside the
/// appeal window, newest first, capped for the picker.
pub async fn list_eligible_targets(
    pool: &PgPool,
    center_id: &str,
    student_id: &str,
    window_days: i64,
) -> Result<Vec<EligibleTargetRow>, ApiError> {
    let rows = sqlx::query(
        "SELECT target_type, target_id, target_title, \
                class_code, class_name, score, max_score, \
                published_at::text AS published_at, \
                (published_at + make_interval(days => $3::int))::text \
                    AS appeal_deadline_at, \
                has_pending_appeal \
         FROM ( \
             SELECT 'assignment_submission' AS target_type, \
                    s.id::text AS target_id, a.title AS target_title, \
                    c.code AS class_code, c.name AS class_name, \
                    s.score::float8 AS score, \
                    a.max_score::float8 AS max_score, \
                    COALESCE(a.grades_published_at, s.graded_at) \
                        AS published_at, \
                    EXISTS (SELECT 1 FROM grade_appeals ga \
                            WHERE ga.submission_id = s.id \
                              AND ga.status = 'pending' \
                              AND ga.deleted_at IS NULL) \
                        AS has_pending_appeal \
             FROM assignment_submissions s \
             JOIN assignments a ON a.id = s.assignment_id \
             JOIN classes c ON c.id = s.class_id \
             WHERE s.center_id = $1::uuid \
               AND s.student_id = $2::uuid \
               AND s.deleted_at IS NULL AND a.deleted_at IS NULL \
               AND c.deleted_at IS NULL \
               AND a.grades_published AND s.score IS NOT NULL \
               AND COALESCE(a.grades_published_at, s.graded_at) \
                   >= now() - make_interval(days => $3::int) \
             UNION ALL \
             SELECT 'quiz_attempt', qa.id::text, q.title, \
                    c.code, c.name, qa.score::float8, \
                    qa.max_score::float8, qa.submitted_at, \
                    EXISTS (SELECT 1 FROM grade_appeals ga \
                            WHERE ga.attempt_id = qa.id \
                              AND ga.status = 'pending' \
                              AND ga.deleted_at IS NULL) \
             FROM quiz_attempts qa \
             JOIN quizzes q ON q.id = qa.quiz_id \
             JOIN classes c ON c.id = qa.class_id \
             WHERE qa.center_id = $1::uuid \
               AND qa.student_id = $2::uuid \
               AND qa.deleted_at IS NULL AND q.deleted_at IS NULL \
               AND c.deleted_at IS NULL \
               AND qa.status = 'submitted' \
               AND qa.score IS NOT NULL \
               AND qa.submitted_at \
                   >= now() - make_interval(days => $3::int) \
         ) eligible \
         ORDER BY published_at DESC, target_id LIMIT 100",
    )
    .bind(center_id)
    .bind(student_id)
    .bind(window_days)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(EligibleTargetRow {
                target_type: row.try_get("target_type")?,
                target_id: row.try_get("target_id")?,
                target_title: row.try_get("target_title")?,
                class_code: row.try_get("class_code")?,
                class_name: row.try_get("class_name")?,
                score: row.try_get("score")?,
                max_score: row.try_get("max_score")?,
                published_at: row.try_get("published_at")?,
                appeal_deadline_at: row.try_get("appeal_deadline_at")?,
                has_pending_appeal: row.try_get("has_pending_appeal")?,
            })
        })
        .collect()
}

/// Live target state at decision time.
pub async fn fetch_target_state(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    target_type: &str,
    target_id: &str,
) -> Result<Option<TargetState>, ApiError> {
    if target_type == "assignment_submission" {
        let row = sqlx::query(
            "SELECT score::float8 AS score, version \
             FROM assignment_submissions \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(target_id)
        .bind(center_id)
        .fetch_optional(&mut **tx)
        .await?;
        return row
            .map(|row| {
                Ok(TargetState {
                    score: row.try_get("score")?,
                    submission_version: row.try_get("version")?,
                    attempt_status: None,
                })
            })
            .transpose();
    }
    let row = sqlx::query(
        "SELECT score::float8 AS score, status \
         FROM quiz_attempts \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(target_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok(TargetState {
            score: row.try_get("score")?,
            submission_version: None,
            attempt_status: row.try_get("status")?,
        })
    })
    .transpose()
}

/// Write the adjusted score to the real grade store.
/// An assignment adjustment clears the rubric criterion
/// breakdown like plain grading, so the stored total
/// never disagrees with a stale split; a quiz adjustment
/// leaves `correct_count` untouched.
pub async fn apply_adjusted_score(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    target_type: &str,
    target_id: &str,
    new_score: f64,
    decider_id: &str,
) -> Result<(), ApiError> {
    if target_type == "assignment_submission" {
        sqlx::query(
            "UPDATE assignment_submissions \
             SET score = $3::numeric, graded_by = $4::uuid, \
                 graded_at = now(), updated_at = now() \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL",
        )
        .bind(target_id)
        .bind(center_id)
        .bind(new_score)
        .bind(decider_id)
        .execute(&mut **tx)
        .await?;
        sqlx::query(
            "UPDATE submission_criterion_scores \
             SET deleted_at = now(), updated_at = now() \
             WHERE submission_id = $1::uuid \
               AND deleted_at IS NULL",
        )
        .bind(target_id)
        .execute(&mut **tx)
        .await?;
    } else {
        sqlx::query(
            "UPDATE quiz_attempts \
             SET score = $3::numeric, updated_at = now(), \
                 updated_by = $4::uuid \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL AND status = 'submitted'",
        )
        .bind(target_id)
        .bind(center_id)
        .bind(new_score)
        .bind(decider_id)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Record the decision on the appeal row itself.
pub async fn update_appeal_decision(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    appeal_id: &str,
    status: &str,
    decided_score: Option<f64>,
    decision_reason: &str,
    decider_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE grade_appeals \
         SET status = $3, decided_score = $4::numeric, \
             decision_reason = $5, decided_by = $6::uuid, \
             decided_at = now(), updated_at = now(), \
             updated_by = $6::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'pending' AND deleted_at IS NULL",
    )
    .bind(appeal_id)
    .bind(center_id)
    .bind(status)
    .bind(decided_score)
    .bind(decision_reason)
    .bind(decider_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Withdraw one pending appeal (the student themself).
pub async fn update_appeal_withdrawn(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    appeal_id: &str,
    student_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE grade_appeals \
         SET status = 'withdrawn', updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'pending' AND deleted_at IS NULL",
    )
    .bind(appeal_id)
    .bind(center_id)
    .bind(student_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Audit one appeal write inside its transaction.
/// Metadata is target type and status only -- never the
/// appeal reason, decision reason or scores.
pub async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_id: &str,
    action: &str,
    appeal_id: &str,
    target_type: &str,
    status: &str,
) -> Result<(), ApiError> {
    let metadata = serde_json::json!({
        "targetType": target_type,
        "status": status,
    });
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, 'grade_appeal', $4, $5::jsonb)",
    )
    .bind(center_id)
    .bind(actor_id)
    .bind(action)
    .bind(appeal_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}
