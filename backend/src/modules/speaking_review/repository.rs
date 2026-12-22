//! SQL repository for the speaking grading /
//! AI review registry (feature 63): every query
//! is scoped by the caller's `center_id`, and
//! writes run inside the service transaction
//! together with their audit rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

/// One speaking rubric of a center, with its
/// criterion rollups.
#[derive(Debug, Clone)]
pub struct RubricRow {
    pub id: String,
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    pub language_code: String,
    pub status: String,
    pub criteria_total: i64,
    pub max_total_score: i64,
    pub sessions_total: i64,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One criterion of a speaking rubric.
#[derive(Debug, Clone)]
pub struct CriterionRow {
    pub id: String,
    pub rubric_id: String,
    pub rubric_code: Option<String>,
    pub rubric_title: Option<String>,
    pub rubric_status: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub max_score: i32,
    pub sort_order: i32,
    pub created_at: String,
    pub updated_at: String,
}

/// One speaking grading session. Only the
/// recording reference and its SHA-256 hash are
/// stored, never the recording itself. The
/// total score is computed from the criterion
/// scores.
#[derive(Debug, Clone)]
pub struct SessionRow {
    pub id: String,
    pub rubric_id: String,
    pub rubric_code: Option<String>,
    pub rubric_title: Option<String>,
    pub title: String,
    pub prompt_text: Option<String>,
    pub student_id: Option<String>,
    pub student_name: Option<String>,
    pub class_id: Option<String>,
    pub class_name: Option<String>,
    pub recording_reference: Option<String>,
    pub recording_hash_sha256: Option<String>,
    pub duration_seconds: Option<i32>,
    pub status: String,
    pub overall_comment: Option<String>,
    pub return_reason: Option<String>,
    pub criteria_total: i64,
    pub scores_total: i64,
    pub total_score: i64,
    pub max_total_score: i64,
    pub submitted_at: Option<String>,
    pub reviewed_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One staff-recorded criterion score of a
/// session.
#[derive(Debug, Clone)]
pub struct ScoreRow {
    pub id: String,
    pub session_id: String,
    pub criterion_id: String,
    pub criterion_name: Option<String>,
    pub criterion_max_score: Option<i32>,
    pub criterion_sort_order: Option<i32>,
    pub session_status: Option<String>,
    pub score: i32,
    pub comment: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Registry counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub rubrics_total: i64,
    pub rubrics_draft: i64,
    pub rubrics_active: i64,
    pub rubrics_disabled: i64,
    pub criteria_total: i64,
    pub sessions_total: i64,
    pub sessions_draft: i64,
    pub sessions_submitted: i64,
    pub sessions_reviewed: i64,
    pub sessions_returned: i64,
    pub sessions_cancelled: i64,
    pub scores_total: i64,
}

// sum(integer) is bigint in PostgreSQL and
// sum(bigint) is numeric; every sum below is
// cast to bigint so it decodes as i64.
const RUBRIC_COLUMNS: &str = "r.id::text AS id, r.code, r.title, \
    r.description, r.language_code, r.status, \
    (SELECT count(*) FROM speaking_rubric_criteria c \
     WHERE c.rubric_id = r.id \
       AND c.deleted_at IS NULL) AS criteria_total, \
    (SELECT coalesce(sum(c.max_score), 0)::bigint \
     FROM speaking_rubric_criteria c \
     WHERE c.rubric_id = r.id \
       AND c.deleted_at IS NULL) AS max_total_score, \
    (SELECT count(*) FROM speaking_review_sessions s \
     WHERE s.rubric_id = r.id \
       AND s.deleted_at IS NULL) AS sessions_total, \
    u.full_name AS created_by_name, \
    r.created_at::text AS created_at, \
    r.updated_at::text AS updated_at";

const RUBRIC_FROM: &str = "FROM speaking_rubrics r \
    LEFT JOIN users u ON u.id = r.created_by";

const CRITERION_COLUMNS: &str = "c.id::text AS id, \
    c.rubric_id::text AS rubric_id, \
    r.code AS rubric_code, r.title AS rubric_title, \
    r.status AS rubric_status, \
    c.name, c.description, c.max_score, c.sort_order, \
    c.created_at::text AS created_at, \
    c.updated_at::text AS updated_at";

const CRITERION_FROM: &str = "FROM speaking_rubric_criteria c \
    LEFT JOIN speaking_rubrics r ON r.id = c.rubric_id";

const SESSION_COLUMNS: &str = "s.id::text AS id, \
    s.rubric_id::text AS rubric_id, \
    r.code AS rubric_code, r.title AS rubric_title, \
    s.title, s.prompt_text, \
    s.student_id::text AS student_id, s.student_name, \
    s.class_id::text AS class_id, s.class_name, \
    s.recording_reference, s.recording_hash_sha256, \
    s.duration_seconds, s.status, \
    s.overall_comment, s.return_reason, \
    (SELECT count(*) FROM speaking_rubric_criteria c \
     WHERE c.rubric_id = s.rubric_id \
       AND c.deleted_at IS NULL) AS criteria_total, \
    (SELECT count(*) FROM speaking_review_scores sc \
     WHERE sc.session_id = s.id \
       AND sc.deleted_at IS NULL) AS scores_total, \
    (SELECT coalesce(sum(sc.score), 0)::bigint \
     FROM speaking_review_scores sc \
     WHERE sc.session_id = s.id \
       AND sc.deleted_at IS NULL) AS total_score, \
    (SELECT coalesce(sum(c.max_score), 0)::bigint \
     FROM speaking_rubric_criteria c \
     WHERE c.rubric_id = s.rubric_id \
       AND c.deleted_at IS NULL) AS max_total_score, \
    s.submitted_at::text AS submitted_at, \
    s.reviewed_at::text AS reviewed_at, \
    u.full_name AS created_by_name, \
    s.created_at::text AS created_at, \
    s.updated_at::text AS updated_at";

const SESSION_FROM: &str = "FROM speaking_review_sessions s \
    LEFT JOIN speaking_rubrics r ON r.id = s.rubric_id \
    LEFT JOIN users u ON u.id = s.created_by";

const SCORE_COLUMNS: &str = "sc.id::text AS id, \
    sc.session_id::text AS session_id, \
    sc.criterion_id::text AS criterion_id, \
    c.name AS criterion_name, \
    c.max_score AS criterion_max_score, \
    c.sort_order AS criterion_sort_order, \
    s.status AS session_status, \
    sc.score, sc.comment, \
    sc.created_at::text AS created_at, \
    sc.updated_at::text AS updated_at";

const SCORE_FROM: &str = "FROM speaking_review_scores sc \
    LEFT JOIN speaking_rubric_criteria c \
        ON c.id = sc.criterion_id \
    LEFT JOIN speaking_review_sessions s \
        ON s.id = sc.session_id";

fn rubric_from_row(row: &sqlx::postgres::PgRow) -> Result<RubricRow, ApiError> {
    Ok(RubricRow {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        language_code: row.try_get("language_code")?,
        status: row.try_get("status")?,
        criteria_total: row.try_get("criteria_total")?,
        max_total_score: row.try_get("max_total_score")?,
        sessions_total: row.try_get("sessions_total")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn criterion_from_row(row: &sqlx::postgres::PgRow) -> Result<CriterionRow, ApiError> {
    Ok(CriterionRow {
        id: row.try_get("id")?,
        rubric_id: row.try_get("rubric_id")?,
        rubric_code: row.try_get("rubric_code")?,
        rubric_title: row.try_get("rubric_title")?,
        rubric_status: row.try_get("rubric_status")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        max_score: row.try_get("max_score")?,
        sort_order: row.try_get("sort_order")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn session_from_row(row: &sqlx::postgres::PgRow) -> Result<SessionRow, ApiError> {
    Ok(SessionRow {
        id: row.try_get("id")?,
        rubric_id: row.try_get("rubric_id")?,
        rubric_code: row.try_get("rubric_code")?,
        rubric_title: row.try_get("rubric_title")?,
        title: row.try_get("title")?,
        prompt_text: row.try_get("prompt_text")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        class_id: row.try_get("class_id")?,
        class_name: row.try_get("class_name")?,
        recording_reference: row.try_get("recording_reference")?,
        recording_hash_sha256: row.try_get("recording_hash_sha256")?,
        duration_seconds: row.try_get("duration_seconds")?,
        status: row.try_get("status")?,
        overall_comment: row.try_get("overall_comment")?,
        return_reason: row.try_get("return_reason")?,
        criteria_total: row.try_get("criteria_total")?,
        scores_total: row.try_get("scores_total")?,
        total_score: row.try_get("total_score")?,
        max_total_score: row.try_get("max_total_score")?,
        submitted_at: row.try_get("submitted_at")?,
        reviewed_at: row.try_get("reviewed_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn score_from_row(row: &sqlx::postgres::PgRow) -> Result<ScoreRow, ApiError> {
    Ok(ScoreRow {
        id: row.try_get("id")?,
        session_id: row.try_get("session_id")?,
        criterion_id: row.try_get("criterion_id")?,
        criterion_name: row.try_get("criterion_name")?,
        criterion_max_score: row.try_get("criterion_max_score")?,
        criterion_sort_order: row.try_get("criterion_sort_order")?,
        session_status: row.try_get("session_status")?,
        score: row.try_get("score")?,
        comment: row.try_get("comment")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

// ---------------------------------------------------------------------
// Rubrics
// ---------------------------------------------------------------------

/// Whether another live rubric of this center
/// already uses the code.
pub async fn code_taken(
    pool: &PgPool,
    center_id: &str,
    code: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM speaking_rubrics \
         WHERE center_id = $1::uuid AND code = $2 \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR id <> $3::uuid)",
    )
    .bind(center_id)
    .bind(code)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_rubrics(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RubricRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM speaking_rubrics \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2)",
    )
    .bind(center_id)
    .bind(status)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUBRIC_COLUMNS} {RUBRIC_FROM} \
         WHERE r.center_id = $1::uuid AND r.deleted_at IS NULL \
           AND ($2::text IS NULL OR r.status = $2) \
         ORDER BY (r.status = 'active') DESC, \
                  r.created_at DESC, r.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut rubrics = Vec::with_capacity(rows.len());
    for row in &rows {
        rubrics.push(rubric_from_row(row)?);
    }
    Ok((rubrics, total))
}

pub async fn get_rubric(
    pool: &PgPool,
    center_id: &str,
    rubric_id: &str,
) -> Result<Option<RubricRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RUBRIC_COLUMNS} {RUBRIC_FROM} \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL"
    )))
    .bind(rubric_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(rubric_from_row).transpose()
}

/// Validated rubric fields ready to persist.
pub struct RubricFields {
    pub code: String,
    pub title: String,
    pub description: Option<String>,
    pub language_code: String,
}

pub async fn insert_rubric_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &RubricFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO speaking_rubrics \
             (center_id, code, title, description, \
              language_code, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, \
                 $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.code)
    .bind(&fields.title)
    .bind(&fields.description)
    .bind(&fields.language_code)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_rubric_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    rubric_id: &str,
    fields: &RubricFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE speaking_rubrics SET \
             code = $3, title = $4, description = $5, \
             language_code = $6, \
             updated_at = now(), updated_by = $7::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(rubric_id)
    .bind(center_id)
    .bind(&fields.code)
    .bind(&fields.title)
    .bind(&fields.description)
    .bind(&fields.language_code)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one rubric row and returns the fields
/// the lifecycle transitions decide on, so
/// concurrent transitions serialize per rubric.
pub struct LockedRubric {
    pub language_code: String,
    pub status: String,
    pub criteria_total: i64,
    pub sessions_total: i64,
}

pub async fn lock_rubric_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    rubric_id: &str,
) -> Result<Option<LockedRubric>, ApiError> {
    let row = sqlx::query(
        "SELECT r.language_code, r.status, \
                (SELECT count(*) \
                 FROM speaking_rubric_criteria c \
                 WHERE c.rubric_id = r.id \
                   AND c.deleted_at IS NULL) \
                    AS criteria_total, \
                (SELECT count(*) \
                 FROM speaking_review_sessions s \
                 WHERE s.rubric_id = r.id \
                   AND s.deleted_at IS NULL) \
                    AS sessions_total \
         FROM speaking_rubrics r \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL FOR UPDATE OF r",
    )
    .bind(rubric_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedRubric {
            language_code: row.try_get("language_code")?,
            status: row.try_get("status")?,
            criteria_total: row.try_get("criteria_total")?,
            sessions_total: row.try_get("sessions_total")?,
        })
    })
    .transpose()
}

pub async fn set_rubric_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    rubric_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE speaking_rubrics SET \
             status = $3, updated_at = now(), \
             updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(rubric_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_rubric_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    rubric_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE speaking_rubrics SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(rubric_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Criteria
// ---------------------------------------------------------------------

/// Whether another live criterion of the rubric
/// already holds the sort order.
pub async fn criterion_order_taken(
    pool: &PgPool,
    center_id: &str,
    rubric_id: &str,
    sort_order: i32,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM speaking_rubric_criteria \
         WHERE center_id = $1::uuid \
           AND rubric_id = $2::uuid \
           AND sort_order = $3 \
           AND deleted_at IS NULL \
           AND ($4::text IS NULL OR id <> $4::uuid)",
    )
    .bind(center_id)
    .bind(rubric_id)
    .bind(sort_order)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_criteria(
    pool: &PgPool,
    center_id: &str,
    rubric_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<CriterionRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM speaking_rubric_criteria \
         WHERE center_id = $1::uuid \
           AND rubric_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(rubric_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CRITERION_COLUMNS} {CRITERION_FROM} \
         WHERE c.center_id = $1::uuid \
           AND c.rubric_id = $2::uuid \
           AND c.deleted_at IS NULL \
         ORDER BY c.sort_order ASC, c.created_at ASC, c.id ASC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(rubric_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut criteria = Vec::with_capacity(rows.len());
    for row in &rows {
        criteria.push(criterion_from_row(row)?);
    }
    Ok((criteria, total))
}

pub async fn get_criterion(
    pool: &PgPool,
    center_id: &str,
    criterion_id: &str,
) -> Result<Option<CriterionRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CRITERION_COLUMNS} {CRITERION_FROM} \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL"
    )))
    .bind(criterion_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(criterion_from_row).transpose()
}

/// Validated criterion fields ready to persist.
pub struct CriterionFields {
    pub name: String,
    pub description: Option<String>,
    pub max_score: i32,
    pub sort_order: i32,
}

pub async fn insert_criterion_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    rubric_id: &str,
    fields: &CriterionFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO speaking_rubric_criteria \
             (center_id, rubric_id, name, description, \
              max_score, sort_order, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(rubric_id)
    .bind(&fields.name)
    .bind(&fields.description)
    .bind(fields.max_score)
    .bind(fields.sort_order)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_criterion_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    criterion_id: &str,
    fields: &CriterionFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE speaking_rubric_criteria SET \
             name = $3, description = $4, \
             max_score = $5, sort_order = $6, \
             updated_at = now(), updated_by = $7::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(criterion_id)
    .bind(center_id)
    .bind(&fields.name)
    .bind(&fields.description)
    .bind(fields.max_score)
    .bind(fields.sort_order)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_criterion_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    criterion_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE speaking_rubric_criteria \
         SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(criterion_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one criterion row and returns its
/// rubric, maximum score and sort order.
pub struct LockedCriterion {
    pub rubric_id: String,
    pub max_score: i32,
    pub sort_order: i32,
}

pub async fn lock_criterion_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    criterion_id: &str,
) -> Result<Option<LockedCriterion>, ApiError> {
    let row = sqlx::query(
        "SELECT rubric_id::text AS rubric_id, \
                max_score, sort_order \
         FROM speaking_rubric_criteria \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(criterion_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedCriterion {
            rubric_id: row.try_get("rubric_id")?,
            max_score: row.try_get("max_score")?,
            sort_order: row.try_get("sort_order")?,
        })
    })
    .transpose()
}

