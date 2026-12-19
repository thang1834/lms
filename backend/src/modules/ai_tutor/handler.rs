//! HTTP handlers for the AI tutor by curriculum
//! (phase 4, feature 62): a STUDENT, TEACHER or TA
//! opens a tutor session (optionally scoped to one
//! published course they may reach) and asks questions
//! against the center's own curriculum. Oversight
//! roles (`SUPER_ADMIN`, `ACADEMIC_MANAGER`,
//! `CLASS_COORDINATOR`, `TEACHER`) read every session of
//! the center and the summary; everyone else reads
//! only their own. A session or exchange outside the
//! caller's scope answers the same not-found code as
//! a missing record, never leaking existence.
//!
//! Boundary, stated plainly: NO external AI provider
//! is called and NO generative model runs in this
//! slice. The owner has not decided the AI provider,
//! its cost or what learner data may leave the
//! center, so answering is LOCAL and EXTRACTIVE only:
//! published lessons, courses and subjects inside the
//! caller's enrollment/assignment scope plus published
//! library documents inside the caller's visibility
//! are ranked by diacritic-folded keyword overlap with
//! the question, and the answer quotes the best
//! matching excerpts verbatim with up to 3 citations
//! (title/excerpt snapshots, so later source edits
//! never rewrite history). When nothing matches well
//! enough the exchange is stored as `no_answer` with
//! a fixed Vietnamese refusal -- the tutor never
//! invents an answer beyond the source material.
//! Lesson bodies and document file bytes do not exist
//! in this codebase yet (lessons carry a title,
//! documents metadata plus a description), so those
//! are the texts ranked. Backend only, no web UI.
//!
//! Assumptions pending the owner's word: the ranking
//! weights and confidence threshold, at most 3
//! citations and 200 questions per session, sessions
//! `active`/`closed` (closed may reopen; asking in a
//! closed session is refused), TEACHER oversight over
//! the whole center while a teacher's own questions
//! stay inside their assigned courses, managers
//! read-only (no asking in someone else's session),
//! PARENT/EXAMINER receive nothing, and the role
//! grants in migration 0090. Audit metadata carries
//! ids, status, confidence and citation counts only
//! -- never question, answer, excerpt or title text.

use std::collections::HashSet;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that read sessions/exchanges (narrowed to own
/// unless the caller also holds an oversight role).
const READER_ROLES: [&str; 6] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "STUDENT",
];
/// Roles that read every session of the center and the
/// summary (teacher/manager oversight).
const OVERSIGHT_ROLES: [&str; 4] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
];
/// Roles that open own sessions, ask and rate answers.
const USER_ROLES: [&str; 3] = ["TEACHER", "TA", "STUDENT"];
/// Session lifecycle states.
const SESSION_STATUSES: [&str; 2] = ["active", "closed"];
/// Exchange answer states.
const ANSWER_STATUSES: [&str; 2] = ["answered", "no_answer"];
/// Owner feedback ratings.
const FEEDBACK_RATINGS: [&str; 2] = ["helpful", "not_helpful"];
/// Citations quoted per answer at most.
const MAX_CITATIONS: usize = 3;
/// Questions per session at most (guardrail until the
/// owner sets a real quota).
const MAX_QUESTIONS_PER_SESSION: i64 = 200;
/// Meaningful question terms kept for ranking.
const MAX_QUESTION_TERMS: usize = 32;
/// Verbatim excerpt length cap, in characters.
const MAX_EXCERPT_CHARS: usize = 500;
/// Fixed refusal stored (and returned) when no source
/// matches well enough; never an invented answer.
const NO_ANSWER_TEXT: &str = "Mình chưa tìm thấy nội dung phù hợp trong giáo trình và tài liệu của trung tâm để trả lời câu hỏi này. Bạn hãy hỏi lại bằng từ khóa của bài học, hoặc hỏi giáo viên để được hỗ trợ.";

/// Folded Vietnamese/English question words that carry
/// no topic signal and never count as matched terms.
const STOPWORDS: [&str; 48] = [
    "la", "gi", "the", "nao", "sao", "tai", "vi", "co", "khong", "duoc", "cho", "cua", "va", "voi",
    "trong", "tren", "duoi", "khi", "thi", "ma", "de", "hay", "hoac", "neu", "nhu", "cac", "mot",
    "nhung", "nay", "do", "ai", "dau", "bao", "nhieu", "lam", "theo", "ve", "tu", "den", "o", "an",
    "the", "is", "are", "what", "how", "why", "when",
];

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Open one tutor session, optionally scoped to a
/// published course the caller may reach.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateAiTutorSessionRequest {
    /// Optional session title, 1-200 characters;
    /// defaults to a generic Vietnamese title.
    pub title: Option<String>,
    /// Optional published course of the caller's
    /// enrollment/assignment scope to scope answers to.
    pub course_id: Option<String>,
}

/// Rename a session and/or close or reopen it. Omitted
/// fields keep their current values.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAiTutorSessionRequest {
    /// New title, 1-200 characters.
    pub title: Option<String>,
    /// `active` or `closed`.
    pub status: Option<String>,
}

/// One tutor session with its exchange counters.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AiTutorSession {
    pub id: String,
    pub owner_user_id: String,
    pub owner_name: Option<String>,
    pub course_id: Option<String>,
    pub course_name: Option<String>,
    pub title: String,
    /// `active` or `closed`.
    pub status: String,
    pub question_count: i64,
    pub answered_count: i64,
    pub no_answer_count: i64,
    pub last_question_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListAiTutorSessionsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional `active`/`closed` filter.
    pub status: Option<String>,
    /// Optional owner filter (oversight roles only;
    /// other callers always see only their own).
    pub owner_id: Option<String>,
    /// Optional course-scope filter.
    pub course_id: Option<String>,
    /// Free-text search over session title and owner
    /// name.
    pub q: Option<String>,
}

/// Ask one curriculum question in a session.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AskAiTutorQuestionRequest {
    /// The question, 3-1000 characters, with at least
    /// one meaningful keyword.
    pub question: String,
}

/// One cited source snapshot behind an answer.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AiTutorCitation {
    /// 1-based rank inside the answer.
    pub rank: i64,
    /// `lesson`, `course`, `subject` or `document`.
    pub source_type: String,
    pub source_id: String,
    pub source_title: String,
    /// Verbatim excerpt of the source at answer time.
    pub excerpt: String,
    /// Keyword confidence of this source, 0-100.
    pub score_percent: i64,
}

/// One question and the extractive answer composed for
/// it (or the fixed no-answer refusal).
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AiTutorExchange {
    pub id: String,
    pub session_id: String,
    pub question: String,
    pub answer: String,
    /// `answered` or `no_answer`.
    pub answer_status: String,
    /// Best source keyword confidence, 0-100.
    pub confidence_percent: i64,
    /// Owner rating: `helpful`, `not_helpful` or null.
    pub feedback: Option<String>,
    pub feedback_at: Option<String>,
    /// Cited sources; empty exactly when `no_answer`.
    pub citations: Vec<AiTutorCitation>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListAiTutorExchangesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional `answered`/`no_answer` filter.
    pub answer_status: Option<String>,
}

/// Rate one answer of your own session.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AiTutorFeedbackRequest {
    /// `helpful` or `not_helpful`.
    pub rating: String,
}

