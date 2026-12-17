//! Post-exam item analysis (phase 9, feature 103, issue
//! #175): actual difficulty, discrimination, per-option
//! selection rates and per-exam/per-class statistics, with
//! revise/retire suggestions for poor-quality questions.
//!
//! Everything is computed on read from submitted attempts:
//! the paper snapshot each student actually held (answer key
//! included) plus their submitted answers, graded with the
//! same `grade_answer` rule as submission, so the analysis
//! can never drift from the stored scores and editing the
//! bank afterwards does not rewrite history. No snapshot
//! table is persisted (migration 0061 only seeds the
//! permission) and suggestions are advisory: this module
//! never edits, archives or deletes a bank question.
//!
//! Per question the analysis reports the difficulty index
//! `p` (share of presented attempts answering correctly),
//! the upper/lower-27% discrimination index `D` (Kelley:
//! correct share of the top 27% of attempts by total score
//! minus the bottom 27%), the point-biserial correlation
//! between answering correctly and the total score, and
//! how often every option was picked. Quality flags and
//! the keep/revise/retire-candidate recommendation need a
//! minimum sample (`MIN_SAMPLE_FOR_FLAGS` presentations);
//! below it the recommendation is `insufficient_data` and
//! no flag is raised, so a handful of attempts never
//! condemns a question.
//!
//! Scope mirrors the other exam slices: the caller's
//! `center_id` scopes every row and platform accounts are
//! refused. `ACADEMIC_MANAGER` and `EXAMINER` read the
//! whole center; a `TEACHER` is narrowed to attempts of
//! classes they teach, and a quiz/class outside that scope
//! answers the same not-found as a missing one.
//! `SUPER_ADMIN` and `PLATFORM_ADMIN` receive no
//! `item-analysis:read` (issue roles).

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::exams::handler::{
    grade_answer, require_exams, AttemptAnswer, SnapshotQuestion, DIFFICULTIES,
};
use crate::modules::teacher::handler::has_role;

/// Issue roles for item analysis (feature 103).
const ANALYSIS_ROLES: [&str; 3] = ["ACADEMIC_MANAGER", "TEACHER", "EXAMINER"];
/// Roles that read every class of the center; a plain
/// `TEACHER` is narrowed to classes they teach.
const WHOLE_CENTER_ROLES: [&str; 2] = ["ACADEMIC_MANAGER", "EXAMINER"];
/// Presentations needed before quality flags/recommendations
/// are raised; below it a question is `insufficient_data`.
const MIN_SAMPLE_FOR_FLAGS: i64 = 20;
/// Safety cap on attempts loaded per analysis call (most
/// recent first). `truncated` in the answer says when the
/// cap cut older attempts, instead of silently sampling.
const MAX_ATTEMPTS_ANALYZED: i64 = 20_000;
/// Worst questions embedded in the overview answer.
const OVERVIEW_WORST_LIMIT: usize = 10;

const RECOMMENDATIONS: [&str; 4] = ["keep", "revise", "retire_candidate", "insufficient_data"];
const QUALITY_FLAGS: [&str; 8] = [
    "too_easy",
    "too_hard",
    "negative_discrimination",
    "low_discrimination",
    "dead_distractor",
    "distractor_outperforms_key",
    "high_unanswered",
    "difficulty_mismatch",
];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// How often one option was picked. `selectionRate` is the
/// share of presentations that selected it (multiple-choice
/// rates can sum past 1); `isCorrect` marks the key.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ItemOptionStat {
    pub option_id: String,
    pub label: String,
    pub is_correct: bool,
    pub selected_count: i64,
    pub selection_rate: f64,
}

/// Statistics of one bank question over the analyzed
/// attempts. Indices are rounded to 4 decimals and null
/// when undefined (never presented, or no score variance
/// for the correlation).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ItemQuestionStat {
    pub question_id: String,
    pub subject_id: String,
    pub subject_name: String,
    pub content: String,
    pub topic: Option<String>,
    /// Difficulty declared in the bank: `EASY`, `MEDIUM`
    /// or `HARD` (from the paper snapshot).
    pub declared_difficulty: String,
    /// `SINGLE_CHOICE`, `MULTIPLE_CHOICE`, `TRUE_FALSE` or
    /// `SHORT_ANSWER`.
    pub question_type: String,
    /// Current bank status (`active`/`archived`); null when
    /// the bank row no longer exists.
    pub bank_status: Option<String>,
    /// Distinct quizzes/classes the question appeared in.
    pub quiz_count: i64,
    pub class_count: i64,
    /// Submitted attempts whose paper contained the question.
    pub presented_count: i64,
    pub answered_count: i64,
    pub unanswered_count: i64,
    pub unanswered_rate: f64,
    pub correct_count: i64,
    /// Actual difficulty `p`: correct share of presentations
    /// (1 = everyone correct, 0 = nobody).
    pub difficulty_index: Option<f64>,
    /// Upper/lower-27% discrimination `D` (-1..1); negative
    /// means weaker students answer it better than stronger
    /// ones.
    pub discrimination_index: Option<f64>,
    /// Point-biserial correlation (-1..1) between answering
    /// correctly and the attempt total score.
    pub point_biserial: Option<f64>,
    pub options: Vec<ItemOptionStat>,
    /// Quality flags (empty below the minimum sample):
    /// `too_easy`, `too_hard`, `negative_discrimination`,
    /// `low_discrimination`, `dead_distractor`,
    /// `distractor_outperforms_key`, `high_unanswered`,
    /// `difficulty_mismatch`.
    pub quality_flags: Vec<String>,
    /// `keep`, `revise`, `retire_candidate` or
    /// `insufficient_data`. Advisory only; the bank is
    /// never changed automatically.
    pub recommendation: String,
}

/// Score distribution of a set of submitted attempts, in
/// percent of the paper maximum. Null fields when there
/// are no attempts.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ScoreSummary {
    pub attempt_count: i64,
    pub student_count: i64,
    pub mean_score_percent: Option<f64>,
    pub median_score_percent: Option<f64>,
    pub std_dev_score_percent: Option<f64>,
    pub min_score_percent: Option<f64>,
    pub max_score_percent: Option<f64>,
}