// ---------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------

pub async fn list_sessions(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    rubric_id: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SessionRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM speaking_review_sessions \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR rubric_id = $3::uuid)",
    )
    .bind(center_id)
    .bind(status)
    .bind(rubric_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SESSION_COLUMNS} {SESSION_FROM} \
         WHERE s.center_id = $1::uuid \
           AND s.deleted_at IS NULL \
           AND ($2::text IS NULL OR s.status = $2) \
           AND ($3::text IS NULL OR s.rubric_id = $3::uuid) \
         ORDER BY (s.status = 'submitted') DESC, \
                  (s.status = 'returned') DESC, \
                  s.created_at DESC, s.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(status)
    .bind(rubric_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut sessions = Vec::with_capacity(rows.len());
    for row in &rows {
        sessions.push(session_from_row(row)?);
    }
    Ok((sessions, total))
}

pub async fn get_session(
    pool: &PgPool,
    center_id: &str,
    session_id: &str,
) -> Result<Option<SessionRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SESSION_COLUMNS} {SESSION_FROM} \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL"
    )))
    .bind(session_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(session_from_row).transpose()
}

/// Validated session fields ready to persist.
pub struct SessionFields {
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

pub async fn insert_session_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &SessionFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO speaking_review_sessions \
             (center_id, rubric_id, title, prompt_text, \
              student_id, student_name, \
              class_id, class_name, \
              recording_reference, \
              recording_hash_sha256, duration_seconds, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, \
                 $5::uuid, $6, $7::uuid, $8, $9, $10, \
                 $11, $12::uuid, $12::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.rubric_id)
    .bind(&fields.title)
    .bind(&fields.prompt_text)
    .bind(&fields.student_id)
    .bind(&fields.student_name)
    .bind(&fields.class_id)
    .bind(&fields.class_name)
    .bind(&fields.recording_reference)
    .bind(&fields.recording_hash_sha256)
    .bind(fields.duration_seconds)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Replaces the editable fields of one session.
/// The rubric is not editable: scores already
/// recorded point at its criteria.
pub async fn update_session_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    session_id: &str,
    fields: &SessionFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE speaking_review_sessions SET \
             title = $3, prompt_text = $4, \
             student_id = $5::uuid, student_name = $6, \
             class_id = $7::uuid, class_name = $8, \
             recording_reference = $9, \
             recording_hash_sha256 = $10, \
             duration_seconds = $11, \
             updated_at = now(), updated_by = $12::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(session_id)
    .bind(center_id)
    .bind(&fields.title)
    .bind(&fields.prompt_text)
    .bind(&fields.student_id)
    .bind(&fields.student_name)
    .bind(&fields.class_id)
    .bind(&fields.class_name)
    .bind(&fields.recording_reference)
    .bind(&fields.recording_hash_sha256)
    .bind(fields.duration_seconds)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one session row and returns the fields
/// the lifecycle transitions decide on, so
/// concurrent transitions serialize per session.
pub struct LockedSession {
    pub rubric_id: String,
    pub status: String,
    pub criteria_total: i64,
    pub scores_total: i64,
}

pub async fn lock_session_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    session_id: &str,
) -> Result<Option<LockedSession>, ApiError> {
    let row = sqlx::query(
        "SELECT s.rubric_id::text AS rubric_id, s.status, \
                (SELECT count(*) \
                 FROM speaking_rubric_criteria c \
                 WHERE c.rubric_id = s.rubric_id \
                   AND c.deleted_at IS NULL) \
                    AS criteria_total, \
                (SELECT count(*) \
                 FROM speaking_review_scores sc \
                 WHERE sc.session_id = s.id \
                   AND sc.deleted_at IS NULL) \
                    AS scores_total \
         FROM speaking_review_sessions s \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL FOR UPDATE OF s",
    )
    .bind(session_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedSession {
            rubric_id: row.try_get("rubric_id")?,
            status: row.try_get("status")?,
            criteria_total: row.try_get("criteria_total")?,
            scores_total: row.try_get("scores_total")?,
        })
    })
    .transpose()
}