/// Whole-center tutor roll-up for oversight roles.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AiTutorSummary {
    /// Today in `Asia/Ho_Chi_Minh`, `YYYY-MM-DD`; the
    /// `today*` counter covers this date.
    pub date: String,
    pub total_sessions: i64,
    pub active_sessions: i64,
    pub closed_sessions: i64,
    /// Distinct session owners.
    pub distinct_owners: i64,
    pub total_questions: i64,
    pub answered_questions: i64,
    pub no_answer_questions: i64,
    /// Answered over total questions, 0-100.
    pub answer_rate_percent: i64,
    pub helpful_count: i64,
    pub not_helpful_count: i64,
    pub today_questions: i64,
    pub generated_at: String,
}

// ---------------------------------------------------------------------
// Extractive ranking (pure, unit-tested without a database)
// ---------------------------------------------------------------------

/// Lower-cases and strips Vietnamese diacritics, the
/// identical mapping `search_fold` uses (migration
/// 0072) so "ham so" matches "Hàm số".
fn fold(input: &str) -> String {
    let mut folded = String::with_capacity(input.len());
    for ch in input.chars() {
        for lower in ch.to_lowercase() {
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

/// Folded alphanumeric tokens of a text.
fn tokens(text: &str) -> Vec<String> {
    fold(text)
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect()
}

/// Distinct topic terms of a question: folded tokens of
/// at least 2 characters (single digits kept, so
/// "lớp 9" still ranks), stopwords removed, order of
/// first appearance kept, capped for ranking cost.
fn meaningful_terms(question: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut terms = Vec::new();
    for token in tokens(question) {
        let keep = (token.chars().count() >= 2 || token.chars().all(|ch| ch.is_ascii_digit()))
            && !STOPWORDS.contains(&token.as_str());
        if keep && seen.insert(token.clone()) {
            terms.push(token);
            if terms.len() >= MAX_QUESTION_TERMS {
                break;
            }
        }
    }
    terms
}

/// One center record the answer may quote.
#[derive(Clone, Debug)]
struct CorpusSource {
    source_type: String,
    source_id: String,
    title: String,
    body: String,
}

/// One source after ranking, ready to cite.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScoredSource {
    source_type: String,
    source_id: String,
    title: String,
    excerpt: String,
    matched_terms: usize,
    score_points: usize,
    confidence_percent: i64,
}

/// Whether a match is strong enough to quote: at least
/// two topic terms covering a quarter of the question,
/// or one term covering most of a short question. The
/// same bar gates the answer and each citation, so a
/// weak source is never quoted as support.
fn is_strong_match(matched_terms: usize, confidence_percent: i64) -> bool {
    (matched_terms >= 2 && confidence_percent >= 25) || confidence_percent >= 60
}

/// Truncates to a character cap, marking the cut.
fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let cut: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// The verbatim excerpt to quote: the body sentence
/// containing the most question terms (first such
/// sentence on a tie), or the title when only the
/// title matched. Never paraphrased.
fn excerpt_for(source: &CorpusSource, terms: &[String]) -> String {
    let term_set: HashSet<&str> = terms.iter().map(String::as_str).collect();
    let mut best: Option<(usize, &str)> = None;
    for sentence in source
        .body
        .split(['.', '!', '?', ';', '\n'])
        .map(str::trim)
        .filter(|sentence| !sentence.is_empty())
    {
        let matched = tokens(sentence)
            .iter()
            .filter(|token| term_set.contains(token.as_str()))
            .collect::<HashSet<_>>()
            .len();
        if matched > 0 && best.is_none_or(|(best_matched, _)| matched > best_matched) {
            best = Some((matched, sentence));
        }
    }
    let excerpt = best.map_or(source.title.as_str(), |(_, sentence)| sentence);
    truncate_chars(excerpt, MAX_EXCERPT_CHARS)
}

/// Ranks the corpus against the question terms: title
/// term hits weigh 3, body-only hits 1, a whole folded
/// question phrase inside the title or body adds a
/// bonus. Sources matching nothing are dropped; the
/// rest sort by points, matched terms, then title so
/// the order is deterministic.
fn rank_sources(question: &str, terms: &[String], sources: &[CorpusSource]) -> Vec<ScoredSource> {
    if terms.is_empty() {
        return Vec::new();
    }
    let phrase = fold(question.trim());
    let mut scored: Vec<ScoredSource> = sources
        .iter()
        .filter_map(|source| {
            let title_tokens: HashSet<String> = tokens(&source.title).into_iter().collect();
            let body_tokens: HashSet<String> = tokens(&source.body).into_iter().collect();
            let mut matched_terms = 0usize;
            let mut score_points = 0usize;
            for term in terms {
                if title_tokens.contains(term) {
                    matched_terms += 1;
                    score_points += 3;
                } else if body_tokens.contains(term) {
                    matched_terms += 1;
                    score_points += 1;
                }
            }
            if matched_terms == 0 {
                return None;
            }
            if phrase.chars().count() >= 8
                && (fold(&source.title).contains(&phrase) || fold(&source.body).contains(&phrase))
            {
                score_points += 5;
            }
            let confidence_percent =
                i64::try_from(matched_terms * 100 / terms.len().max(1)).unwrap_or(100);
            Some(ScoredSource {
                source_type: source.source_type.clone(),
                source_id: source.source_id.clone(),
                title: truncate_chars(&source.title, 300),
                excerpt: excerpt_for(source, terms),
                matched_terms,
                score_points,
                confidence_percent,
            })
        })
        .collect();
    scored.sort_by(|a, b| {
        b.score_points
            .cmp(&a.score_points)
            .then_with(|| b.matched_terms.cmp(&a.matched_terms))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.source_id.cmp(&b.source_id))
    });
    scored
}

/// The composed answer for one question: the citations
/// to store (empty on no-answer), the answer text and
/// the best confidence seen. The answer quotes the
/// citations verbatim under a fixed Vietnamese frame;
/// it adds no fact of its own.
fn compose_answer(
    question: &str,
    terms: &[String],
    sources: &[CorpusSource],
) -> (Vec<ScoredSource>, String, i64) {
    let ranked = rank_sources(question, terms, sources);
    let best_confidence = ranked.first().map_or(0, |best| best.confidence_percent);
    let citations: Vec<ScoredSource> = ranked
        .into_iter()
        .filter(|source| is_strong_match(source.matched_terms, source.confidence_percent))
        .take(MAX_CITATIONS)
        .collect();
    if citations.is_empty() {
        return (Vec::new(), NO_ANSWER_TEXT.to_string(), best_confidence);
    }
    let mut answer = String::from("Theo tài liệu của trung tâm:");
    for (index, citation) in citations.iter().enumerate() {
        use std::fmt::Write as _;
        let _ = write!(
            answer,
            "\n\n[{}] «{}» (Nguồn: {})",
            index + 1,
            citation.excerpt,
            citation.title
        );
    }
    answer.push_str("\n\nBạn mở nguồn được trích dẫn để xem nội dung đầy đủ nhé.");
    (citations, answer, best_confidence)
}

/// Answered share of all questions, 0-100.
fn answer_rate_percent(answered: i64, total: i64) -> i64 {
    if total <= 0 {
        0
    } else {
        answered * 100 / total
    }
}

/// Library-document visibility levels a caller may be
/// quoted from, mirroring the documents module: a
/// student sees student/everyone documents, a teacher
/// or TA also staff/teacher ones.
fn document_visibilities(roles: &[String]) -> Vec<String> {
    let mut visibilities: Vec<&str> = Vec::new();
    if roles.iter().any(|role| role == "TEACHER" || role == "TA") {
        visibilities.extend(["staff", "teachers", "students", "everyone"]);
    } else if roles.iter().any(|role| role == "STUDENT") {
        visibilities.extend(["students", "everyone"]);
    }
    visibilities.iter().map(ToString::to_string).collect()
}

fn has_oversight(roles: &[String]) -> bool {
    roles
        .iter()
        .any(|role| OVERSIGHT_ROLES.contains(&role.as_str()))
}

// ---------------------------------------------------------------------
// Validation (pure, unit-tested without a database)
// ---------------------------------------------------------------------

fn validate_choice(
    message: &'static str,
    raw: Option<String>,
    allowed: &[&str],
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => {
            let value = value.trim();
            if allowed.contains(&value) {
                Ok(Some(value.to_string()))
            } else {
                Err(ApiError::validation(message))
            }
        }
    }
}