/// Item analysis of one quiz (exam): score distribution
/// plus every question that appeared, worst first.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct QuizItemAnalysis {
    pub quiz_id: String,
    pub title: String,
    /// `quick`, `midterm` or `final_module`.
    pub quiz_kind: String,
    /// `draft`, `published` or `closed`.
    pub status: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub subject_id: String,
    pub subject_name: String,
    pub summary: ScoreSummary,
    pub questions: Vec<ItemQuestionStat>,
    /// Attempts actually analyzed (submitted only).
    pub attempts_analyzed: i64,
    /// True when the safety cap cut older attempts.
    pub truncated: bool,
}

/// One quiz row inside the per-class analysis.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct QuizAnalysisSummary {
    pub quiz_id: String,
    pub title: String,
    pub quiz_kind: String,
    pub status: String,
    pub summary: ScoreSummary,
    pub question_count: i64,
    /// Questions flagged revise/retire-candidate.
    pub flagged_question_count: i64,
}

/// Item analysis of one class: overall score distribution,
/// one row per quiz with submitted attempts, and the
/// class's worst questions.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClassItemAnalysis {
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub summary: ScoreSummary,
    pub quizzes: Vec<QuizAnalysisSummary>,
    pub worst_questions: Vec<ItemQuestionStat>,
    pub attempts_analyzed: i64,
    pub truncated: bool,
}

/// A named counter (recommendation or quality flag).
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CountByKey {
    pub key: String,
    pub count: i64,
}

/// Declared-difficulty band: how questions declared
/// EASY/MEDIUM/HARD actually performed.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DeclaredDifficultyStat {
    pub declared_difficulty: String,
    pub question_count: i64,
    pub presented_count: i64,
    /// Mean actual difficulty `p` over presentations.
    pub mean_difficulty_index: Option<f64>,
}

/// Center (or subject/class-filtered) overview: score
/// distribution, recommendation/flag counters, declared
/// difficulty bands and the worst questions.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ItemAnalysisOverview {
    pub summary: ScoreSummary,
    pub quiz_count: i64,
    pub class_count: i64,
    pub question_count: i64,
    pub flagged_question_count: i64,
    pub recommendation_counts: Vec<CountByKey>,
    pub flag_counts: Vec<CountByKey>,
    pub difficulty_bands: Vec<DeclaredDifficultyStat>,
    pub worst_questions: Vec<ItemQuestionStat>,
    pub attempts_analyzed: i64,
    pub truncated: bool,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct ItemQuestionsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub subject_id: Option<String>,
    /// Declared difficulty: `EASY`, `MEDIUM` or `HARD`.
    pub difficulty: Option<String>,
    /// `keep`, `revise`, `retire_candidate` or
    /// `insufficient_data`.
    pub recommendation: Option<String>,
    /// One quality flag code (see `ItemQuestionStat`).
    pub flag: Option<String>,
    /// Only questions presented at least this many times.
    pub min_presented: Option<i64>,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct ItemOverviewQuery {
    pub subject_id: Option<String>,
    pub class_id: Option<String>,
}

// ---------------------------------------------------------------------
// Statistics (pure logic)
// ---------------------------------------------------------------------

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// Count conversions without silent `as` casts (clippy
/// pedantic): counts here are bounded by the attempt cap,
/// so the saturating fallbacks never trigger in practice.
fn count_i64(count: usize) -> i64 {
    i64::try_from(count).unwrap_or(i64::MAX)
}

fn count_f64(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

fn value_f64(value: i64) -> f64 {
    f64::from(i32::try_from(value).unwrap_or(if value < 0 { i32::MIN } else { i32::MAX }))
}

fn value_usize(value: i64) -> usize {
    usize::try_from(value).unwrap_or(0)
}

/// Mean, median, population standard deviation and range of
/// attempt score percents.
fn score_summary(attempts: &[&AnalyzedAttempt]) -> ScoreSummary {
    let students: HashSet<&str> = attempts
        .iter()
        .map(|attempt| attempt.student_id.as_str())
        .collect();
    if attempts.is_empty() {
        return ScoreSummary {
            attempt_count: 0,
            student_count: 0,
            mean_score_percent: None,
            median_score_percent: None,
            std_dev_score_percent: None,
            min_score_percent: None,
            max_score_percent: None,
        };
    }
    let mut percents: Vec<f64> = attempts
        .iter()
        .map(|attempt| attempt.score_percent)
        .collect();
    percents.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let count = count_f64(percents.len());
    let mean = percents.iter().sum::<f64>() / count;
    let median = if percents.len() % 2 == 1 {
        percents[percents.len() / 2]
    } else {
        f64::midpoint(
            percents[percents.len() / 2 - 1],
            percents[percents.len() / 2],
        )
    };
    let variance = percents
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / count;
    ScoreSummary {
        attempt_count: count_i64(attempts.len()),
        student_count: count_i64(students.len()),
        mean_score_percent: Some(round2(mean)),
        median_score_percent: Some(round2(median)),
        std_dev_score_percent: Some(round2(variance.sqrt())),
        min_score_percent: Some(round2(percents[0])),
        max_score_percent: Some(round2(percents[percents.len() - 1])),
    }
}

/// Upper/lower-27% discrimination `D` over
/// `(total score percent, answered correctly)` records.
/// Null when the two groups cannot both be formed.
fn discrimination_index(records: &[(f64, bool)]) -> Option<f64> {
    let group = (records.len() * 27 / 100).max(1);
    if records.len() < 2 || group * 2 > records.len() {
        return None;
    }
    let mut sorted: Vec<&(f64, bool)> = records.iter().collect();
    sorted.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let correct_share = |slice: &[&(f64, bool)]| {
        count_f64(slice.iter().filter(|record| record.1).count()) / count_f64(slice.len())
    };
    let upper = correct_share(&sorted[..group]);
    let lower = correct_share(&sorted[sorted.len() - group..]);
    Some(round4(upper - lower))
}

/// Point-biserial correlation between the correct/incorrect
/// outcome and the total score. Null when everyone or
/// nobody answered correctly, or all totals are equal.
fn point_biserial(records: &[(f64, bool)]) -> Option<f64> {
    let correct: Vec<f64> = records
        .iter()
        .filter(|record| record.1)
        .map(|record| record.0)
        .collect();
    let wrong: Vec<f64> = records
        .iter()
        .filter(|record| !record.1)
        .map(|record| record.0)
        .collect();
    if correct.is_empty() || wrong.is_empty() {
        return None;
    }
    let count = count_f64(records.len());
    let mean = records.iter().map(|record| record.0).sum::<f64>() / count;
    let variance = records
        .iter()
        .map(|record| (record.0 - mean).powi(2))
        .sum::<f64>()
        / count;
    let std_dev = variance.sqrt();
    if std_dev <= f64::EPSILON {
        return None;
    }
    let mean_correct = correct.iter().sum::<f64>() / count_f64(correct.len());
    let mean_wrong = wrong.iter().sum::<f64>() / count_f64(wrong.len());
    let p = count_f64(correct.len()) / count;
    Some(round4(
        (mean_correct - mean_wrong) / std_dev * (p * (1.0 - p)).sqrt(),
    ))
}

/// Quality flags and the advisory recommendation for one
/// question. Thresholds are the conventional item-analysis
/// bands: `p` above 0.90 is too easy to measure anything,
/// below 0.20 too hard (or mis-keyed); discrimination below
/// 0.10 barely separates strong from weak students and a
/// negative value separates them the wrong way; a
/// distractor picked by under 5% does no work; over 30%
/// unanswered usually means unclear wording or no time.
#[expect(
    clippy::too_many_arguments,
    reason = "one cohesive item-statistics input set"
)]
fn assess_question(
    declared_difficulty: &str,
    question_type: &str,
    presented: i64,
    difficulty_index: Option<f64>,
    discrimination: Option<f64>,
    point_biserial_value: Option<f64>,
    unanswered_rate: f64,
    options: &[ItemOptionStat],
) -> (Vec<String>, &'static str) {
    if presented < MIN_SAMPLE_FOR_FLAGS {
        return (Vec::new(), "insufficient_data");
    }
    let p = difficulty_index.unwrap_or(0.0);
    let mut flags: Vec<String> = Vec::new();
    if p > 0.90 {
        flags.push("too_easy".to_string());
    }
    if p < 0.20 {
        flags.push("too_hard".to_string());
    }
    let negative = discrimination.is_some_and(|value| value < 0.0)
        || point_biserial_value.is_some_and(|value| value < 0.0);
    let low = !negative
        && (discrimination.is_some_and(|value| value < 0.10)
            || point_biserial_value.is_some_and(|value| value < 0.10));
    if negative {
        flags.push("negative_discrimination".to_string());
    } else if low {
        flags.push("low_discrimination".to_string());
    }
    if options
        .iter()
        .any(|option| !option.is_correct && option.selection_rate < 0.05)
    {
        flags.push("dead_distractor".to_string());
    }
    // A wrong option out-polling the key on a single-answer
    // question usually means a wrong key or a trick wording.
    if question_type == "SINGLE_CHOICE" || question_type == "TRUE_FALSE" {
        let key_selected = options
            .iter()
            .filter(|option| option.is_correct)
            .map(|option| option.selected_count)
            .max()
            .unwrap_or(0);
        if options
            .iter()
            .any(|option| !option.is_correct && option.selected_count > key_selected)
        {
            flags.push("distractor_outperforms_key".to_string());
        }
    }
    if unanswered_rate > 0.30 {
        flags.push("high_unanswered".to_string());
    }
    let mismatch = match declared_difficulty {
        "EASY" => p < 0.40,
        "HARD" => p > 0.80,
        _ => p < 0.25 || p > 0.90,
    };
    if mismatch {
        flags.push("difficulty_mismatch".to_string());
    }
    let recommendation = if negative {
        "retire_candidate"
    } else if flags.is_empty() {
        "keep"
    } else {
        "revise"
    };
    (flags, recommendation)
}