/// Moves one session to a new lifecycle status,
/// stamping submitted/reviewed times and the
/// return reason where the transition implies
/// them. `overall_comment` is only overwritten
/// when stated, so a review without a comment
/// keeps the draft comment.
pub async fn set_session_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    session_id: &str,
    status: &str,
    overall_comment: Option<&str>,
    return_reason: Option<&str>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE speaking_review_sessions SET \
             status = $3, \
             submitted_at = CASE \
                 WHEN $3 = 'submitted' THEN now() \
                 ELSE submitted_at END, \
             reviewed_at = CASE \
                 WHEN $3 = 'reviewed' THEN now() \
                 WHEN $3 = 'submitted' THEN NULL \
                 ELSE reviewed_at END, \
             overall_comment = coalesce($5, overall_comment), \
             return_reason = CASE \
                 WHEN $3 = 'returned' THEN $6 \
                 WHEN $3 = 'submitted' THEN NULL \
                 ELSE return_reason END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(session_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .bind(overall_comment)
    .bind(return_reason)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_session_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    session_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE speaking_review_sessions \
         SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(session_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Scores
// ---------------------------------------------------------------------

pub async fn list_scores(
    pool: &PgPool,
    center_id: &str,
    session_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ScoreRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM speaking_review_scores \
         WHERE center_id = $1::uuid \
           AND session_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(session_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SCORE_COLUMNS} {SCORE_FROM} \
         WHERE sc.center_id = $1::uuid \
           AND sc.session_id = $2::uuid \
           AND sc.deleted_at IS NULL \
         ORDER BY c.sort_order ASC NULLS LAST, \
                  sc.created_at ASC, sc.id ASC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(session_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut scores = Vec::with_capacity(rows.len());
    for row in &rows {
        scores.push(score_from_row(row)?);
    }
    Ok((scores, total))
}

pub async fn get_score(
    pool: &PgPool,
    center_id: &str,
    score_id: &str,
) -> Result<Option<ScoreRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SCORE_COLUMNS} {SCORE_FROM} \
         WHERE sc.id = $1::uuid AND sc.center_id = $2::uuid \
           AND sc.deleted_at IS NULL"
    )))
    .bind(score_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(score_from_row).transpose()
}