fn validate_optional_text(
    message: &'static str,
    raw: Option<String>,
    max_chars: usize,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => {
            let value = value.trim();
            if value.chars().count() > max_chars || value.chars().any(char::is_control) {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(value.to_string()))
            }
        }
    }
}

fn validate_uuid(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

fn validate_optional_uuid(
    message: &'static str,
    raw: Option<String>,
) -> Result<Option<String>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => Ok(Some(validate_uuid(message, &value)?)),
    }
}

/// A question must carry at least one meaningful topic
/// term; "là gì?" alone ranks nothing and is refused
/// instead of stored as a guaranteed no-answer.
fn validate_question(raw: &str) -> Result<(String, Vec<String>), ApiError> {
    let question = raw.trim();
    if !(3..=1000).contains(&question.chars().count()) {
        return Err(ApiError::validation(
            "question must be between 3 and 1000 characters.",
        ));
    }
    let terms = meaningful_terms(question);
    if terms.is_empty() {
        return Err(ApiError::validation(
            "question must contain at least one meaningful keyword.",
        ));
    }
    Ok((question.to_string(), terms))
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

fn session_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "AI_TUTOR_SESSION_NOT_FOUND",
        "AI tutor session not found.",
    )
}

fn exchange_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "AI_TUTOR_EXCHANGE_NOT_FOUND",
        "AI tutor exchange not found.",
    )
}

fn session_closed() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "AI_TUTOR_SESSION_CLOSED",
        "This AI tutor session is closed; reopen it before asking.",
    )
}

fn course_not_found() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "AI_TUTOR_COURSE_NOT_FOUND",
        "The named course was not found in your scope.",
    )
}

fn question_limit() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "AI_TUTOR_QUESTION_LIMIT",
        "This AI tutor session reached its question limit; open a new session.",
    )
}

struct Caller {
    authorized: Authorized,
    center_id: String,
    roles: Vec<String>,
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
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
    if !roles
        .iter()
        .any(|role| allowed_roles.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        authorized,
        center_id,
        roles,
    })
}

/// Audit row inside the caller's transaction. Metadata
/// carries ids, status, confidence and citation counts
/// only -- never question, answer, excerpt or title.
async fn audit_tx(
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

const SESSION_SELECT: &str = "SELECT s.id::text AS id, \
    s.owner_user_id::text AS owner_user_id, \
    u.full_name AS owner_name, \
    s.course_id::text AS course_id, c.name AS course_name, \
    s.title, s.status, \
    (SELECT count(*) FROM ai_tutor_exchanges e \
       WHERE e.session_id = s.id AND e.deleted_at IS NULL) \
        AS question_count, \
    (SELECT count(*) FROM ai_tutor_exchanges e \
       WHERE e.session_id = s.id AND e.deleted_at IS NULL \
         AND e.answer_status = 'answered') AS answered_count, \
    (SELECT count(*) FROM ai_tutor_exchanges e \
       WHERE e.session_id = s.id AND e.deleted_at IS NULL \
         AND e.answer_status = 'no_answer') AS no_answer_count, \
    s.last_question_at::text AS last_question_at, \
    s.created_at::text AS created_at, \
    s.updated_at::text AS updated_at \
    FROM ai_tutor_sessions s \
    LEFT JOIN users u ON u.id = s.owner_user_id \
    LEFT JOIN courses c ON c.id = s.course_id";

fn session_from_row(row: &sqlx::postgres::PgRow) -> Result<AiTutorSession, ApiError> {
    Ok(AiTutorSession {
        id: row.try_get("id")?,
        owner_user_id: row.try_get("owner_user_id")?,
        owner_name: row.try_get("owner_name")?,
        course_id: row.try_get("course_id")?,
        course_name: row.try_get("course_name")?,
        title: row.try_get("title")?,
        status: row.try_get("status")?,
        question_count: row.try_get("question_count")?,
        answered_count: row.try_get("answered_count")?,
        no_answer_count: row.try_get("no_answer_count")?,
        last_question_at: row.try_get("last_question_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// One session inside the caller's read scope:
/// oversight roles reach the whole center, everyone
/// else only their own sessions.
async fn fetch_session(
    pool: &sqlx::PgPool,
    caller: &Caller,
    session_id: &str,
) -> Result<AiTutorSession, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SESSION_SELECT} WHERE s.id = $1::uuid \
           AND s.center_id = $2::uuid AND s.deleted_at IS NULL \
           AND ($3::boolean OR s.owner_user_id = $4::uuid)"
    )))
    .bind(session_id)
    .bind(&caller.center_id)
    .bind(has_oversight(&caller.roles))
    .bind(caller.authorized.user_id())
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => session_from_row(&row),
        None => Err(session_not_found()),
    }
}

const EXCHANGE_SELECT: &str = "SELECT e.id::text AS id, \
    e.session_id::text AS session_id, e.question, e.answer, \
    e.answer_status, e.confidence_percent, e.feedback, \
    e.feedback_at::text AS feedback_at, \
    e.created_at::text AS created_at, \
    e.updated_at::text AS updated_at \
    FROM ai_tutor_exchanges e";

fn exchange_from_row(
    row: &sqlx::postgres::PgRow,
    citations: Vec<AiTutorCitation>,
) -> Result<AiTutorExchange, ApiError> {
    Ok(AiTutorExchange {
        id: row.try_get("id")?,
        session_id: row.try_get("session_id")?,
        question: row.try_get("question")?,
        answer: row.try_get("answer")?,
        answer_status: row.try_get("answer_status")?,
        confidence_percent: row.try_get("confidence_percent")?,
        feedback: row.try_get("feedback")?,
        feedback_at: row.try_get("feedback_at")?,
        citations,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Citations of several exchanges in one query, grouped
/// by exchange id in rank order.
async fn fetch_citations(
    pool: &sqlx::PgPool,
    exchange_ids: &[String],
) -> Result<std::collections::HashMap<String, Vec<AiTutorCitation>>, ApiError> {
    let mut grouped: std::collections::HashMap<String, Vec<AiTutorCitation>> =
        std::collections::HashMap::new();
    if exchange_ids.is_empty() {
        return Ok(grouped);
    }
    let rows = sqlx::query(
        "SELECT exchange_id::text AS exchange_id, rank, \
                source_type, source_id::text AS source_id, \
                source_title, excerpt, score_percent \
         FROM ai_tutor_citations \
         WHERE exchange_id::text = ANY($1) \
         ORDER BY exchange_id, rank",
    )
    .bind(exchange_ids)
    .fetch_all(pool)
    .await?;
    for row in &rows {
        let exchange_id: String = row.try_get("exchange_id")?;
        grouped
            .entry(exchange_id)
            .or_default()
            .push(AiTutorCitation {
                rank: row.try_get("rank")?,
                source_type: row.try_get("source_type")?,
                source_id: row.try_get("source_id")?,
                source_title: row.try_get("source_title")?,
                excerpt: row.try_get("excerpt")?,
                score_percent: row.try_get("score_percent")?,
            });
    }
    Ok(grouped)
}

async fn fetch_exchange(
    pool: &sqlx::PgPool,
    center_id: &str,
    exchange_id: &str,
) -> Result<AiTutorExchange, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{EXCHANGE_SELECT} WHERE e.id = $1::uuid \
           AND e.center_id = $2::uuid AND e.deleted_at IS NULL"
    )))
    .bind(exchange_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(exchange_not_found());
    };
    let mut citations = fetch_citations(pool, &[exchange_id.to_string()]).await?;
    exchange_from_row(&row, citations.remove(exchange_id).unwrap_or_default())
}