/// Worst-first ordering: retire candidates, then revise,
/// then insufficient data, then keep; inside a band the
/// weakest discrimination (then hardest) first.
fn question_severity(stat: &ItemQuestionStat) -> (i64, f64, f64) {
    let band = match stat.recommendation.as_str() {
        "retire_candidate" => 0,
        "revise" => 1,
        "insufficient_data" => 2,
        _ => 3,
    };
    (
        band,
        stat.discrimination_index.unwrap_or(2.0),
        stat.difficulty_index.unwrap_or(2.0),
    )
}

fn sort_questions_worst_first(questions: &mut [ItemQuestionStat]) {
    questions.sort_by(|a, b| {
        question_severity(a)
            .partial_cmp(&question_severity(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

// ---------------------------------------------------------------------
// Loading and aggregation
// ---------------------------------------------------------------------

/// One submitted attempt with its paper snapshot and
/// answers, plus the quiz/class/subject labels the reports
/// group by.
struct AnalyzedAttempt {
    quiz_id: String,
    quiz_title: String,
    quiz_kind: String,
    quiz_status: String,
    class_id: String,
    subject_id: String,
    subject_name: String,
    student_id: String,
    score_percent: f64,
    paper: Vec<SnapshotQuestion>,
    answers: Vec<AttemptAnswer>,
}

/// Filters shared by the analysis endpoints. `teacher_id`
/// narrows to classes that teacher teaches (plain TEACHER
/// scope); the id filters are pre-validated UUIDs or None.
#[derive(Default)]
struct AnalysisScope {
    teacher: Option<String>,
    quiz: Option<String>,
    class_id: Option<String>,
    subject: Option<String>,
}

fn quiz_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "QUIZ_NOT_FOUND", "Quiz not found.")
}

fn class_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "CLASS_NOT_FOUND", "Class not found.")
}

/// Validates an optional UUID filter; a malformed value is
/// a validation error, never a silent empty result.
fn valid_uuid_filter(raw: Option<&str>, field: &'static str) -> Result<Option<String>, ApiError> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) if uuid::Uuid::parse_str(value).is_ok() => Ok(Some(value.to_string())),
        Some(_) => Err(ApiError::validation(field)),
    }
}