/// Creates or replaces the live score of one
/// criterion of a session and returns its id.
/// Runs under the session lock taken by the
/// service, so the update-then-insert cannot
/// race a second writer of the same session.
pub async fn upsert_score_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    session_id: &str,
    criterion_id: &str,
    score: i32,
    comment: Option<&str>,
) -> Result<String, ApiError> {
    let updated: Option<String> = sqlx::query_scalar(
        "UPDATE speaking_review_scores SET \
             score = $4, comment = $5, \
             updated_at = now(), updated_by = $6::uuid \
         WHERE center_id = $1::uuid \
           AND session_id = $2::uuid \
           AND criterion_id = $3::uuid \
           AND deleted_at IS NULL \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(session_id)
    .bind(criterion_id)
    .bind(score)
    .bind(comment)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(id) = updated {
        return Ok(id);
    }
    let id: String = sqlx::query_scalar(
        "INSERT INTO speaking_review_scores \
             (center_id, session_id, criterion_id, \
              score, comment, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, \
                 $6::uuid, $6::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(session_id)
    .bind(criterion_id)
    .bind(score)
    .bind(comment)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn delete_score_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    score_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE speaking_review_scores \
         SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(score_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one score row and returns its session
/// and criterion ids.
pub struct LockedScore {
    pub session_id: String,
    pub criterion_id: String,
}

pub async fn lock_score_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    score_id: &str,
) -> Result<Option<LockedScore>, ApiError> {
    let row = sqlx::query(
        "SELECT session_id::text AS session_id, \
                criterion_id::text AS criterion_id \
         FROM speaking_review_scores \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(score_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedScore {
            session_id: row.try_get("session_id")?,
            criterion_id: row.try_get("criterion_id")?,
        })
    })
    .transpose()
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM speaking_rubrics \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS rubrics_total, \
           (SELECT count(*) FROM speaking_rubrics \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'draft') AS rubrics_draft, \
           (SELECT count(*) FROM speaking_rubrics \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'active') AS rubrics_active, \
           (SELECT count(*) FROM speaking_rubrics \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'disabled') \
               AS rubrics_disabled, \
           (SELECT count(*) \
            FROM speaking_rubric_criteria c \
            JOIN speaking_rubrics r ON r.id = c.rubric_id \
            WHERE c.center_id = $1::uuid \
              AND c.deleted_at IS NULL \
              AND r.deleted_at IS NULL) \
               AS criteria_total, \
           (SELECT count(*) FROM speaking_review_sessions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS sessions_total, \
           (SELECT count(*) FROM speaking_review_sessions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'draft') AS sessions_draft, \
           (SELECT count(*) FROM speaking_review_sessions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'submitted') \
               AS sessions_submitted, \
           (SELECT count(*) FROM speaking_review_sessions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'reviewed') \
               AS sessions_reviewed, \
           (SELECT count(*) FROM speaking_review_sessions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'returned') \
               AS sessions_returned, \
           (SELECT count(*) FROM speaking_review_sessions \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'cancelled') \
               AS sessions_cancelled, \
           (SELECT count(*) FROM speaking_review_scores sc \
            JOIN speaking_review_sessions s \
                ON s.id = sc.session_id \
            WHERE sc.center_id = $1::uuid \
              AND sc.deleted_at IS NULL \
              AND s.deleted_at IS NULL) AS scores_total",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        rubrics_total: row.try_get("rubrics_total")?,
        rubrics_draft: row.try_get("rubrics_draft")?,
        rubrics_active: row.try_get("rubrics_active")?,
        rubrics_disabled: row.try_get("rubrics_disabled")?,
        criteria_total: row.try_get("criteria_total")?,
        sessions_total: row.try_get("sessions_total")?,
        sessions_draft: row.try_get("sessions_draft")?,
        sessions_submitted: row.try_get("sessions_submitted")?,
        sessions_reviewed: row.try_get("sessions_reviewed")?,
        sessions_returned: row.try_get("sessions_returned")?,
        sessions_cancelled: row.try_get("sessions_cancelled")?,
        scores_total: row.try_get("scores_total")?,
    })
}

pub async fn audit_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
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
    .bind(user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}