/// Whether the caller may scope a session to this
/// course: published, same center, and either actively
/// enrolled through a class (STUDENT) or teaching /
/// assisting a class of it (TEACHER/TA).
async fn verify_course_scope(
    pool: &sqlx::PgPool,
    caller: &Caller,
    course_id: &str,
) -> Result<(), ApiError> {
    let is_student = caller.roles.iter().any(|role| role == "STUDENT");
    let is_staff = caller
        .roles
        .iter()
        .any(|role| role == "TEACHER" || role == "TA");
    let known: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM courses c \
           WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
             AND c.status = 'published' AND c.deleted_at IS NULL \
             AND (($3::boolean AND EXISTS( \
                    SELECT 1 FROM enrollments e \
                    JOIN classes cl ON cl.id = e.class_id \
                    WHERE e.center_id = c.center_id \
                      AND e.student_id = $5::uuid \
                      AND e.status = 'active' \
                      AND e.deleted_at IS NULL \
                      AND cl.course_id = c.id \
                      AND cl.deleted_at IS NULL)) \
               OR ($4::boolean AND EXISTS( \
                    SELECT 1 FROM classes cl \
                    WHERE cl.center_id = c.center_id \
                      AND cl.course_id = c.id \
                      AND cl.deleted_at IS NULL \
                      AND (cl.teacher_id = $5::uuid \
                           OR cl.assistant_id = $5::uuid)))))",
    )
    .bind(course_id)
    .bind(&caller.center_id)
    .bind(is_student)
    .bind(is_staff)
    .bind(caller.authorized.user_id())
    .fetch_one(pool)
    .await?;
    if known {
        Ok(())
    } else {
        Err(course_not_found())
    }
}