/// Loads submitted attempts in scope, most recent first,
/// capped at `MAX_ATTEMPTS_ANALYZED` (the extra row only
/// sets `truncated`). Snapshot/answer JSON that fails to
/// parse is skipped row-wise instead of failing the whole
/// report; such rows cannot exist through the submit path.
async fn load_attempts(
    state: &AppState,
    center_id: &str,
    scope: &AnalysisScope,
) -> Result<(Vec<AnalyzedAttempt>, bool), ApiError> {
    let rows = sqlx::query(
        "SELECT a.quiz_id::text AS quiz_id, q.title AS quiz_title, \
                q.quiz_kind, q.status AS quiz_status, \
                a.class_id::text AS class_id, c.code AS class_code, \
                c.name AS class_name, \
                q.subject_id::text AS subject_id, s.name AS subject_name, \
                a.student_id::text AS student_id, \
                a.score::float8 AS score, a.max_score::float8 AS max_score, \
                a.paper::text AS paper, a.answers::text AS answers \
         FROM quiz_attempts a \
         JOIN quizzes q ON q.id = a.quiz_id AND q.center_id = a.center_id \
         JOIN classes c ON c.id = a.class_id AND c.center_id = a.center_id \
         JOIN subjects s ON s.id = q.subject_id AND s.center_id = a.center_id \
         WHERE a.center_id = $1::uuid AND a.status = 'submitted' \
           AND a.deleted_at IS NULL AND q.deleted_at IS NULL \
           AND c.deleted_at IS NULL \
           AND ($2::uuid IS NULL OR c.teacher_id = $2::uuid) \
           AND ($3::uuid IS NULL OR a.quiz_id = $3::uuid) \
           AND ($4::uuid IS NULL OR a.class_id = $4::uuid) \
           AND ($5::uuid IS NULL OR q.subject_id = $5::uuid) \
         ORDER BY a.submitted_at DESC \
         LIMIT $6",
    )
    .bind(center_id)
    .bind(&scope.teacher)
    .bind(&scope.quiz)
    .bind(&scope.class_id)
    .bind(&scope.subject)
    .bind(MAX_ATTEMPTS_ANALYZED + 1)
    .fetch_all(&state.pool)
    .await?;
    let truncated = count_i64(rows.len()) > MAX_ATTEMPTS_ANALYZED;
    let mut attempts = Vec::new();
    for row in rows.into_iter().take(value_usize(MAX_ATTEMPTS_ANALYZED)) {
        let paper_text: String = row.try_get("paper")?;
        let answers_text: Option<String> = row.try_get("answers")?;
        let paper: Vec<SnapshotQuestion> = match serde_json::from_str(&paper_text) {
            Ok(paper) => paper,
            Err(_) => continue,
        };
        let answers: Vec<AttemptAnswer> = answers_text
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default();
        let earned: Option<f64> = row.try_get("score")?;
        let maximum: f64 = row.try_get("max_score")?;
        let score_percent = if maximum > 0.0 {
            earned.unwrap_or(0.0) / maximum * 100.0
        } else {
            0.0
        };
        attempts.push(AnalyzedAttempt {
            quiz_id: row.try_get("quiz_id")?,
            quiz_title: row.try_get("quiz_title")?,
            quiz_kind: row.try_get("quiz_kind")?,
            quiz_status: row.try_get("quiz_status")?,
            class_id: row.try_get("class_id")?,
            subject_id: row.try_get("subject_id")?,
            subject_name: row.try_get("subject_name")?,
            student_id: row.try_get("student_id")?,
            score_percent,
            paper,
            answers,
        });
    }
    Ok((attempts, truncated))
}

/// Current bank status per question id, so a suggestion can
/// say whether the question is already archived. Missing
/// rows (hard-deleted bank entries) stay absent.
async fn load_bank_statuses(
    state: &AppState,
    center_id: &str,
    question_ids: &[String],
) -> Result<HashMap<String, String>, ApiError> {
    let ids: Vec<String> = question_ids
        .iter()
        .filter(|id| uuid::Uuid::parse_str(id).is_ok())
        .cloned()
        .collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = sqlx::query(
        "SELECT id::text AS id, status FROM question_bank_questions \
         WHERE center_id = $1::uuid AND id = ANY($2::uuid[]) \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(&ids)
    .fetch_all(&state.pool)
    .await?;
    let mut statuses = HashMap::new();
    for row in rows {
        statuses.insert(row.try_get::<String, _>("id")?, row.try_get("status")?);
    }
    Ok(statuses)
}

/// Running totals for one question across attempts.
struct QuestionAccumulator {
    subject_id: String,
    subject_name: String,
    content: String,
    topic: Option<String>,
    declared_difficulty: String,
    question_type: String,
    quiz_ids: HashSet<String>,
    class_ids: HashSet<String>,
    presented: i64,
    answered: i64,
    correct: i64,
    /// option id -> (label, is correct, selected count)
    options: BTreeMap<String, (String, bool, i64)>,
    /// (attempt total score percent, answered correctly)
    records: Vec<(f64, bool)>,
}

impl QuestionAccumulator {
    fn new(attempt: &AnalyzedAttempt, question: &SnapshotQuestion) -> Self {
        Self {
            subject_id: attempt.subject_id.clone(),
            subject_name: attempt.subject_name.clone(),
            content: question.content.clone(),
            topic: question.topic.clone(),
            declared_difficulty: question.difficulty.clone(),
            question_type: question.question_type.clone(),
            quiz_ids: HashSet::new(),
            class_ids: HashSet::new(),
            presented: 0,
            answered: 0,
            correct: 0,
            options: BTreeMap::new(),
            records: Vec::new(),
        }
    }

    fn finish(self, question_id: String, bank_status: Option<String>) -> ItemQuestionStat {
        let presented = self.presented;
        let unanswered = presented - self.answered;
        let unanswered_rate = if presented > 0 {
            round4(value_f64(unanswered) / value_f64(presented))
        } else {
            0.0
        };
        let difficulty_index = if presented > 0 {
            Some(round4(value_f64(self.correct) / value_f64(presented)))
        } else {
            None
        };
        let discrimination = discrimination_index(&self.records);
        let correlation = point_biserial(&self.records);
        let options: Vec<ItemOptionStat> = self
            .options
            .into_iter()
            .map(
                |(option_id, (label, is_correct, selected_count))| ItemOptionStat {
                    option_id,
                    label,
                    is_correct,
                    selected_count,
                    selection_rate: if presented > 0 {
                        round4(value_f64(selected_count) / value_f64(presented))
                    } else {
                        0.0
                    },
                },
            )
            .collect();
        let (quality_flags, recommendation) = assess_question(
            &self.declared_difficulty,
            &self.question_type,
            presented,
            difficulty_index,
            discrimination,
            correlation,
            unanswered_rate,
            &options,
        );
        ItemQuestionStat {
            question_id,
            subject_id: self.subject_id,
            subject_name: self.subject_name,
            content: self.content,
            topic: self.topic,
            declared_difficulty: self.declared_difficulty,
            question_type: self.question_type,
            bank_status,
            quiz_count: count_i64(self.quiz_ids.len()),
            class_count: count_i64(self.class_ids.len()),
            presented_count: presented,
            answered_count: self.answered,
            unanswered_count: unanswered,
            unanswered_rate,
            correct_count: self.correct,
            difficulty_index,
            discrimination_index: discrimination,
            point_biserial: correlation,
            options,
            quality_flags,
            recommendation: recommendation.to_string(),
        }
    }
}

/// Aggregates every question over the attempts, worst
/// first. Grading reuses the submission rule on the paper
/// snapshot, so correct counts match the stored scores.
fn aggregate_questions(
    attempts: &[&AnalyzedAttempt],
    bank_statuses: &HashMap<String, String>,
) -> Vec<ItemQuestionStat> {
    let mut accumulators: HashMap<String, QuestionAccumulator> = HashMap::new();
    for attempt in attempts {
        let answers: HashMap<&str, &AttemptAnswer> = attempt
            .answers
            .iter()
            .map(|answer| (answer.question_id.as_str(), answer))
            .collect();
        for question in &attempt.paper {
            let accumulator = accumulators
                .entry(question.question_id.clone())
                .or_insert_with(|| QuestionAccumulator::new(attempt, question));
            accumulator.quiz_ids.insert(attempt.quiz_id.clone());
            accumulator.class_ids.insert(attempt.class_id.clone());
            accumulator.presented += 1;
            let answer = answers.get(question.question_id.as_str()).copied();
            let answered = answer.is_some_and(|answer| {
                !answer.selected_option_ids.is_empty()
                    || answer
                        .answer_text
                        .as_deref()
                        .is_some_and(|text| !text.trim().is_empty())
            });
            if answered {
                accumulator.answered += 1;
            }
            let correct = grade_answer(question, answer);
            if correct {
                accumulator.correct += 1;
            }
            accumulator.records.push((attempt.score_percent, correct));
            for option in &question.options {
                let entry = accumulator
                    .options
                    .entry(option.id.clone())
                    .or_insert_with(|| (option.label.clone(), false, 0));
                entry.1 = entry.1 || question.correct_option_ids.contains(&option.id);
            }
            if let Some(answer) = answer {
                let mut selected: Vec<&str> = answer
                    .selected_option_ids
                    .iter()
                    .map(|id| id.trim())
                    .filter(|id| !id.is_empty())
                    .collect();
                selected.sort_unstable();
                selected.dedup();
                for option_id in selected {
                    if let Some(entry) = accumulator.options.get_mut(option_id) {
                        entry.2 += 1;
                    }
                }
            }
        }
    }
    let mut questions: Vec<ItemQuestionStat> = accumulators
        .into_iter()
        .map(|(question_id, accumulator)| {
            let bank_status = bank_statuses.get(&question_id).cloned();
            accumulator.finish(question_id, bank_status)
        })
        .collect();
    sort_questions_worst_first(&mut questions);
    questions
}

/// Aggregates questions and attaches current bank statuses.
async fn analyzed_questions(
    state: &AppState,
    center_id: &str,
    attempts: &[AnalyzedAttempt],
) -> Result<Vec<ItemQuestionStat>, ApiError> {
    let mut ids: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for attempt in attempts {
        for question in &attempt.paper {
            if seen.insert(question.question_id.clone()) {
                ids.push(question.question_id.clone());
            }
        }
    }
    let bank_statuses = load_bank_statuses(state, center_id, &ids).await?;
    Ok(aggregate_questions(
        &attempts.iter().collect::<Vec<_>>(),
        &bank_statuses,
    ))
}

/// Teacher narrowing: plain TEACHER callers only see
/// classes they teach; manager/examiner see the center.
fn teacher_scope(caller_id: &str, roles: &[String]) -> Option<String> {
    if has_role(roles, &WHOLE_CENTER_ROLES) {
        None
    } else {
        Some(caller_id.to_string())
    }
}

fn flagged_count(questions: &[ItemQuestionStat]) -> i64 {
    count_i64(
        questions
            .iter()
            .filter(|question| {
                question.recommendation == "revise" || question.recommendation == "retire_candidate"
            })
            .count(),
    )
}

// ---------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------

#[utoipa::path(
    get,
    path = "/api/v1/item-analysis/overview",
    tag = "item-analysis",
    description = "Post-exam item analysis overview (feature 103): score distribution of submitted attempts, recommendation and quality-flag counters, declared-difficulty bands (EASY/MEDIUM/HARD versus actual difficulty) and the 10 worst questions. Optional subjectId/classId filters. Computed on read from paper snapshots; suggestions are advisory and never change the question bank. ACADEMIC_MANAGER/EXAMINER read the whole center, TEACHER only classes they teach. Requires permission item-analysis:read.",
    params(ItemOverviewQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Item analysis overview", body = Envelope<ItemAnalysisOverview>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_item_analysis_overview(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ItemOverviewQuery>,
) -> Result<Json<Envelope<ItemAnalysisOverview>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "item-analysis:read", &ANALYSIS_ROLES).await?;
    let scope = AnalysisScope {
        teacher: teacher_scope(caller.user_id(), &roles),
        quiz: None,
        class_id: valid_uuid_filter(query.class_id.as_deref(), "classId must be a UUID.")?,
        subject: valid_uuid_filter(query.subject_id.as_deref(), "subjectId must be a UUID.")?,
    };
    let (attempts, truncated) = load_attempts(&state, &center_id, &scope).await?;
    let questions = analyzed_questions(&state, &center_id, &attempts).await?;

    let quiz_ids: HashSet<&str> = attempts
        .iter()
        .map(|attempt| attempt.quiz_id.as_str())
        .collect();
    let class_ids: HashSet<&str> = attempts
        .iter()
        .map(|attempt| attempt.class_id.as_str())
        .collect();
    let recommendation_counts = RECOMMENDATIONS
        .iter()
        .map(|key| CountByKey {
            key: key.to_string(),
            count: count_i64(
                questions
                    .iter()
                    .filter(|question| question.recommendation == *key)
                    .count(),
            ),
        })
        .collect();
    let mut flag_counts: Vec<CountByKey> = QUALITY_FLAGS
        .iter()
        .map(|key| CountByKey {
            key: key.to_string(),
            count: count_i64(
                questions
                    .iter()
                    .filter(|question| question.quality_flags.iter().any(|flag| flag == key))
                    .count(),
            ),
        })
        .collect();
    flag_counts.retain(|entry| entry.count > 0);
    let difficulty_bands = DIFFICULTIES
        .iter()
        .map(|difficulty| {
            let band: Vec<&ItemQuestionStat> = questions
                .iter()
                .filter(|question| question.declared_difficulty == *difficulty)
                .collect();
            let presented: i64 = band.iter().map(|question| question.presented_count).sum();
            let correct: i64 = band.iter().map(|question| question.correct_count).sum();
            DeclaredDifficultyStat {
                declared_difficulty: difficulty.to_string(),
                question_count: count_i64(band.len()),
                presented_count: presented,
                mean_difficulty_index: if presented > 0 {
                    Some(round4(value_f64(correct) / value_f64(presented)))
                } else {
                    None
                },
            }
        })
        .collect();
    Ok(Envelope::ok(ItemAnalysisOverview {
        summary: score_summary(&attempts.iter().collect::<Vec<_>>()),
        quiz_count: count_i64(quiz_ids.len()),
        class_count: count_i64(class_ids.len()),
        question_count: count_i64(questions.len()),
        flagged_question_count: flagged_count(&questions),
        recommendation_counts,
        flag_counts,
        difficulty_bands,
        worst_questions: questions
            .iter()
            .filter(|question| question.recommendation != "keep")
            .take(OVERVIEW_WORST_LIMIT)
            .cloned()
            .collect(),
        attempts_analyzed: count_i64(attempts.len()),
        truncated,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/item-analysis/questions",
    tag = "item-analysis",
    description = "Per-question item statistics across submitted attempts, worst first (retire candidates, then revise, then insufficient data, then keep): actual difficulty p, upper/lower-27% discrimination D, point-biserial correlation, per-option selection rates, quality flags and the advisory keep/revise/retire-candidate recommendation (minimum 20 presentations before flags). Filters subjectId, difficulty (declared), recommendation, flag and minPresented; paginated page/perPage (default 20, max 100). ACADEMIC_MANAGER/EXAMINER read the whole center, TEACHER only classes they teach. Requires permission item-analysis:read.",
    params(ItemQuestionsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of question statistics, worst first", body = Envelope<Vec<ItemQuestionStat>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_item_analysis_questions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ItemQuestionsQuery>,
) -> Result<Json<Envelope<Vec<ItemQuestionStat>>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "item-analysis:read", &ANALYSIS_ROLES).await?;
    let difficulty = match query.difficulty.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) if DIFFICULTIES.contains(&value) => Some(value.to_string()),
        Some(_) => {
            return Err(ApiError::validation(
                "difficulty must be EASY, MEDIUM or HARD.",
            ))
        }
    };
    let recommendation = match query.recommendation.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) if RECOMMENDATIONS.contains(&value) => Some(value.to_string()),
        Some(_) => {
            return Err(ApiError::validation(
                "recommendation must be keep, revise, retire_candidate or insufficient_data.",
            ))
        }
    };
    let flag = match query.flag.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) if QUALITY_FLAGS.contains(&value) => Some(value.to_string()),
        Some(_) => return Err(ApiError::validation("flag is not a known quality flag.")),
    };
    let min_presented = query.min_presented.unwrap_or(0);
    if !(0..=1_000_000).contains(&min_presented) {
        return Err(ApiError::validation(
            "minPresented must be between 0 and 1000000.",
        ));
    }
    let scope = AnalysisScope {
        teacher: teacher_scope(caller.user_id(), &roles),
        quiz: None,
        class_id: None,
        subject: valid_uuid_filter(query.subject_id.as_deref(), "subjectId must be a UUID.")?,
    };
    let (attempts, _truncated) = load_attempts(&state, &center_id, &scope).await?;
    let questions = analyzed_questions(&state, &center_id, &attempts).await?;
    let filtered: Vec<ItemQuestionStat> = questions
        .into_iter()
        .filter(|question| {
            difficulty
                .as_deref()
                .is_none_or(|value| question.declared_difficulty == value)
                && recommendation
                    .as_deref()
                    .is_none_or(|value| question.recommendation == value)
                && flag
                    .as_deref()
                    .is_none_or(|value| question.quality_flags.iter().any(|entry| entry == value))
                && question.presented_count >= min_presented
        })
        .collect();
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total = count_i64(filtered.len());
    let start = value_usize((page - 1) * per_page);
    let page_items: Vec<ItemQuestionStat> = filtered
        .into_iter()
        .skip(start)
        .take(value_usize(per_page))
        .collect();
    Ok(Envelope::paged(
        page_items,
        page_meta(page, per_page, total),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/item-analysis/quizzes/{quizId}",
    tag = "item-analysis",
    description = "Item analysis of one quiz (exam): score distribution of its submitted attempts and every question that appeared, worst first, with actual difficulty, discrimination, per-option selection rates, quality flags and advisory recommendations. A quiz outside the caller's scope (another center, or another teacher's class for TEACHER) answers QUIZ_NOT_FOUND. Requires permission item-analysis:read.",
    params(("quizId" = String, Path, description = "Quiz id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Quiz item analysis", body = Envelope<QuizItemAnalysis>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_quiz_item_analysis(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(quiz_id): Path<String>,
) -> Result<Json<Envelope<QuizItemAnalysis>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "item-analysis:read", &ANALYSIS_ROLES).await?;
    if uuid::Uuid::parse_str(&quiz_id).is_err() {
        return Err(quiz_not_found());
    }
    let teacher_id = teacher_scope(caller.user_id(), &roles);
    // The quiz must exist in scope even when it has no
    // submitted attempts yet (empty analysis, not 404).
    let meta = sqlx::query(
        "SELECT q.title, q.quiz_kind, q.status, \
                q.class_id::text AS class_id, c.code AS class_code, \
                c.name AS class_name, \
                q.subject_id::text AS subject_id, s.name AS subject_name \
         FROM quizzes q \
         JOIN classes c ON c.id = q.class_id AND c.center_id = q.center_id \
         JOIN subjects s ON s.id = q.subject_id AND s.center_id = q.center_id \
         WHERE q.id = $1::uuid AND q.center_id = $2::uuid \
           AND q.deleted_at IS NULL AND c.deleted_at IS NULL \
           AND ($3::uuid IS NULL OR c.teacher_id = $3::uuid)",
    )
    .bind(&quiz_id)
    .bind(&center_id)
    .bind(&teacher_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(meta) = meta else {
        return Err(quiz_not_found());
    };
    let scope = AnalysisScope {
        teacher: teacher_id,
        quiz: Some(quiz_id.clone()),
        class_id: None,
        subject: None,
    };
    let (attempts, truncated) = load_attempts(&state, &center_id, &scope).await?;
    let questions = analyzed_questions(&state, &center_id, &attempts).await?;
    Ok(Envelope::ok(QuizItemAnalysis {
        quiz_id,
        title: meta.try_get("title")?,
        quiz_kind: meta.try_get("quiz_kind")?,
        status: meta.try_get("status")?,
        class_id: meta.try_get("class_id")?,
        class_code: meta.try_get("class_code")?,
        class_name: meta.try_get("class_name")?,
        subject_id: meta.try_get("subject_id")?,
        subject_name: meta.try_get("subject_name")?,
        summary: score_summary(&attempts.iter().collect::<Vec<_>>()),
        questions,
        attempts_analyzed: count_i64(attempts.len()),
        truncated,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/item-analysis/classes/{classId}",
    tag = "item-analysis",
    description = "Item analysis of one class: overall score distribution of submitted attempts, one summary row per quiz with submitted attempts (including flagged-question counts) and the class's worst questions. A class outside the caller's scope (another center, or another teacher's class for TEACHER) answers CLASS_NOT_FOUND. Requires permission item-analysis:read.",
    params(("classId" = String, Path, description = "Class id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Class item analysis", body = Envelope<ClassItemAnalysis>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_class_item_analysis(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(class_id): Path<String>,
) -> Result<Json<Envelope<ClassItemAnalysis>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "item-analysis:read", &ANALYSIS_ROLES).await?;
    if uuid::Uuid::parse_str(&class_id).is_err() {
        return Err(class_not_found());
    }
    let teacher_id = teacher_scope(caller.user_id(), &roles);
    let meta = sqlx::query(
        "SELECT code, name FROM classes \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
           AND ($3::uuid IS NULL OR teacher_id = $3::uuid)",
    )
    .bind(&class_id)
    .bind(&center_id)
    .bind(&teacher_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(meta) = meta else {
        return Err(class_not_found());
    };
    let scope = AnalysisScope {
        teacher: teacher_id,
        quiz: None,
        class_id: Some(class_id.clone()),
        subject: None,
    };
    let (attempts, truncated) = load_attempts(&state, &center_id, &scope).await?;
    let questions = analyzed_questions(&state, &center_id, &attempts).await?;

    // Per-quiz rows from the same attempt set; flagged
    // counts come from each quiz's own question aggregate.
    let mut quiz_order: Vec<String> = Vec::new();
    let mut by_quiz: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, attempt) in attempts.iter().enumerate() {
        if !by_quiz.contains_key(&attempt.quiz_id) {
            quiz_order.push(attempt.quiz_id.clone());
        }
        by_quiz
            .entry(attempt.quiz_id.clone())
            .or_default()
            .push(index);
    }
    let mut quizzes = Vec::new();
    for quiz_id in quiz_order {
        let indexes = &by_quiz[&quiz_id];
        let quiz_attempts: Vec<&AnalyzedAttempt> =
            indexes.iter().map(|index| &attempts[*index]).collect();
        let summary = score_summary(&quiz_attempts);
        let quiz_questions = aggregate_questions(&quiz_attempts, &HashMap::new());
        let first = quiz_attempts[0];
        quizzes.push(QuizAnalysisSummary {
            quiz_id,
            title: first.quiz_title.clone(),
            quiz_kind: first.quiz_kind.clone(),
            status: first.quiz_status.clone(),
            summary,
            question_count: count_i64(quiz_questions.len()),
            flagged_question_count: flagged_count(&quiz_questions),
        });
    }
    Ok(Envelope::ok(ClassItemAnalysis {
        class_id,
        class_code: meta.try_get("code")?,
        class_name: meta.try_get("name")?,
        summary: score_summary(&attempts.iter().collect::<Vec<_>>()),
        quizzes,
        worst_questions: questions
            .into_iter()
            .filter(|question| question.recommendation != "keep")
            .take(OVERVIEW_WORST_LIMIT)
            .collect(),
        attempts_analyzed: count_i64(attempts.len()),
        truncated,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::exams::handler::QuestionOption;

    #[expect(clippy::fn_params_excessive_bools, reason = "test fixture builder")]
    fn option(id: &str, is_correct: bool, selected: i64, presented: i64) -> ItemOptionStat {
        ItemOptionStat {
            option_id: id.to_string(),
            label: id.to_string(),
            is_correct,
            selected_count: selected,
            selection_rate: value_f64(selected) / value_f64(presented),
        }
    }

    fn attempt(student: &str, score_percent: f64) -> AnalyzedAttempt {
        AnalyzedAttempt {
            quiz_id: "quiz-1".to_string(),
            quiz_title: "Quiz".to_string(),
            quiz_kind: "quick".to_string(),
            quiz_status: "published".to_string(),
            class_id: "class-1".to_string(),
            subject_id: "subject-1".to_string(),
            subject_name: "Math".to_string(),
            student_id: student.to_string(),
            score_percent,
            paper: Vec::new(),
            answers: Vec::new(),
        }
    }

    #[test]
    fn discrimination_separates_strong_from_weak() {
        // 100 attempts scoring 100..1; only the top half
        // answers correctly, so D = 1 - 0 = 1.
        let records: Vec<(f64, bool)> = (1..=100)
            .map(|score| (f64::from(score), score > 50))
            .collect();
        assert_eq!(discrimination_index(&records), Some(1.0));
        // Inverted: only the bottom half correct.
        let inverted: Vec<(f64, bool)> = (1..=100)
            .map(|score| (f64::from(score), score <= 50))
            .collect();
        assert_eq!(discrimination_index(&inverted), Some(-1.0));
        // Everyone correct: no separation.
        let all: Vec<(f64, bool)> = (1..=100).map(|score| (f64::from(score), true)).collect();
        assert_eq!(discrimination_index(&all), Some(0.0));
        assert_eq!(discrimination_index(&[(50.0, true)]), None);
        assert_eq!(discrimination_index(&[]), None);
    }

    #[test]
    fn point_biserial_sign_and_degenerate_cases() {
        let records: Vec<(f64, bool)> = (1..=100)
            .map(|score| (f64::from(score), score > 50))
            .collect();
        let value = point_biserial(&records).expect("correlation");
        assert!(value > 0.8, "expected strong positive, got {value}");
        let inverted: Vec<(f64, bool)> = (1..=100)
            .map(|score| (f64::from(score), score <= 50))
            .collect();
        assert!(point_biserial(&inverted).expect("correlation") < -0.8);
        // No variance in outcome or totals: undefined.
        let all_correct: Vec<(f64, bool)> =
            (1..=10).map(|score| (f64::from(score), true)).collect();
        assert_eq!(point_biserial(&all_correct), None);
        let flat: Vec<(f64, bool)> = (1..=10).map(|score| (50.0, score > 5)).collect();
        assert_eq!(point_biserial(&flat), None);
    }

    #[test]
    fn assessment_needs_minimum_sample() {
        let options = vec![option("a", true, 0, 5), option("b", false, 5, 5)];
        let (flags, recommendation) = assess_question(
            "MEDIUM",
            "SINGLE_CHOICE",
            5,
            Some(0.0),
            Some(-1.0),
            Some(-0.9),
            0.0,
            &options,
        );
        assert_eq!(flags.len(), 0, "{flags:?}");
        assert_eq!(recommendation, "insufficient_data");
    }

    #[test]
    fn assessment_flags_poor_questions() {
        // Nobody correct, a distractor out-polls the key,
        // negative discrimination: retire candidate.
        let options = vec![
            option("a", true, 0, 100),
            option("b", false, 80, 100),
            option("c", false, 20, 100),
            option("d", false, 0, 100),
        ];
        let (flags, recommendation) = assess_question(
            "EASY",
            "SINGLE_CHOICE",
            100,
            Some(0.0),
            Some(-0.2),
            Some(-0.3),
            0.0,
            &options,
        );
        assert_eq!(recommendation, "retire_candidate");
        for expected in [
            "too_hard",
            "negative_discrimination",
            "dead_distractor",
            "distractor_outperforms_key",
            "difficulty_mismatch",
        ] {
            assert!(flags.iter().any(|flag| flag == expected), "{flags:?}");
        }
    }

    #[test]
    fn assessment_keeps_healthy_question() {
        let options = vec![
            option("a", true, 60, 100),
            option("b", false, 20, 100),
            option("c", false, 12, 100),
            option("d", false, 8, 100),
        ];
        let (flags, recommendation) = assess_question(
            "MEDIUM",
            "SINGLE_CHOICE",
            100,
            Some(0.6),
            Some(0.45),
            Some(0.4),
            0.0,
            &options,
        );
        assert!(flags.is_empty(), "{flags:?}");
        assert_eq!(recommendation, "keep");
    }

    #[test]
    fn assessment_flags_too_easy_and_unanswered() {
        let options = vec![option("a", true, 95, 100), option("b", false, 5, 100)];
        let (flags, recommendation) = assess_question(
            "HARD",
            "TRUE_FALSE",
            100,
            Some(0.95),
            Some(0.05),
            Some(0.2),
            0.0,
            &options,
        );
        assert_eq!(recommendation, "revise");
        assert!(flags.iter().any(|flag| flag == "too_easy"));
        assert!(flags.iter().any(|flag| flag == "low_discrimination"));
        assert!(flags.iter().any(|flag| flag == "difficulty_mismatch"));

        let (flags, _) = assess_question(
            "MEDIUM",
            "SHORT_ANSWER",
            100,
            Some(0.5),
            Some(0.4),
            Some(0.4),
            0.45,
            &[],
        );
        assert_eq!(flags, vec!["high_unanswered".to_string()]);
    }

    #[test]
    fn score_summary_distribution() {
        let attempts = [
            attempt("s1", 40.0),
            attempt("s2", 60.0),
            attempt("s1", 80.0),
            attempt("s3", 100.0),
        ];
        let refs: Vec<&AnalyzedAttempt> = attempts.iter().collect();
        let summary = score_summary(&refs);
        assert_eq!(summary.attempt_count, 4);
        assert_eq!(summary.student_count, 3);
        assert_eq!(summary.mean_score_percent, Some(70.0));
        assert_eq!(summary.median_score_percent, Some(70.0));
        assert_eq!(summary.min_score_percent, Some(40.0));
        assert_eq!(summary.max_score_percent, Some(100.0));
        assert!(summary.std_dev_score_percent.expect("std dev") > 22.0);
        let empty = score_summary(&[]);
        assert_eq!(empty.attempt_count, 0);
        assert_eq!(empty.mean_score_percent, None);
    }

    #[test]
    fn aggregate_counts_options_and_correct() {
        let question = SnapshotQuestion {
            question_id: "q1".to_string(),
            difficulty: "MEDIUM".to_string(),
            question_type: "SINGLE_CHOICE".to_string(),
            topic: None,
            content: "2 + 2?".to_string(),
            options: vec![
                QuestionOption {
                    id: "a".to_string(),
                    label: "4".to_string(),
                },
                QuestionOption {
                    id: "b".to_string(),
                    label: "5".to_string(),
                },
            ],
            correct_option_ids: vec!["a".to_string()],
            accepted_answers: Vec::new(),
            explanation: None,
            points: 1.0,
        };
        let mut attempts = Vec::new();
        for index in 0..40 {
            let mut entry = attempt(&format!("s{index}"), if index < 20 { 90.0 } else { 30.0 });
            entry.paper = vec![question.clone()];
            entry.answers = vec![AttemptAnswer {
                question_id: "q1".to_string(),
                selected_option_ids: vec![if index < 30 { "a" } else { "b" }.to_string()],
                answer_text: None,
            }];
            attempts.push(entry);
        }
        // One unanswered presentation.
        let mut blank = attempt("s-blank", 10.0);
        blank.paper = vec![question];
        attempts.push(blank);
        let refs: Vec<&AnalyzedAttempt> = attempts.iter().collect();
        let questions = aggregate_questions(&refs, &HashMap::new());
        assert_eq!(questions.len(), 1);
        let stat = &questions[0];
        assert_eq!(stat.presented_count, 41);
        assert_eq!(stat.answered_count, 40);
        assert_eq!(stat.unanswered_count, 1);
        assert_eq!(stat.correct_count, 30);
        assert_eq!(stat.difficulty_index, Some(round4(30.0 / 41.0)));
        let key = stat
            .options
            .iter()
            .find(|option| option.option_id == "a")
            .expect("key option");
        assert!(key.is_correct);
        assert_eq!(key.selected_count, 30);
        assert!(stat.discrimination_index.expect("D") > 0.0);
    }

    #[test]
    fn uuid_filter_validation() {
        assert_eq!(valid_uuid_filter(None, "x").expect("none"), None);
        assert_eq!(valid_uuid_filter(Some("  "), "x").expect("blank"), None);
        assert!(valid_uuid_filter(Some("not-a-uuid"), "x").is_err());
        let id = "550e8400-e29b-41d4-a716-446655440000";
        assert_eq!(
            valid_uuid_filter(Some(id), "x").expect("uuid"),
            Some(id.to_string())
        );
    }
}