/// The quotable corpus for one question, scoped inside
/// the query: published lessons/courses of courses the
/// owner is enrolled in (STUDENT) or teaches/assists
/// (TEACHER/TA), active subjects, and published library
/// documents inside the owner's visibility -- all of
/// the caller's center, narrowed to the session course
/// when one is set (documents carry no course link and
/// stay quotable). Each branch is bounded; ranking
/// happens in Rust over the folded terms.
async fn fetch_corpus(
    pool: &sqlx::PgPool,
    caller: &Caller,
    course_id: Option<&str>,
) -> Result<Vec<CorpusSource>, ApiError> {
    let is_student = caller.roles.iter().any(|role| role == "STUDENT");
    let is_staff = caller
        .roles
        .iter()
        .any(|role| role == "TEACHER" || role == "TA");
    let visibilities = document_visibilities(&caller.roles);
    // Course reach predicate shared by the lesson and
    // course branches, as a SQL fragment over alias `c`.
    let reach = "(($3::boolean AND EXISTS( \
            SELECT 1 FROM enrollments e \
            JOIN classes cl ON cl.id = e.class_id \
            WHERE e.center_id = c.center_id \
              AND e.student_id = $5::uuid \
              AND e.status = 'active' AND e.deleted_at IS NULL \
              AND cl.course_id = c.id AND cl.deleted_at IS NULL)) \
        OR ($4::boolean AND EXISTS( \
            SELECT 1 FROM classes cl \
            WHERE cl.center_id = c.center_id \
              AND cl.course_id = c.id AND cl.deleted_at IS NULL \
              AND (cl.teacher_id = $5::uuid \
                   OR cl.assistant_id = $5::uuid))))";
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT source_type, source_id, title, body FROM ( \
           (SELECT 'lesson' AS source_type, l.id::text AS source_id, \
                   l.title || ' (' || c.name || ')' AS title, \
                   COALESCE(NULLIF(c.description, ''), l.title) AS body \
            FROM course_lessons l \
            JOIN courses c ON c.id = l.course_id \
                          AND c.center_id = l.center_id \
            WHERE l.center_id = $1::uuid AND l.deleted_at IS NULL \
              AND l.status = 'published' AND c.status = 'published' \
              AND c.deleted_at IS NULL \
              AND ($2::uuid IS NULL OR c.id = $2) AND {reach} \
            ORDER BY l.title LIMIT 300) \
           UNION ALL \
           (SELECT 'course', c.id::text, c.name, \
                   COALESCE(NULLIF(c.description, ''), c.name) \
            FROM courses c \
            WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
              AND c.status = 'published' \
              AND ($2::uuid IS NULL OR c.id = $2) AND {reach} \
            ORDER BY c.name LIMIT 300) \
           UNION ALL \
           (SELECT 'subject', s.id::text, s.name, \
                   COALESCE(NULLIF(s.description, ''), s.name) \
            FROM subjects s \
            WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
              AND s.status = 'active' \
              AND ($2::uuid IS NULL OR EXISTS( \
                    SELECT 1 FROM courses c \
                    WHERE c.id = $2 AND c.subject_id = s.id)) \
            ORDER BY s.name LIMIT 300) \
           UNION ALL \
           (SELECT 'document', d.id::text, d.title, \
                   COALESCE(NULLIF(d.description, ''), d.title) \
            FROM library_documents d \
            WHERE d.center_id = $1::uuid AND d.deleted_at IS NULL \
              AND d.status = 'published' \
              AND d.visibility = ANY($6::text[]) \
            ORDER BY d.title LIMIT 300) \
         ) corpus"
    )))
    .bind(&caller.center_id)
    .bind(course_id)
    .bind(is_student)
    .bind(is_staff)
    .bind(caller.authorized.user_id())
    .bind(&visibilities)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(CorpusSource {
                source_type: row.try_get("source_type")?,
                source_id: row.try_get("source_id")?,
                title: row.try_get("title")?,
                body: row.try_get("body")?,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------
// Endpoints: sessions
// ---------------------------------------------------------------------

/// `POST /api/v1/ai-tutor/sessions` — open one session.
#[utoipa::path(
    post,
    path = "/api/v1/ai-tutor/sessions",
    tag = "ai-tutor",
    description = "Open one AI tutor session (phase 4, feature 62), optionally scoped to a published courseId the caller is actively enrolled in (STUDENT) or teaches/assists a class of (TEACHER/TA) -- anything else answers 422 AI_TUTOR_COURSE_NOT_FOUND. Title defaults to a generic Vietnamese title. Answers are local and extractive only; no external AI provider is called. Requires permission ai-tutor:use (STUDENT/TEACHER/TA, own sessions only).",
    request_body = CreateAiTutorSessionRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Opened; the session", body = Envelope<AiTutorSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_ai_tutor_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateAiTutorSessionRequest>,
) -> Result<(StatusCode, Json<Envelope<AiTutorSession>>), ApiError> {
    let caller = authorize(&state, &headers, "ai-tutor:use", &USER_ROLES).await?;
    let title = validate_optional_text("title must be 1-200 characters.", request.title, 200)?
        .unwrap_or_else(|| "Hỏi đáp theo giáo trình".to_string());
    let course_id = validate_optional_uuid("courseId must be a UUID.", request.course_id)?;
    if let Some(course_id) = &course_id {
        verify_course_scope(&state.pool, &caller, course_id).await?;
    }

    let mut tx = state.pool.begin().await?;
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO ai_tutor_sessions \
             (center_id, owner_user_id, course_id, title, status, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, 'active', \
                 $2::uuid, $2::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(course_id.as_deref())
    .bind(&title)
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "ai_tutor.session_created",
        "ai_tutor_session",
        &id,
        serde_json::json!({
            "ownerUserId": caller.authorized.user_id(),
            "courseId": course_id,
            "status": "active",
        }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_session(&state.pool, &caller, &id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/ai-tutor/sessions` — sessions in scope,
/// most recently active first.
#[utoipa::path(
    get,
    path = "/api/v1/ai-tutor/sessions",
    tag = "ai-tutor",
    description = "List AI tutor sessions of the caller's center (phase 4, feature 62), most recently updated first, paginated page/perPage (default 20, max 100), with optional status (active/closed), ownerId, courseId filters and a free-text q search over session title and owner name. Oversight roles (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER) see the whole center; TA/STUDENT only their own sessions. Each session carries question/answered/no-answer counters. Requires permission ai-tutor:read.",
    params(ListAiTutorSessionsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of sessions with pagination meta", body = Envelope<Vec<AiTutorSession>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_ai_tutor_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListAiTutorSessionsQuery>,
) -> Result<Json<Envelope<Vec<AiTutorSession>>>, ApiError> {
    let caller = authorize(&state, &headers, "ai-tutor:read", &READER_ROLES).await?;
    let status = validate_choice(
        "status must be active or closed.",
        query.status,
        &SESSION_STATUSES,
    )?;
    let owner_id = validate_optional_uuid("ownerId must be a UUID.", query.owner_id)?;
    let course_id = validate_optional_uuid("courseId must be a UUID.", query.course_id)?;
    let search = validate_optional_text("q must be at most 200 characters.", query.q, 200)?
        .map(|text| format!("%{}%", text.to_lowercase()));
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let oversight = has_oversight(&caller.roles);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM ai_tutor_sessions s \
         LEFT JOIN users u ON u.id = s.owner_user_id \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND ($2::boolean OR s.owner_user_id = $3::uuid) \
           AND ($4::text IS NULL OR s.status = $4) \
           AND ($5::uuid IS NULL OR s.owner_user_id = $5) \
           AND ($6::uuid IS NULL OR s.course_id = $6) \
           AND ($7::text IS NULL \
                OR lower(s.title) LIKE $7 \
                OR lower(COALESCE(u.full_name, '')) LIKE $7)",
    )
    .bind(&caller.center_id)
    .bind(oversight)
    .bind(caller.authorized.user_id())
    .bind(status.as_deref())
    .bind(owner_id.as_deref())
    .bind(course_id.as_deref())
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SESSION_SELECT} \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND ($2::boolean OR s.owner_user_id = $3::uuid) \
           AND ($4::text IS NULL OR s.status = $4) \
           AND ($5::uuid IS NULL OR s.owner_user_id = $5) \
           AND ($6::uuid IS NULL OR s.course_id = $6) \
           AND ($7::text IS NULL \
                OR lower(s.title) LIKE $7 \
                OR lower(COALESCE(u.full_name, '')) LIKE $7) \
         ORDER BY s.updated_at DESC, s.id DESC \
         LIMIT $8 OFFSET $9"
    )))
    .bind(&caller.center_id)
    .bind(oversight)
    .bind(caller.authorized.user_id())
    .bind(status.as_deref())
    .bind(owner_id.as_deref())
    .bind(course_id.as_deref())
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let sessions = rows
        .iter()
        .map(session_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(sessions, page_meta(page, per_page, total)))
}

/// `GET /api/v1/ai-tutor/sessions/{id}` — one session.
#[utoipa::path(
    get,
    path = "/api/v1/ai-tutor/sessions/{id}",
    tag = "ai-tutor",
    description = "Read one AI tutor session (phase 4, feature 62) with its question/answered/no-answer counters. Oversight roles reach the whole center, TA/STUDENT only their own; a session outside that scope or of another center answers 404 AI_TUTOR_SESSION_NOT_FOUND. Requires permission ai-tutor:read.",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The session", body = Envelope<AiTutorSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_ai_tutor_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<AiTutorSession>>, ApiError> {
    let caller = authorize(&state, &headers, "ai-tutor:read", &READER_ROLES).await?;
    let session_id = validate_uuid("session id must be a UUID.", &id)?;
    let session = fetch_session(&state.pool, &caller, &session_id).await?;
    Ok(Envelope::ok(session))
}

/// `PUT /api/v1/ai-tutor/sessions/{id}` — rename and/or
/// close or reopen an own session.
#[utoipa::path(
    put,
    path = "/api/v1/ai-tutor/sessions/{id}",
    tag = "ai-tutor",
    description = "Rename and/or close or reopen one of your own AI tutor sessions (phase 4, feature 62): title 1-200 characters, status active/closed, omitted fields keep their values, at least one field is required. Oversight roles are read-only here; a session that is not yours answers 404 AI_TUTOR_SESSION_NOT_FOUND. Requires permission ai-tutor:use (STUDENT/TEACHER/TA).",
    request_body = UpdateAiTutorSessionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated; the session", body = Envelope<AiTutorSession>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_ai_tutor_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<UpdateAiTutorSessionRequest>,
) -> Result<Json<Envelope<AiTutorSession>>, ApiError> {
    let caller = authorize(&state, &headers, "ai-tutor:use", &USER_ROLES).await?;
    let session_id = validate_uuid("session id must be a UUID.", &id)?;
    let title = validate_optional_text("title must be 1-200 characters.", request.title, 200)?;
    let status = validate_choice(
        "status must be active or closed.",
        request.status,
        &SESSION_STATUSES,
    )?;
    if title.is_none() && status.is_none() {
        return Err(ApiError::validation("title or status must be provided."));
    }

    let mut tx = state.pool.begin().await?;
    let row = sqlx::query(
        "SELECT title, status FROM ai_tutor_sessions \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND owner_user_id = $3::uuid AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(&session_id)
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(session_not_found());
    };
    let current_title: String = row.try_get("title")?;
    let current_status: String = row.try_get("status")?;
    let next_title = title.unwrap_or(current_title);
    let next_status = status.unwrap_or_else(|| current_status.clone());
    sqlx::query(
        "UPDATE ai_tutor_sessions \
         SET title = $4, status = $5, updated_by = $3::uuid, \
             updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&session_id)
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(&next_title)
    .bind(&next_status)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "ai_tutor.session_updated",
        "ai_tutor_session",
        &session_id,
        serde_json::json!({
            "ownerUserId": caller.authorized.user_id(),
            "fromStatus": current_status,
            "toStatus": next_status,
        }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_session(&state.pool, &caller, &session_id).await?;
    Ok(Envelope::ok(updated))
}

// ---------------------------------------------------------------------
// Endpoints: questions, exchanges, feedback, summary
// ---------------------------------------------------------------------

/// `POST /api/v1/ai-tutor/sessions/{id}/questions` —
/// ask one question, answered extractively.
#[utoipa::path(
    post,
    path = "/api/v1/ai-tutor/sessions/{id}/questions",
    tag = "ai-tutor",
    description = "Ask one curriculum question in your own active AI tutor session (phase 4, feature 62): question 3-1000 characters with at least one meaningful keyword. The answer is LOCAL and EXTRACTIVE only -- no external AI provider is called: published lessons/courses inside your enrollment or assignment scope, active subjects and published library documents inside your visibility are ranked by diacritic-folded keyword overlap and the best excerpts are quoted verbatim with up to 3 citations. When nothing matches well enough the exchange is stored as no_answer with a fixed Vietnamese refusal and no citations, never an invented answer. A closed session answers 422 AI_TUTOR_SESSION_CLOSED, a session at 200 questions 422 AI_TUTOR_QUESTION_LIMIT, someone else's session 404 AI_TUTOR_SESSION_NOT_FOUND. Requires permission ai-tutor:use (STUDENT/TEACHER/TA).",
    request_body = AskAiTutorQuestionRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Asked; the exchange with answer and citations", body = Envelope<AiTutorExchange>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn ask_ai_tutor_question(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<AskAiTutorQuestionRequest>,
) -> Result<(StatusCode, Json<Envelope<AiTutorExchange>>), ApiError> {
    let caller = authorize(&state, &headers, "ai-tutor:use", &USER_ROLES).await?;
    let session_id = validate_uuid("session id must be a UUID.", &id)?;
    let (question, terms) = validate_question(&request.question)?;

    // Own session only, whatever oversight the caller
    // also holds: nobody asks in someone else's session.
    let session = sqlx::query(
        "SELECT course_id::text AS course_id, status \
         FROM ai_tutor_sessions \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND owner_user_id = $3::uuid AND deleted_at IS NULL",
    )
    .bind(&session_id)
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .fetch_optional(&state.pool)
    .await?;
    let Some(session) = session else {
        return Err(session_not_found());
    };
    let course_id: Option<String> = session.try_get("course_id")?;
    let status: String = session.try_get("status")?;
    if status != "active" {
        return Err(session_closed());
    }

    let corpus = fetch_corpus(&state.pool, &caller, course_id.as_deref()).await?;
    let (citations, answer, confidence) = compose_answer(&question, &terms, &corpus);
    let answer_status = if citations.is_empty() {
        "no_answer"
    } else {
        "answered"
    };

    let mut tx = state.pool.begin().await?;
    // Lock the session row so the closed/limit checks
    // cannot race a close or a parallel question.
    let locked = sqlx::query(
        "SELECT status, \
                (SELECT count(*) FROM ai_tutor_exchanges e \
                   WHERE e.session_id = s.id \
                     AND e.deleted_at IS NULL) AS question_count \
         FROM ai_tutor_sessions s \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.owner_user_id = $3::uuid AND s.deleted_at IS NULL \
         FOR UPDATE OF s",
    )
    .bind(&session_id)
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked) = locked else {
        return Err(session_not_found());
    };
    let locked_status: String = locked.try_get("status")?;
    if locked_status != "active" {
        return Err(session_closed());
    }
    let question_count: i64 = locked.try_get("question_count")?;
    if question_count >= MAX_QUESTIONS_PER_SESSION {
        return Err(question_limit());
    }
    let exchange_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO ai_tutor_exchanges \
             (center_id, session_id, question, answer, \
              answer_status, confidence_percent, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&session_id)
    .bind(&question)
    .bind(&answer)
    .bind(answer_status)
    .bind(confidence)
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await?;
    for (index, citation) in citations.iter().enumerate() {
        sqlx::query(
            "INSERT INTO ai_tutor_citations \
                 (center_id, exchange_id, rank, source_type, \
                  source_id, source_title, excerpt, score_percent) \
             VALUES ($1::uuid, $2::uuid, $3, $4, $5::uuid, $6, $7, $8)",
        )
        .bind(&caller.center_id)
        .bind(&exchange_id)
        .bind(i64::try_from(index).unwrap_or(0) + 1)
        .bind(&citation.source_type)
        .bind(&citation.source_id)
        .bind(&citation.title)
        .bind(&citation.excerpt)
        .bind(citation.confidence_percent)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE ai_tutor_sessions \
         SET last_question_at = now(), updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(&session_id)
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "ai_tutor.question_asked",
        "ai_tutor_exchange",
        &exchange_id,
        serde_json::json!({
            "sessionId": session_id,
            "ownerUserId": caller.authorized.user_id(),
            "answerStatus": answer_status,
            "confidencePercent": confidence,
            "citationCount": citations.len(),
            "citationSourceTypes": citations
                .iter()
                .map(|citation| citation.source_type.as_str())
                .collect::<Vec<_>>(),
        }),
    )
    .await?;
    tx.commit().await?;

    let created = fetch_exchange(&state.pool, &caller.center_id, &exchange_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/ai-tutor/sessions/{id}/exchanges` —
/// the conversation, oldest first.
#[utoipa::path(
    get,
    path = "/api/v1/ai-tutor/sessions/{id}/exchanges",
    tag = "ai-tutor",
    description = "List the exchanges of one AI tutor session (phase 4, feature 62) oldest first, paginated page/perPage (default 20, max 100), with an optional answerStatus (answered/no_answer) filter; each exchange carries its citations and owner feedback. Oversight roles reach the whole center, TA/STUDENT only their own sessions; outside that scope answers 404 AI_TUTOR_SESSION_NOT_FOUND. Requires permission ai-tutor:read.",
    params(ListAiTutorExchangesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "One page of exchanges with pagination meta", body = Envelope<Vec<AiTutorExchange>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_ai_tutor_exchanges(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<ListAiTutorExchangesQuery>,
) -> Result<Json<Envelope<Vec<AiTutorExchange>>>, ApiError> {
    let caller = authorize(&state, &headers, "ai-tutor:read", &READER_ROLES).await?;
    let session_id = validate_uuid("session id must be a UUID.", &id)?;
    // Scope check first so another owner's session is a
    // plain not-found, not an empty page.
    fetch_session(&state.pool, &caller, &session_id).await?;
    let answer_status = validate_choice(
        "answerStatus must be answered or no_answer.",
        query.answer_status,
        &ANSWER_STATUSES,
    )?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM ai_tutor_exchanges e \
         WHERE e.session_id = $1::uuid AND e.center_id = $2::uuid \
           AND e.deleted_at IS NULL \
           AND ($3::text IS NULL OR e.answer_status = $3)",
    )
    .bind(&session_id)
    .bind(&caller.center_id)
    .bind(answer_status.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{EXCHANGE_SELECT} \
         WHERE e.session_id = $1::uuid AND e.center_id = $2::uuid \
           AND e.deleted_at IS NULL \
           AND ($3::text IS NULL OR e.answer_status = $3) \
         ORDER BY e.created_at, e.id \
         LIMIT $4 OFFSET $5"
    )))
    .bind(&session_id)
    .bind(&caller.center_id)
    .bind(answer_status.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let exchange_ids: Vec<String> = rows
        .iter()
        .map(|row| row.try_get::<String, _>("id"))
        .collect::<Result<_, _>>()?;
    let mut citations = fetch_citations(&state.pool, &exchange_ids).await?;
    let exchanges = rows
        .iter()
        .map(|row| {
            let exchange_id: String = row.try_get("id")?;
            exchange_from_row(row, citations.remove(&exchange_id).unwrap_or_default())
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(exchanges, page_meta(page, per_page, total)))
}

/// `POST /api/v1/ai-tutor/exchanges/{id}/feedback` —
/// rate an answer of your own session.
#[utoipa::path(
    post,
    path = "/api/v1/ai-tutor/exchanges/{id}/feedback",
    tag = "ai-tutor",
    description = "Rate one answer in your own AI tutor session (phase 4, feature 62) as helpful or not_helpful; rating again replaces the previous rating and its timestamp. Someone else's exchange answers 404 AI_TUTOR_EXCHANGE_NOT_FOUND, oversight included. Requires permission ai-tutor:use (STUDENT/TEACHER/TA).",
    request_body = AiTutorFeedbackRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Rated; the exchange", body = Envelope<AiTutorExchange>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn rate_ai_tutor_exchange(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<AiTutorFeedbackRequest>,
) -> Result<Json<Envelope<AiTutorExchange>>, ApiError> {
    let caller = authorize(&state, &headers, "ai-tutor:use", &USER_ROLES).await?;
    let exchange_id = validate_uuid("exchange id must be a UUID.", &id)?;
    let rating = validate_choice(
        "rating must be helpful or not_helpful.",
        Some(request.rating),
        &FEEDBACK_RATINGS,
    )?
    .ok_or_else(|| ApiError::validation("rating must be helpful or not_helpful."))?;

    let mut tx = state.pool.begin().await?;
    let row = sqlx::query(
        "SELECT e.session_id::text AS session_id, e.answer_status \
         FROM ai_tutor_exchanges e \
         JOIN ai_tutor_sessions s ON s.id = e.session_id \
         WHERE e.id = $1::uuid AND e.center_id = $2::uuid \
           AND e.deleted_at IS NULL AND s.deleted_at IS NULL \
           AND s.owner_user_id = $3::uuid \
         FOR UPDATE OF e",
    )
    .bind(&exchange_id)
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(exchange_not_found());
    };
    let session_id: String = row.try_get("session_id")?;
    let answer_status: String = row.try_get("answer_status")?;
    sqlx::query(
        "UPDATE ai_tutor_exchanges \
         SET feedback = $3, feedback_at = now(), \
             updated_by = $4::uuid, updated_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&exchange_id)
    .bind(&caller.center_id)
    .bind(&rating)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        "ai_tutor.feedback_rated",
        "ai_tutor_exchange",
        &exchange_id,
        serde_json::json!({
            "sessionId": session_id,
            "ownerUserId": caller.authorized.user_id(),
            "answerStatus": answer_status,
            "rating": rating,
        }),
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_exchange(&state.pool, &caller.center_id, &exchange_id).await?;
    Ok(Envelope::ok(updated))
}

/// `GET /api/v1/ai-tutor/summary` — whole-center
/// roll-up for oversight roles.
#[utoipa::path(
    get,
    path = "/api/v1/ai-tutor/summary",
    tag = "ai-tutor",
    description = "Whole-center AI tutor roll-up (phase 4, feature 62): sessions by status, distinct owners, questions answered vs no-answer with the answer rate, helpful/not-helpful feedback and today's questions in Asia/Ho_Chi_Minh. Oversight roles only (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER); TA/STUDENT answer 403 PERMISSION_DENIED. Requires permission ai-tutor:read.",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The summary", body = Envelope<AiTutorSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn ai_tutor_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<AiTutorSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "ai-tutor:read", &OVERSIGHT_ROLES).await?;
    let row = sqlx::query(
        "SELECT \
           (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date::text AS date, \
           (SELECT count(*) FROM ai_tutor_sessions s \
              WHERE s.center_id = $1::uuid \
                AND s.deleted_at IS NULL) AS total_sessions, \
           (SELECT count(*) FROM ai_tutor_sessions s \
              WHERE s.center_id = $1::uuid \
                AND s.deleted_at IS NULL \
                AND s.status = 'active') AS active_sessions, \
           (SELECT count(*) FROM ai_tutor_sessions s \
              WHERE s.center_id = $1::uuid \
                AND s.deleted_at IS NULL \
                AND s.status = 'closed') AS closed_sessions, \
           (SELECT count(DISTINCT s.owner_user_id) \
              FROM ai_tutor_sessions s \
              WHERE s.center_id = $1::uuid \
                AND s.deleted_at IS NULL) AS distinct_owners, \
           (SELECT count(*) FROM ai_tutor_exchanges e \
              WHERE e.center_id = $1::uuid \
                AND e.deleted_at IS NULL) AS total_questions, \
           (SELECT count(*) FROM ai_tutor_exchanges e \
              WHERE e.center_id = $1::uuid \
                AND e.deleted_at IS NULL \
                AND e.answer_status = 'answered') \
              AS answered_questions, \
           (SELECT count(*) FROM ai_tutor_exchanges e \
              WHERE e.center_id = $1::uuid \
                AND e.deleted_at IS NULL \
                AND e.answer_status = 'no_answer') \
              AS no_answer_questions, \
           (SELECT count(*) FROM ai_tutor_exchanges e \
              WHERE e.center_id = $1::uuid \
                AND e.deleted_at IS NULL \
                AND e.feedback = 'helpful') AS helpful_count, \
           (SELECT count(*) FROM ai_tutor_exchanges e \
              WHERE e.center_id = $1::uuid \
                AND e.deleted_at IS NULL \
                AND e.feedback = 'not_helpful') \
              AS not_helpful_count, \
           (SELECT count(*) FROM ai_tutor_exchanges e \
              WHERE e.center_id = $1::uuid \
                AND e.deleted_at IS NULL \
                AND (e.created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date \
                    = (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date) \
              AS today_questions, \
           now()::text AS generated_at",
    )
    .bind(&caller.center_id)
    .fetch_one(&state.pool)
    .await?;
    let total_questions: i64 = row.try_get("total_questions")?;
    let answered_questions: i64 = row.try_get("answered_questions")?;
    Ok(Envelope::ok(AiTutorSummary {
        date: row.try_get("date")?,
        total_sessions: row.try_get("total_sessions")?,
        active_sessions: row.try_get("active_sessions")?,
        closed_sessions: row.try_get("closed_sessions")?,
        distinct_owners: row.try_get("distinct_owners")?,
        total_questions,
        answered_questions,
        no_answer_questions: row.try_get("no_answer_questions")?,
        answer_rate_percent: answer_rate_percent(answered_questions, total_questions),
        helpful_count: row.try_get("helpful_count")?,
        not_helpful_count: row.try_get("not_helpful_count")?,
        today_questions: row.try_get("today_questions")?,
        generated_at: row.try_get("generated_at")?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(ToString::to_string).collect()
    }

    fn source(source_type: &str, id: &str, title: &str, body: &str) -> CorpusSource {
        CorpusSource {
            source_type: source_type.to_string(),
            source_id: id.to_string(),
            title: title.to_string(),
            body: body.to_string(),
        }
    }

    #[test]
    fn fold_strips_vietnamese_diacritics() {
        assert_eq!(fold("Hàm số bậc hai"), "ham so bac hai");
        assert_eq!(fold("ĐẠI SỐ"), "dai so");
        assert_eq!(fold("Nguye\u{0302}\u{0303}n"), "nguyen");
    }

    #[test]
    fn meaningful_terms_drop_stopwords_and_duplicates() {
        assert_eq!(
            meaningful_terms("Hàm số bậc hai là gì? Parabol có đỉnh nào?"),
            vec!["ham", "so", "bac", "hai", "parabol", "dinh"]
        );
        // Single digits survive; single letters do not.
        assert_eq!(meaningful_terms("toán lớp 9 a"), vec!["toan", "lop", "9"]);
        assert_eq!(meaningful_terms("là gì thế nào?"), Vec::<String>::new());
    }

    #[test]
    fn title_hits_outrank_body_hits() {
        let question = "hàm số bậc hai";
        let terms = meaningful_terms(question);
        let sources = vec![
            source(
                "document",
                "d1",
                "Tài liệu ôn tập",
                "Phần này nhắc tới hàm số bậc hai ở cuối chương.",
            ),
            source(
                "lesson",
                "l1",
                "Hàm số bậc hai (Toán 9)",
                "Đồ thị là một parabol.",
            ),
        ];
        let ranked = rank_sources(question, &terms, &sources);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].source_id, "l1");
        assert_eq!(ranked[0].confidence_percent, 100);
        assert_eq!(ranked[1].source_id, "d1");
    }

    #[test]
    fn excerpt_quotes_the_best_sentence_verbatim() {
        let question = "đỉnh parabol nằm ở đâu";
        let terms = meaningful_terms(question);
        let lesson = source(
            "lesson",
            "l1",
            "Hàm số bậc hai",
            "Hàm số có dạng y = ax^2. Đỉnh parabol nằm trên trục đối xứng. Bài tập ở cuối sách.",
        );
        assert_eq!(
            excerpt_for(&lesson, &terms),
            "Đỉnh parabol nằm trên trục đối xứng"
        );
        // Title-only match quotes the title itself.
        let title_only = source("course", "c1", "Parabol nâng cao", "Khoá ôn thi.");
        assert_eq!(excerpt_for(&title_only, &terms), "Parabol nâng cao");
    }

    #[test]
    fn strong_match_bar_gates_answer_and_citations() {
        assert!(is_strong_match(4, 100));
        assert!(is_strong_match(2, 25));
        assert!(is_strong_match(1, 100));
        assert!(!is_strong_match(1, 50));
        assert!(!is_strong_match(2, 20));
        assert!(!is_strong_match(0, 0));
    }

    #[test]
    fn compose_answer_quotes_citations_with_frame() {
        let question = "hàm số bậc hai có đồ thị gì";
        let terms = meaningful_terms(question);
        let sources = vec![
            source(
                "lesson",
                "l1",
                "Hàm số bậc hai (Toán 9)",
                "Đồ thị của hàm số bậc hai là một parabol.",
            ),
            source(
                "document",
                "d1",
                "Nội quy lớp học",
                "Học viên đi học đúng giờ.",
            ),
        ];
        let (citations, answer, confidence) = compose_answer(question, &terms, &sources);
        assert_eq!(citations.len(), 1);
        assert_eq!(citations[0].source_type, "lesson");
        assert_eq!(confidence, 100);
        assert!(answer.starts_with("Theo tài liệu của trung tâm:"));
        assert!(answer.contains("«Đồ thị của hàm số bậc hai là một parabol»"));
        assert!(answer.contains("(Nguồn: Hàm số bậc hai (Toán 9))"));
    }

    #[test]
    fn compose_answer_refuses_instead_of_inventing() {
        let question = "lịch sử đế chế La Mã sụp đổ năm nào";
        let terms = meaningful_terms(question);
        let sources = vec![source(
            "lesson",
            "l1",
            "Hàm số bậc hai",
            "Đồ thị là một parabol.",
        )];
        let (citations, answer, confidence) = compose_answer(question, &terms, &sources);
        assert_eq!(citations, Vec::new());
        assert_eq!(answer, NO_ANSWER_TEXT);
        assert_eq!(confidence, 0);
        // One weak term in a long question is also a refusal.
        let question = "parabol trong kiến trúc cầu treo hiện đại ứng dụng ra sao";
        let terms = meaningful_terms(question);
        let (citations, answer, _) = compose_answer(question, &terms, &sources);
        assert_eq!(citations, Vec::new());
        assert_eq!(answer, NO_ANSWER_TEXT);
    }

    #[test]
    fn citations_are_capped_at_three() {
        let question = "hàm số bậc hai";
        let terms = meaningful_terms(question);
        let sources: Vec<CorpusSource> = (0..5)
            .map(|index| {
                source(
                    "document",
                    &format!("d{index}"),
                    &format!("Hàm số bậc hai phần {index}"),
                    "Nội dung hàm số bậc hai.",
                )
            })
            .collect();
        let (citations, _, _) = compose_answer(question, &terms, &sources);
        assert_eq!(citations.len(), MAX_CITATIONS);
    }

    #[test]
    fn question_validation_needs_a_keyword() {
        assert!(validate_question("Hàm số bậc hai là gì?").is_ok());
        assert!(validate_question("là gì?").is_err());
        assert!(validate_question("ab").is_err());
        assert!(validate_question(&"a".repeat(1001)).is_err());
    }

    #[test]
    fn document_visibilities_follow_role() {
        assert_eq!(
            document_visibilities(&roles(&["STUDENT"])),
            vec!["students", "everyone"]
        );
        assert_eq!(
            document_visibilities(&roles(&["TEACHER"])),
            vec!["staff", "teachers", "students", "everyone"]
        );
        assert_eq!(
            document_visibilities(&roles(&["TA", "STUDENT"])),
            vec!["staff", "teachers", "students", "everyone"]
        );
        assert_eq!(
            document_visibilities(&roles(&["PARENT"])),
            Vec::<String>::new()
        );
    }

    #[test]
    fn oversight_roles_are_teacher_and_managers() {
        for role in [
            "SUPER_ADMIN",
            "ACADEMIC_MANAGER",
            "CLASS_COORDINATOR",
            "TEACHER",
        ] {
            assert!(has_oversight(&roles(&[role])), "{role}");
        }
        for role in ["TA", "STUDENT", "PARENT", "EXAMINER"] {
            assert!(!has_oversight(&roles(&[role])), "{role}");
        }
    }

    #[test]
    fn answer_rate_and_truncation() {
        assert_eq!(answer_rate_percent(3, 4), 75);
        assert_eq!(answer_rate_percent(0, 0), 0);
        assert_eq!(truncate_chars("ngắn", 10), "ngắn");
        assert_eq!(truncate_chars("0123456789", 5), "0123…");
    }

    #[test]
    fn choice_and_uuid_validation() {
        assert_eq!(
            validate_choice("m", Some(" closed ".to_string()), &SESSION_STATUSES)
                .unwrap()
                .as_deref(),
            Some("closed")
        );
        assert!(validate_choice("m", Some("archived".to_string()), &SESSION_STATUSES).is_err());
        assert_eq!(
            validate_choice("m", Some("  ".to_string()), &SESSION_STATUSES).unwrap(),
            None
        );
        assert!(validate_uuid("m", "not-a-uuid").is_err());
        assert!(validate_optional_text("m", Some("x".repeat(201)), 200).is_err());
    }
}
