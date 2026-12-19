//! HTTP handlers for the question bank, randomized quiz
//! generation and auto-graded attempts (phase 7, issue #11,
//! FR-QUIZ-01/02 and the attempt half of FR-QUIZ-03).
//!
//! The bank holds questions per subject and difficulty
//! (`EASY`/`MEDIUM`/`HARD`) in the four FR-QUIZ-01 shapes:
//! single choice, multiple choice, true/false and short answer
//! (graded against a list of accepted answers, compared after
//! trimming, case-folding and collapsing whitespace). Content
//! and option labels are plain text that may carry LaTeX or
//! code markup for the client to render; image upload waits
//! for the object-storage decision. A question can be archived
//! to retire it from generation without deleting history.
//!
//! A quiz is one exam definition for one class: how many
//! questions of each difficulty to draw from the bank of the
//! class course's subject, the time limit, the attempt
//! allowance, whether the answer key with explanations is
//! revealed after submitting, and the optional open/close
//! window. Staff can generate a preview paper (with the key)
//! to check the bank covers the configured mix; a short bank
//! answers `QUIZ_QUESTION_BANK_INSUFFICIENT` naming every
//! difficulty that is short instead of silently generating a
//! smaller paper. Each student attempt draws its own paper
//! without replacement, with the question order and each
//! question's option order shuffled (FR-QUIZ-02), and stores
//! that paper as a snapshot: grading reads the snapshot, never
//! the live bank, so editing a bank question afterwards cannot
//! change a paper already handed out. The student payload is
//! built by scrubbing the key fields server-side, so correct
//! answers never leave the backend before the reveal rules
//! allow it (submitted attempt + `showAnswersAfter`, or staff).
//!
//! Submitting grades immediately (exact set match for choice
//! questions, normalized text match for short answers, no
//! partial credit in this slice) and stores the score on the
//! attempt. The gradebook slice (migration 0045) finishes
//! FR-QUIZ-03: the class gradebook read model gains quiz
//! columns (best submitted attempt per student, weighted by
//! the quiz `gradebookWeight`), a student holds at most one
//! live exam session across every quiz, and basic integrity
//! signals -- tab switch, window blur, fullscreen exit,
//! copy/paste attempts and late submissions -- are logged per
//! attempt for staff review. The log only records; it never
//! auto-penalizes a score, and full browser lockdown stays
//! with subsystem 44. Real-time proctoring (feature 93,
//! issue #165) lives in `proctoring`: pause keeps the
//! attempt `in_progress` with `paused_at` set, so the
//! one-live-session indexes keep holding and the effective
//! deadline (`started_at + duration + paused_total_seconds`
//! plus the current pause span) never eats paused time;
//! reassign voids the attempt so it stops counting against
//! the allowance, and force-submit grades with the same
//! `grade_paper` rule as a student submit.
//!
//! Scope mirrors the earlier slices: the caller's `center_id`
//! scopes every row, platform accounts are refused, and a
//! record outside the caller's scope answers the same
//! not-found as a missing one. RBAC matrix section 3.6: the
//! bank is read by `SUPER_ADMIN` (oversight),
//! `ACADEMIC_MANAGER`, `TEACHER` and `EXAMINER`, and written by
//! `ACADEMIC_MANAGER` for the whole center and by
//! `TEACHER`/`EXAMINER` for their own questions (subject
//! assignment data does not exist yet, so authorship is the
//! narrowing scope). Quizzes are created and updated by
//! `ACADEMIC_MANAGER` and the class `TEACHER`; `EXAMINER` may
//! generate a preview paper, while creating a quiz for a class
//! waits for subject/class assignment scope. Students read
//! published quizzes of classes they are actively enrolled in
//! and start/submit only their own attempts; a `PARENT` reads
//! a submitted attempt of a linked child. `TA` and
//! `PLATFORM_ADMIN` receive none of these permissions.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::exams::organization::{has_share_access, BankTagSummary};
use crate::modules::teacher::handler::{
    audit_tx, caller_roles, has_role, permission_denied, require_center,
};

/// Roles that read the question bank, answer keys included
/// (RBAC matrix 3.6). Students and parents never reach it.
const BANK_READ_ROLES: [&str; 4] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "TEACHER", "EXAMINER"];
/// Roles that write bank questions. `SUPER_ADMIN` is oversight
/// only in the matrix, so it cannot author questions.
const BANK_WRITE_ROLES: [&str; 3] = ["ACADEMIC_MANAGER", "TEACHER", "EXAMINER"];
/// Roles that read quiz definitions; the handler narrows
/// `TEACHER` to their own classes and `STUDENT` to published
/// quizzes of actively enrolled classes.
const QUIZ_READ_ROLES: [&str; 6] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "EXAMINER",
    "STUDENT",
];
/// Roles that create/update quizzes for a class.
const QUIZ_WRITE_ROLES: [&str; 2] = ["ACADEMIC_MANAGER", "TEACHER"];
/// Roles that generate a preview paper with the answer key.
const QUIZ_GENERATE_ROLES: [&str; 3] = ["ACADEMIC_MANAGER", "TEACHER", "EXAMINER"];
/// Roles that read attempts and results; the handler narrows
/// each to its matrix scope.
const ATTEMPT_READ_ROLES: [&str; 6] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "STUDENT",
    "PARENT",
];
/// Staff roles that read any attempt of the center.
const ATTEMPT_OVERSIGHT_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

pub(crate) const DIFFICULTIES: [&str; 3] = ["EASY", "MEDIUM", "HARD"];
pub(crate) const QUESTION_TYPES: [&str; 4] = [
    "SINGLE_CHOICE",
    "MULTIPLE_CHOICE",
    "TRUE_FALSE",
    "SHORT_ANSWER",
];
const QUIZ_KINDS: [&str; 3] = ["quick", "midterm", "final_module"];
const QUIZ_STATUSES: [&str; 3] = ["draft", "published", "closed"];

pub(crate) const MAX_TOPIC_CHARS: usize = 120;
const MAX_CONTENT_CHARS: usize = 5000;
const MAX_OPTION_LABEL_CHARS: usize = 1000;
const MIN_CHOICE_OPTIONS: usize = 2;
const MAX_CHOICE_OPTIONS: usize = 8;
const MAX_ACCEPTED_ANSWERS: usize = 20;
const MAX_ACCEPTED_ANSWER_CHARS: usize = 200;
const MAX_QUESTION_POINTS: f64 = 100.0;
const MAX_QUIZ_TITLE_CHARS: usize = 200;
const MAX_QUIZ_DESCRIPTION_CHARS: usize = 2000;
pub(crate) const MAX_QUESTIONS_PER_QUIZ: i64 = 200;
const MIN_DURATION_MINUTES: i64 = 1;
const MAX_DURATION_MINUTES: i64 = 600;
const MAX_ATTEMPTS_LIMIT: i64 = 10;
/// Grace after the nominal deadline before a submit is
/// refused as expired, so a slow network on the last click
/// does not void an otherwise finished paper.
const SUBMIT_GRACE_SECONDS: i64 = 60;
/// Integrity event types a student client may report while
/// an attempt is in progress. The two `late_submission*`
/// types are recorded by the server only.
const CLIENT_EVENT_TYPES: [&str; 5] = [
    "tab_hidden",
    "window_blur",
    "fullscreen_exit",
    "copy_attempt",
    "paste_attempt",
];
/// Cap on client-reported events per attempt, so a broken or
/// hostile client cannot flood the integrity log.
const MAX_CLIENT_EVENTS_PER_ATTEMPT: i64 = 500;
const MAX_EVENT_DETAIL_CHARS: usize = 500;
const MAX_GRADEBOOK_WEIGHT: f64 = 100.0;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One answer option of a choice question. The `id` is stable
/// within the question and is what attempts answer with, so
/// shuffling the display order never changes grading.
#[derive(Serialize, Deserialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct QuestionOption {
    pub id: String,
    pub label: String,
}

/// One question-bank entry, answer key included. Only bank
/// readers (staff) ever receive this shape.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BankQuestion {
    pub id: String,
    pub subject_id: String,
    pub subject_name: String,
    pub topic: Option<String>,
    /// `EASY`, `MEDIUM` or `HARD`.
    pub difficulty: String,
    /// `SINGLE_CHOICE`, `MULTIPLE_CHOICE`, `TRUE_FALSE` or
    /// `SHORT_ANSWER`.
    pub question_type: String,
    pub content: String,
    pub options: Vec<QuestionOption>,
    /// Correct option ids; empty for `SHORT_ANSWER`.
    pub correct_option_ids: Vec<String>,
    /// Accepted free-text answers; only for `SHORT_ANSWER`.
    pub accepted_answers: Vec<String>,
    pub explanation: Option<String>,
    pub points: f64,
    /// `active` (drawn by generation) or `archived` (retired).
    pub status: String,
    /// Folder the question is filed in (feature 95); null
    /// when unfiled.
    pub folder_id: Option<String>,
    /// Tags attached to the question (feature 95).
    pub tags: Vec<BankTagSummary>,
    /// True when the caller authored the question.
    pub mine: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Create or fully replace one bank question. Choice questions
/// carry 2-8 options (exactly 2 for `TRUE_FALSE`) and the
/// correct option ids (exactly 1 for single choice and
/// true/false, at least 1 for multiple choice); short-answer
/// questions carry accepted answers instead of options.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct QuestionRequest {
    pub subject_id: String,
    pub topic: Option<String>,
    pub difficulty: String,
    pub question_type: String,
    pub content: String,
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub correct_option_ids: Vec<String>,
    #[serde(default)]
    pub accepted_answers: Vec<String>,
    pub explanation: Option<String>,
    /// Points for a correct answer, greater than 0, at most
    /// 100; defaults to 1.
    pub points: Option<f64>,
    /// `active` (default) or `archived`.
    pub status: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct QuestionsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub subject_id: Option<String>,
    pub difficulty: Option<String>,
    pub question_type: Option<String>,
    pub status: Option<String>,
    /// Free-text search over content and topic.
    pub q: Option<String>,
    /// Only questions filed in this folder (feature 95).
    pub folder_id: Option<String>,
    /// Only questions carrying this tag (feature 95).
    pub tag_id: Option<String>,
}

/// One quiz definition for a class. The subject is derived
/// from the class course, so the bank a paper draws from can
/// never drift from what the class teaches.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Quiz {
    pub id: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub subject_id: String,
    pub subject_name: String,
    pub title: String,
    pub description: Option<String>,
    /// `quick`, `midterm` or `final_module`.
    pub quiz_kind: String,
    pub duration_minutes: i64,
    pub easy_count: i64,
    pub medium_count: i64,
    pub hard_count: i64,
    pub total_questions: i64,
    pub max_attempts: i64,
    /// Gradebook coefficient: how strongly this quiz counts
    /// in the weighted class gradebook average (default 1).
    pub gradebook_weight: f64,
    /// Whether the answer key with explanations is revealed to
    /// the student after submitting.
    pub show_answers_after: bool,
    /// `draft`, `published` or `closed`.
    pub status: String,
    pub opens_at: Option<String>,
    pub closes_at: Option<String>,
    /// Attempts started so far (staff view; students receive
    /// their own count in `myAttemptCount`).
    pub attempt_count: i64,
    pub my_attempt_count: i64,
    /// Folder the quiz is filed in (feature 95); null when
    /// unfiled.
    pub folder_id: Option<String>,
    /// Tags attached to the quiz (feature 95).
    pub tags: Vec<BankTagSummary>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateQuizRequest {
    pub class_id: String,
    pub title: String,
    pub description: Option<String>,
    /// `quick` (default), `midterm` or `final_module`.
    pub quiz_kind: Option<String>,
    /// Time limit per attempt in minutes, 1-600; default 15.
    pub duration_minutes: Option<i64>,
    #[serde(default)]
    pub easy_count: i64,
    #[serde(default)]
    pub medium_count: i64,
    #[serde(default)]
    pub hard_count: i64,
    /// Attempts allowed per student, 1-10; default 1.
    pub max_attempts: Option<i64>,
    /// Gradebook coefficient, greater than 0 and at most 100;
    /// default 1.
    pub gradebook_weight: Option<f64>,
    #[serde(default)]
    pub show_answers_after: bool,
    /// `draft` (default) or `published`.
    pub status: Option<String>,
    /// Optional RFC 3339 open/close window.
    pub opens_at: Option<String>,
    pub closes_at: Option<String>,
}

/// Partial quiz update. Changing the class or the difficulty
/// mix after attempts exist is refused, so a paper already
/// handed out always matches the definition it came from.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateQuizRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub quiz_kind: Option<String>,
    pub duration_minutes: Option<i64>,
    pub easy_count: Option<i64>,
    pub medium_count: Option<i64>,
    pub hard_count: Option<i64>,
    pub max_attempts: Option<i64>,
    /// Gradebook coefficient, greater than 0 and at most 100.
    pub gradebook_weight: Option<f64>,
    pub show_answers_after: Option<bool>,
    pub status: Option<String>,
    pub opens_at: Option<String>,
    pub closes_at: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct QuizzesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub class_id: Option<String>,
    pub status: Option<String>,
    /// Only quizzes filed in this folder (feature 95).
    pub folder_id: Option<String>,
    /// Only quizzes carrying this tag (feature 95).
    pub tag_id: Option<String>,
}

/// One question of a generated paper. In a staff preview and
/// in a revealed result the key fields are present; in a
/// student's live paper they are always null.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PaperQuestion {
    pub question_id: String,
    pub difficulty: String,
    pub question_type: String,
    pub topic: Option<String>,
    pub content: String,
    /// Options in this paper's shuffled display order.
    pub options: Vec<QuestionOption>,
    pub points: f64,
    pub correct_option_ids: Option<Vec<String>>,
    pub accepted_answers: Option<Vec<String>>,
    pub explanation: Option<String>,
    /// What the student picked; null before submitting.
    pub selected_option_ids: Option<Vec<String>>,
    pub answer_text: Option<String>,
    /// Grading outcome; null before submitting.
    pub correct: Option<bool>,
}

/// A staff preview paper: one random draw with the answer key,
/// not persisted and not tied to a student.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedPaper {
    pub quiz_id: String,
    pub total_questions: i64,
    pub easy_count: i64,
    pub medium_count: i64,
    pub hard_count: i64,
    pub max_score: f64,
    pub questions: Vec<PaperQuestion>,
}

/// One student attempt with its paper snapshot. Before
/// submitting, and after submitting when the quiz hides
/// answers, the key fields of every question are null for the
/// student and a linked parent; staff always see them.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct QuizAttempt {
    pub id: String,
    pub quiz_id: String,
    pub quiz_title: String,
    pub class_id: String,
    pub student_id: String,
    pub student_name: String,
    pub attempt_number: i64,
    /// `in_progress`, `submitted`, `expired` or `voided`
    /// (voided by a proctor reassign, feature 93).
    pub status: String,
    pub duration_minutes: i64,
    pub started_at: String,
    /// Effective deadline: `startedAt` + duration plus all
    /// paused time (feature 93); submitting is accepted for
    /// a short grace period after it.
    pub deadline_at: String,
    /// True while a proctor pause holds this attempt: the
    /// student cannot submit and the deadline is frozen.
    pub is_paused: bool,
    /// When the current pause started; null unless paused.
    pub paused_at: Option<String>,
    /// Completed pause time already folded into the
    /// effective deadline, in seconds.
    pub paused_total_seconds: i64,
    /// Proctor's pause reason; null unless paused with one.
    pub pause_reason: Option<String>,
    /// When a proctor voided this attempt to grant a fresh
    /// one (reassign); null unless `status` is `voided`.
    pub voided_at: Option<String>,
    /// Proctor's reassign reason; null unless voided.
    pub void_reason: Option<String>,
    /// Proctor's force-submit reason; null unless this
    /// submitted attempt was force-submitted.
    pub force_submit_reason: Option<String>,
    pub submitted_at: Option<String>,
    pub score: Option<f64>,
    pub max_score: f64,
    pub correct_count: Option<i64>,
    pub total_questions: i64,
    /// Submitted after the nominal deadline but inside the
    /// grace period; the score still counts.
    pub submitted_late: bool,
    /// Seconds past the nominal deadline at submit time;
    /// null unless `submittedLate`.
    pub late_seconds: Option<i64>,
    /// Integrity events logged on this attempt (client
    /// signals plus server late-submission records).
    pub integrity_event_count: i64,
    /// `tab_hidden` events: how often the student left the
    /// exam tab while the attempt was in progress.
    pub tab_switch_count: i64,
    pub show_answers_after: bool,
    pub questions: Vec<PaperQuestion>,
}

/// One row of the staff attempt list for a quiz.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct QuizAttemptSummary {
    pub id: String,
    pub student_id: String,
    pub student_name: String,
    pub attempt_number: i64,
    pub status: String,
    /// True while a proctor pause holds this attempt.
    pub is_paused: bool,
    pub paused_at: Option<String>,
    pub paused_total_seconds: i64,
    /// Effective deadline including paused time.
    pub deadline_at: String,
    pub started_at: String,
    pub submitted_at: Option<String>,
    pub score: Option<f64>,
    pub max_score: f64,
    pub correct_count: Option<i64>,
    pub total_questions: i64,
    /// Submitted after the nominal deadline but inside the
    /// grace period.
    pub submitted_late: bool,
    /// Integrity events logged on this attempt.
    pub integrity_event_count: i64,
    /// `tab_hidden` events on this attempt.
    pub tab_switch_count: i64,
}

/// One integrity event on an attempt: a client-reported
/// signal while the attempt was in progress, or a
/// server-recorded late submission. `occurredAt` is the
/// server receipt time; client clocks are not trusted.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct QuizAttemptEvent {
    pub id: String,
    pub attempt_id: String,
    /// `tab_hidden`, `window_blur`, `fullscreen_exit`,
    /// `copy_attempt`, `paste_attempt`, `late_submission` or
    /// `late_submission_rejected`.
    pub event_type: String,
    /// `client` or `server`.
    pub source: String,
    pub detail: Option<String>,
    pub occurred_at: String,
}

/// Report one integrity signal on the caller's own
/// in-progress attempt. Only the five client event types are
/// accepted; late-submission events are server-recorded.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportAttemptEventRequest {
    pub event_type: String,
    /// Optional context, at most 500 characters.
    pub detail: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct AttemptEventsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// One submitted answer. Choice questions answer with option
/// ids, short-answer questions with free text; a question
/// missing from the list counts as unanswered (wrong).
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AttemptAnswer {
    pub question_id: String,
    #[serde(default)]
    pub selected_option_ids: Vec<String>,
    pub answer_text: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubmitAttemptRequest {
    #[serde(default)]
    pub answers: Vec<AttemptAnswer>,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct AttemptsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub status: Option<String>,
}

// ---------------------------------------------------------------------
// Paper snapshot, validation, generation and grading (pure logic)
// ---------------------------------------------------------------------

/// One question as stored in an attempt's paper snapshot,
/// answer key included. This shape is internal: student
/// payloads are built from it by scrubbing the key fields.
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SnapshotQuestion {
    pub(crate) question_id: String,
    pub(crate) difficulty: String,
    pub(crate) question_type: String,
    pub(crate) topic: Option<String>,
    pub(crate) content: String,
    pub(crate) options: Vec<QuestionOption>,
    pub(crate) correct_option_ids: Vec<String>,
    pub(crate) accepted_answers: Vec<String>,
    pub(crate) explanation: Option<String>,
    pub(crate) points: f64,
}

/// A validated bank question ready to store.
struct ValidatedQuestion {
    topic: Option<String>,
    difficulty: String,
    question_type: String,
    content: String,
    options: Vec<QuestionOption>,
    correct_option_ids: Vec<String>,
    accepted_answers: Vec<String>,
    explanation: Option<String>,
    points: f64,
    status: String,
}

pub(crate) fn round_two_decimals(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

pub(crate) fn trimmed_optional(
    raw: Option<&str>,
    max_chars: usize,
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) if value.chars().count() <= max_chars => Ok(Some(value.to_string())),
        Some(_) => Err(ApiError::validation(field)),
    }
}

fn validate_question(request: &QuestionRequest) -> Result<ValidatedQuestion, ApiError> {
    if !DIFFICULTIES.contains(&request.difficulty.as_str()) {
        return Err(ApiError::validation(
            "difficulty must be EASY, MEDIUM or HARD.",
        ));
    }
    if !QUESTION_TYPES.contains(&request.question_type.as_str()) {
        return Err(ApiError::validation(
            "questionType must be SINGLE_CHOICE, MULTIPLE_CHOICE, TRUE_FALSE or SHORT_ANSWER.",
        ));
    }
    let content = request.content.trim();
    if content.is_empty() || content.chars().count() > MAX_CONTENT_CHARS {
        return Err(ApiError::validation(
            "content must be between 1 and 5000 characters.",
        ));
    }
    let topic = trimmed_optional(
        request.topic.as_deref(),
        MAX_TOPIC_CHARS,
        "topic must be at most 120 characters.",
    )?;
    let explanation = trimmed_optional(
        request.explanation.as_deref(),
        MAX_CONTENT_CHARS,
        "explanation must be at most 5000 characters.",
    )?;
    let points = request.points.unwrap_or(1.0);
    if !points.is_finite() || points <= 0.0 || points > MAX_QUESTION_POINTS {
        return Err(ApiError::validation(
            "points must be greater than 0 and at most 100.",
        ));
    }
    let status = request.status.as_deref().unwrap_or("active");
    if !["active", "archived"].contains(&status) {
        return Err(ApiError::validation("status must be active or archived."));
    }

    let mut options = Vec::new();
    let mut correct_option_ids = Vec::new();
    let mut accepted_answers = Vec::new();
    if request.question_type == "SHORT_ANSWER" {
        if !request.options.is_empty() || !request.correct_option_ids.is_empty() {
            return Err(ApiError::validation(
                "SHORT_ANSWER questions carry acceptedAnswers, not options.",
            ));
        }
        for raw in &request.accepted_answers {
            let answer = raw.trim();
            if answer.is_empty() || answer.chars().count() > MAX_ACCEPTED_ANSWER_CHARS {
                return Err(ApiError::validation(
                    "each accepted answer must be between 1 and 200 characters.",
                ));
            }
            if !accepted_answers.iter().any(|existing: &String| {
                normalize_short_answer(existing) == normalize_short_answer(answer)
            }) {
                accepted_answers.push(answer.to_string());
            }
        }
        if accepted_answers.is_empty() || accepted_answers.len() > MAX_ACCEPTED_ANSWERS {
            return Err(ApiError::validation(
                "SHORT_ANSWER questions need between 1 and 20 accepted answers.",
            ));
        }
    } else {
        if !request.accepted_answers.is_empty() {
            return Err(ApiError::validation(
                "choice questions carry options, not acceptedAnswers.",
            ));
        }
        let expected = if request.question_type == "TRUE_FALSE" {
            2
        } else {
            0
        };
        if request.options.len() < MIN_CHOICE_OPTIONS
            || request.options.len() > MAX_CHOICE_OPTIONS
            || (expected > 0 && request.options.len() != expected)
        {
            return Err(ApiError::validation(
                "choice questions need 2-8 options, exactly 2 for TRUE_FALSE.",
            ));
        }
        for option in &request.options {
            let id = option.id.trim();
            let label = option.label.trim();
            if id.is_empty()
                || id.chars().count() > 40
                || !id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                || label.is_empty()
                || label.chars().count() > MAX_OPTION_LABEL_CHARS
            {
                return Err(ApiError::validation(
                    "each option needs an id of letters, digits, '-' or '_' (at most 40 characters) and a label of 1-1000 characters.",
                ));
            }
            if options
                .iter()
                .any(|existing: &QuestionOption| existing.id == id)
            {
                return Err(ApiError::validation("option ids must be unique."));
            }
            let normalized_label = label.to_lowercase();
            if options
                .iter()
                .any(|existing: &QuestionOption| existing.label.to_lowercase() == normalized_label)
            {
                return Err(ApiError::validation("option labels must be unique."));
            }
            options.push(QuestionOption {
                id: id.to_string(),
                label: label.to_string(),
            });
        }
        for raw in &request.correct_option_ids {
            let id = raw.trim();
            if !options.iter().any(|option| option.id == id) {
                return Err(ApiError::validation(
                    "correctOptionIds must reference the question options.",
                ));
            }
            if !correct_option_ids
                .iter()
                .any(|existing: &String| existing == id)
            {
                correct_option_ids.push(id.to_string());
            }
        }
        let exact_one = request.question_type != "MULTIPLE_CHOICE";
        if correct_option_ids.is_empty() || (exact_one && correct_option_ids.len() != 1) {
            return Err(ApiError::validation(
                "SINGLE_CHOICE and TRUE_FALSE need exactly one correct option; MULTIPLE_CHOICE needs at least one.",
            ));
        }
        if request.question_type == "MULTIPLE_CHOICE" && correct_option_ids.len() == options.len() {
            return Err(ApiError::validation(
                "MULTIPLE_CHOICE cannot mark every option correct.",
            ));
        }
    }

    Ok(ValidatedQuestion {
        topic,
        difficulty: request.difficulty.clone(),
        question_type: request.question_type.clone(),
        content: content.to_string(),
        options,
        correct_option_ids,
        accepted_answers,
        explanation,
        points: round_two_decimals(points),
        status: status.to_string(),
    })
}

/// Normalizes a short answer for comparison: trim, case-fold
/// and collapse internal whitespace, so `  Hà   Nội ` matches
/// `hà nội`. Diacritics stay significant.
fn normalize_short_answer(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// `SplitMix64`: a tiny deterministic PRNG. Production seeds it
/// from the OS random source; tests seed it directly, which
/// keeps generation reproducible under test without pulling a
/// shuffle API whose shape changes between `rand` releases.
pub(crate) struct PaperRng(pub(crate) u64);

impl PaperRng {
    pub(crate) fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform index in `0..bound` by rejection sampling, so
    /// the shuffle has no modulo bias.
    pub(crate) fn below(&mut self, bound: usize) -> usize {
        let bound_u64 = u64::try_from(bound).unwrap_or(1).max(1);
        let zone = u64::MAX - (u64::MAX % bound_u64);
        loop {
            let value = self.next_u64();
            if value < zone {
                return usize::try_from(value % bound_u64).unwrap_or(0);
            }
        }
    }

    pub(crate) fn shuffle<T>(&mut self, items: &mut [T]) {
        for index in (1..items.len()).rev() {
            let swap_with = self.below(index + 1);
            items.swap(index, swap_with);
        }
    }
}

pub(crate) fn production_rng() -> PaperRng {
    let mut bytes = [0u8; 8];
    rand::fill(&mut bytes);
    PaperRng(u64::from_le_bytes(bytes))
}

/// One difficulty the bank cannot cover, for the
/// `QUIZ_QUESTION_BANK_INSUFFICIENT` error details.
#[derive(Debug)]
pub(crate) struct Shortage {
    difficulty: &'static str,
    requested: i64,
    available: i64,
}

/// Draws one paper from the bank candidates: exactly the
/// configured count per difficulty, without replacement, then
/// shuffles the question order and each question's options.
/// Returns every shortage instead of a partial paper when the
/// bank cannot cover the mix.
pub(crate) fn generate_paper(
    candidates: &[SnapshotQuestion],
    easy_count: i64,
    medium_count: i64,
    hard_count: i64,
    rng: &mut PaperRng,
) -> Result<Vec<SnapshotQuestion>, Vec<Shortage>> {
    let wanted = [
        ("EASY", easy_count),
        ("MEDIUM", medium_count),
        ("HARD", hard_count),
    ];
    let mut shortages = Vec::new();
    let mut paper = Vec::new();
    for (difficulty, count) in wanted {
        let mut pool: Vec<SnapshotQuestion> = candidates
            .iter()
            .filter(|question| question.difficulty == difficulty)
            .cloned()
            .collect();
        let available = i64::try_from(pool.len()).unwrap_or(i64::MAX);
        if available < count {
            shortages.push(Shortage {
                difficulty,
                requested: count,
                available,
            });
            continue;
        }
        rng.shuffle(&mut pool);
        let take = usize::try_from(count).unwrap_or(0);
        paper.extend(pool.into_iter().take(take));
    }
    if !shortages.is_empty() {
        return Err(shortages);
    }
    rng.shuffle(&mut paper);
    for question in &mut paper {
        rng.shuffle(&mut question.options);
    }
    Ok(paper)
}

pub(crate) fn insufficient_error(shortages: &[Shortage]) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "QUIZ_QUESTION_BANK_INSUFFICIENT",
        "The question bank does not hold enough active questions for this quiz mix.",
    );
    error.details = Some(serde_json::json!({
        "shortages": shortages
            .iter()
            .map(|shortage| serde_json::json!({
                "difficulty": shortage.difficulty,
                "requested": shortage.requested,
                "available": shortage.available,
            }))
            .collect::<Vec<_>>(),
    }));
    error
}

/// Grades one answer against the snapshot key. Choice
/// questions need the exact correct set (no partial credit);
/// short answers match any accepted answer after
/// normalization. A missing answer is wrong.
pub(crate) fn grade_answer(question: &SnapshotQuestion, answer: Option<&AttemptAnswer>) -> bool {
    let Some(answer) = answer else {
        return false;
    };
    if question.question_type == "SHORT_ANSWER" {
        let Some(text) = answer.answer_text.as_deref() else {
            return false;
        };
        let normalized = normalize_short_answer(text);
        !normalized.is_empty()
            && question
                .accepted_answers
                .iter()
                .any(|accepted| normalize_short_answer(accepted) == normalized)
    } else {
        let mut selected: Vec<&str> = answer
            .selected_option_ids
            .iter()
            .map(|id| id.trim())
            .filter(|id| !id.is_empty())
            .collect();
        selected.sort_unstable();
        selected.dedup();
        let mut correct: Vec<&str> = question
            .correct_option_ids
            .iter()
            .map(String::as_str)
            .collect();
        correct.sort_unstable();
        selected == correct
    }
}

/// Grades a whole paper against the snapshot key: the one
/// grading rule shared by a student submit and a proctor
/// force-submit (feature 93), so a forced score can never
/// drift from a submitted one. Answers for questions
/// outside the paper are ignored here; the student submit
/// path rejects them before grading. Returns the rounded
/// score and the correct count.
pub(crate) fn grade_paper(paper: &[SnapshotQuestion], answers: &[AttemptAnswer]) -> (f64, i64) {
    let mut score = 0.0;
    let mut correct_count: i64 = 0;
    for question in paper {
        let answer = answers
            .iter()
            .find(|answer| answer.question_id == question.question_id);
        if grade_answer(question, answer) {
            score += question.points;
            correct_count += 1;
        }
    }
    (round_two_decimals(score), correct_count)
}

/// Validates the difficulty mix shared by create and update.
fn validate_mix(easy: i64, medium: i64, hard: i64) -> Result<(), ApiError> {
    let total = easy + medium + hard;
    if easy < 0
        || medium < 0
        || hard < 0
        || easy > MAX_QUESTIONS_PER_QUIZ
        || medium > MAX_QUESTIONS_PER_QUIZ
        || hard > MAX_QUESTIONS_PER_QUIZ
        || !(1..=MAX_QUESTIONS_PER_QUIZ).contains(&total)
    {
        return Err(ApiError::validation(
            "easyCount, mediumCount and hardCount must each be 0-200 and total 1-200 questions.",
        ));
    }
    Ok(())
}

/// Shape- and range-checks an RFC 3339 timestamp before it is
/// bound as `timestamptz`, so a malformed value answers
/// `VALIDATION_FAILED` instead of a database error.
fn validate_timestamp(raw: &str, field: &'static str) -> Result<String, ApiError> {
    let value = raw.trim();
    let bytes = value.as_bytes();
    let digit = |index: usize| bytes.get(index).is_some_and(u8::is_ascii_digit);
    let shape_ok = value.len() >= 20
        && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
            .iter()
            .all(|index| digit(*index))
        && bytes.get(4) == Some(&b'-')
        && bytes.get(7) == Some(&b'-')
        && bytes.get(10) == Some(&b'T')
        && bytes.get(13) == Some(&b':')
        && bytes.get(16) == Some(&b':');
    if !shape_ok {
        return Err(ApiError::validation(field));
    }
    let part = |from: usize, to: usize| -> i64 { value[from..to].parse().unwrap_or(-1) };
    let (month, day, hour, minute, second) = (
        part(5, 7),
        part(8, 10),
        part(11, 13),
        part(14, 16),
        part(17, 19),
    );
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return Err(ApiError::validation(field));
    }
    Ok(value.to_string())
}

fn validate_optional_timestamp(
    raw: Option<&str>,
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) => validate_timestamp(value, field).map(Some),
    }
}

// ---------------------------------------------------------------------
// Scope helpers
// ---------------------------------------------------------------------

fn bank_question_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "BANK_QUESTION_NOT_FOUND",
        "Question bank entry not found.",
    )
}

pub(crate) fn quiz_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "QUIZ_NOT_FOUND", "Quiz not found.")
}

pub(crate) fn attempt_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "QUIZ_ATTEMPT_NOT_FOUND",
        "Quiz attempt not found.",
    )
}

/// Requires the given permission, a center scope and one of
/// the matrix roles; returns caller, center id and role codes.
pub(crate) async fn require_exams(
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

const QUESTION_COLUMNS: &str = "q.id::text AS id, q.subject_id::text AS subject_id, \
     s.name AS subject_name, q.topic, q.difficulty, q.question_type, \
     q.content, q.options::text AS options, \
     q.correct_option_ids::text AS correct_option_ids, \
     q.accepted_answers::text AS accepted_answers, q.explanation, \
     q.points::float8 AS points, q.status, \
     q.folder_id::text AS folder_id, \
     (SELECT COALESCE(json_agg(json_build_object( \
          'id', t.id::text, 'name', t.name) \
          ORDER BY lower(t.name)), '[]'::json)::text \
       FROM question_tag_links l \
       JOIN bank_tags t ON t.id = l.tag_id \
       WHERE l.question_id = q.id AND l.deleted_at IS NULL \
         AND t.deleted_at IS NULL) AS tags, \
     q.created_by::text AS created_by, \
     q.created_at::text AS created_at, q.updated_at::text AS updated_at";

fn question_from_row(
    row: &sqlx::postgres::PgRow,
    caller_id: &str,
) -> Result<BankQuestion, ApiError> {
    let created_by: Option<String> = row.try_get("created_by")?;
    Ok(BankQuestion {
        id: row.try_get("id")?,
        subject_id: row.try_get("subject_id")?,
        subject_name: row.try_get("subject_name")?,
        topic: row.try_get("topic")?,
        difficulty: row.try_get("difficulty")?,
        question_type: row.try_get("question_type")?,
        content: row.try_get("content")?,
        options: serde_json::from_str(&row.try_get::<String, _>("options")?)
            .map_err(|_| ApiError::internal())?,
        correct_option_ids: serde_json::from_str(&row.try_get::<String, _>("correct_option_ids")?)
            .map_err(|_| ApiError::internal())?,
        accepted_answers: serde_json::from_str(&row.try_get::<String, _>("accepted_answers")?)
            .map_err(|_| ApiError::internal())?,
        explanation: row.try_get("explanation")?,
        points: row.try_get("points")?,
        status: row.try_get("status")?,
        folder_id: row.try_get("folder_id")?,
        tags: serde_json::from_str(&row.try_get::<String, _>("tags")?)
            .map_err(|_| ApiError::internal())?,
        mine: created_by.as_deref() == Some(caller_id),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_question(
    state: &AppState,
    center_id: &str,
    question_id: &str,
    caller_id: &str,
) -> Result<BankQuestion, ApiError> {
    if uuid::Uuid::parse_str(question_id).is_err() {
        return Err(bank_question_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {QUESTION_COLUMNS} FROM question_bank_questions q \
         JOIN subjects s ON s.id = q.subject_id \
         WHERE q.id = $1::uuid AND q.center_id = $2::uuid \
           AND q.deleted_at IS NULL"
    )))
    .bind(question_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => question_from_row(&row, caller_id),
        None => Err(bank_question_not_found()),
    }
}

/// Write scope for one bank question: the academic manager for
/// the whole center, a teacher/examiner only for their own
/// questions, or a colleague holding an `edit` share on the
/// question or its folder (feature 95). Outside scope answers
/// not-found.
async fn ensure_question_write_scope(
    state: &AppState,
    center_id: &str,
    caller_id: &str,
    question: &BankQuestion,
    roles: &[String],
) -> Result<(), ApiError> {
    if has_role(roles, &["ACADEMIC_MANAGER"]) || question.mine {
        return Ok(());
    }
    if has_share_access(
        state,
        center_id,
        caller_id,
        "question",
        &question.id,
        question.folder_id.as_deref(),
        "edit",
    )
    .await?
    {
        return Ok(());
    }
    Err(bank_question_not_found())
}

/// Quiz fields every endpoint scopes on, loaded once.
struct QuizScope {
    quiz: Quiz,
    class_teacher_id: Option<String>,
    enrolled: bool,
    is_open_now: bool,
}

const QUIZ_COLUMNS: &str = "z.id::text AS id, z.class_id::text AS class_id, \
     c.code AS class_code, c.name AS class_name, \
     c.teacher_id::text AS class_teacher_id, \
     z.subject_id::text AS subject_id, s.name AS subject_name, \
     z.title, z.description, z.quiz_kind, z.duration_minutes, \
     z.easy_count, z.medium_count, z.hard_count, z.max_attempts, \
     z.gradebook_weight::float8 AS gradebook_weight, \
     z.show_answers_after, z.status, \
     z.opens_at::text AS opens_at, z.closes_at::text AS closes_at, \
     (SELECT count(*) FROM quiz_attempts a \
       WHERE a.quiz_id = z.id AND a.deleted_at IS NULL) \
       AS attempt_count, \
     (SELECT count(*) FROM quiz_attempts a \
       WHERE a.quiz_id = z.id AND a.student_id = $3::uuid \
         AND a.deleted_at IS NULL AND a.status <> 'voided') \
       AS my_attempt_count, \
     EXISTS (SELECT 1 FROM enrollments e \
       WHERE e.class_id = z.class_id AND e.student_id = $3::uuid \
         AND e.status = 'active' AND e.deleted_at IS NULL) \
       AS enrolled, \
     (z.status = 'published' \
       AND (z.opens_at IS NULL OR z.opens_at <= now()) \
       AND (z.closes_at IS NULL OR z.closes_at > now())) \
       AS is_open_now, \
     z.folder_id::text AS folder_id, \
     (SELECT COALESCE(json_agg(json_build_object( \
          'id', t.id::text, 'name', t.name) \
          ORDER BY lower(t.name)), '[]'::json)::text \
       FROM quiz_tag_links l \
       JOIN bank_tags t ON t.id = l.tag_id \
       WHERE l.quiz_id = z.id AND l.deleted_at IS NULL \
         AND t.deleted_at IS NULL) AS tags, \
     z.created_at::text AS created_at, \
     z.updated_at::text AS updated_at";

fn quiz_from_row(row: &sqlx::postgres::PgRow) -> Result<Quiz, ApiError> {
    let easy_count: i64 = row.try_get("easy_count")?;
    let medium_count: i64 = row.try_get("medium_count")?;
    let hard_count: i64 = row.try_get("hard_count")?;
    Ok(Quiz {
        id: row.try_get("id")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        subject_id: row.try_get("subject_id")?,
        subject_name: row.try_get("subject_name")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        quiz_kind: row.try_get("quiz_kind")?,
        duration_minutes: row.try_get("duration_minutes")?,
        easy_count,
        medium_count,
        hard_count,
        total_questions: easy_count + medium_count + hard_count,
        max_attempts: row.try_get("max_attempts")?,
        gradebook_weight: row.try_get("gradebook_weight")?,
        show_answers_after: row.try_get("show_answers_after")?,
        status: row.try_get("status")?,
        opens_at: row.try_get("opens_at")?,
        closes_at: row.try_get("closes_at")?,
        attempt_count: row.try_get("attempt_count")?,
        my_attempt_count: row.try_get("my_attempt_count")?,
        folder_id: row.try_get("folder_id")?,
        tags: serde_json::from_str(&row.try_get::<String, _>("tags")?)
            .map_err(|_| ApiError::internal())?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_quiz_scope(
    state: &AppState,
    center_id: &str,
    quiz_id: &str,
    caller_id: &str,
) -> Result<QuizScope, ApiError> {
    if uuid::Uuid::parse_str(quiz_id).is_err() {
        return Err(quiz_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {QUIZ_COLUMNS} FROM quizzes z \
         JOIN classes c ON c.id = z.class_id \
         JOIN subjects s ON s.id = z.subject_id \
         WHERE z.id = $1::uuid AND z.center_id = $2::uuid \
           AND z.deleted_at IS NULL AND c.deleted_at IS NULL"
    )))
    .bind(quiz_id)
    .bind(center_id)
    .bind(caller_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(quiz_not_found());
    };
    Ok(QuizScope {
        class_teacher_id: row.try_get("class_teacher_id")?,
        enrolled: row.try_get("enrolled")?,
        is_open_now: row.try_get("is_open_now")?,
        quiz: quiz_from_row(&row)?,
    })
}

/// Read scope for one quiz definition: oversight roles and the
/// examiner for the whole center, the teacher for their own
/// classes, the student for published quizzes of classes they
/// are actively enrolled in.
fn ensure_quiz_read_scope(
    scope: &QuizScope,
    caller_id: &str,
    roles: &[String],
) -> Result<(), ApiError> {
    let allowed = has_role(
        roles,
        &[
            "SUPER_ADMIN",
            "ACADEMIC_MANAGER",
            "CLASS_COORDINATOR",
            "EXAMINER",
        ],
    ) || (has_role(roles, &["TEACHER"])
        && scope.class_teacher_id.as_deref() == Some(caller_id))
        || (has_role(roles, &["STUDENT"]) && scope.enrolled && scope.quiz.status == "published");
    if allowed {
        Ok(())
    } else {
        Err(quiz_not_found())
    }
}

/// Write/generate scope: academic manager whole center,
/// teacher own class; the examiner additionally generates
/// previews (checked by the caller's role list).
/// Whether the examiner role reaches a quiz staff action:
/// generating a preview paper yes, creating/updating a quiz
/// no (that waits for subject/class assignment scope).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExaminerScope {
    Allowed,
    Denied,
}

fn ensure_quiz_staff_scope(
    scope: &QuizScope,
    caller_id: &str,
    roles: &[String],
    examiner: ExaminerScope,
) -> Result<(), ApiError> {
    let allowed = has_role(roles, &["ACADEMIC_MANAGER"])
        || (has_role(roles, &["TEACHER"]) && scope.class_teacher_id.as_deref() == Some(caller_id))
        || (examiner == ExaminerScope::Allowed && has_role(roles, &["EXAMINER"]));
    if allowed {
        Ok(())
    } else {
        Err(quiz_not_found())
    }
}

/// Loads the active bank candidates of one subject as snapshot
/// questions, in a stable order the shuffle then randomizes.
pub(crate) async fn load_candidates(
    state: &AppState,
    center_id: &str,
    subject_id: &str,
) -> Result<Vec<SnapshotQuestion>, ApiError> {
    let rows = sqlx::query(
        "SELECT id::text AS id, difficulty, question_type, topic, \
             content, options::text AS options, \
             correct_option_ids::text AS correct_option_ids, \
             accepted_answers::text AS accepted_answers, \
             explanation, points::float8 AS points \
         FROM question_bank_questions \
         WHERE center_id = $1::uuid AND subject_id = $2::uuid \
           AND status = 'active' AND deleted_at IS NULL \
         ORDER BY created_at, id",
    )
    .bind(center_id)
    .bind(subject_id)
    .fetch_all(&state.pool)
    .await?;
    let mut candidates = Vec::with_capacity(rows.len());
    for row in &rows {
        candidates.push(SnapshotQuestion {
            question_id: row.try_get("id")?,
            difficulty: row.try_get("difficulty")?,
            question_type: row.try_get("question_type")?,
            topic: row.try_get("topic")?,
            content: row.try_get("content")?,
            options: serde_json::from_str(&row.try_get::<String, _>("options")?)
                .map_err(|_| ApiError::internal())?,
            correct_option_ids: serde_json::from_str(
                &row.try_get::<String, _>("correct_option_ids")?,
            )
            .map_err(|_| ApiError::internal())?,
            accepted_answers: serde_json::from_str(&row.try_get::<String, _>("accepted_answers")?)
                .map_err(|_| ApiError::internal())?,
            explanation: row.try_get("explanation")?,
            points: row.try_get("points")?,
        });
    }
    Ok(candidates)
}

/// Whether a paper payload may carry the answer key. An enum
/// instead of a bool so a call site cannot silently flip the
/// scrubbing that keeps correct answers from students.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyReveal {
    Revealed,
    Scrubbed,
}

pub(crate) fn paper_question(
    snapshot: &SnapshotQuestion,
    reveal: KeyReveal,
    answer: Option<&AttemptAnswer>,
    correct: Option<bool>,
) -> PaperQuestion {
    let reveal_key = reveal == KeyReveal::Revealed;
    PaperQuestion {
        question_id: snapshot.question_id.clone(),
        difficulty: snapshot.difficulty.clone(),
        question_type: snapshot.question_type.clone(),
        topic: snapshot.topic.clone(),
        content: snapshot.content.clone(),
        options: snapshot.options.clone(),
        points: snapshot.points,
        correct_option_ids: reveal_key.then(|| snapshot.correct_option_ids.clone()),
        accepted_answers: reveal_key.then(|| snapshot.accepted_answers.clone()),
        explanation: if reveal_key {
            snapshot.explanation.clone()
        } else {
            None
        },
        selected_option_ids: answer.map(|answer| answer.selected_option_ids.clone()),
        answer_text: answer.and_then(|answer| answer.answer_text.clone()),
        correct,
    }
}

// ---------------------------------------------------------------------
// Question bank handlers
// ---------------------------------------------------------------------

#[utoipa::path(
    get,
    path = "/api/v1/question-bank",
    tag = "exams",
    description = "List question-bank entries of the caller's center, newest first, paginated page/perPage (default 20, max 100), filtered by subjectId, difficulty (EASY/MEDIUM/HARD), questionType, status (active/archived) and free-text q over content/topic. Answer keys are included, so this is staff-only. Requires permission questions:read (SUPER_ADMIN/ACADEMIC_MANAGER/TEACHER/EXAMINER).",
    params(QuestionsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of bank questions", body = Envelope<Vec<BankQuestion>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_questions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QuestionsQuery>,
) -> Result<Json<Envelope<Vec<BankQuestion>>>, ApiError> {
    let (caller, center_id, _roles) =
        require_exams(&state, &headers, "questions:read", &BANK_READ_ROLES).await?;
    if let Some(difficulty) = query.difficulty.as_deref() {
        if !DIFFICULTIES.contains(&difficulty) {
            return Err(ApiError::validation(
                "difficulty must be EASY, MEDIUM or HARD.",
            ));
        }
    }
    if let Some(question_type) = query.question_type.as_deref() {
        if !QUESTION_TYPES.contains(&question_type) {
            return Err(ApiError::validation(
                "questionType must be SINGLE_CHOICE, MULTIPLE_CHOICE, TRUE_FALSE or SHORT_ANSWER.",
            ));
        }
    }
    if let Some(status) = query.status.as_deref() {
        if !["active", "archived"].contains(&status) {
            return Err(ApiError::validation("status must be active or archived."));
        }
    }
    let subject_id = match query.subject_id.as_deref() {
        Some(raw) if uuid::Uuid::parse_str(raw).is_ok() => Some(raw.to_string()),
        Some(_) => {
            return Ok(Envelope::paged(
                Vec::new(),
                page_meta(1, normalize_pagination(query.page, query.per_page).1, 0),
            ));
        }
        None => None,
    };
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let uuid_filter = |raw: Option<&str>| -> Option<Option<String>> {
        match raw {
            None => Some(None),
            Some(value) if uuid::Uuid::parse_str(value).is_ok() => Some(Some(value.to_string())),
            Some(_) => None,
        }
    };
    let (Some(folder_id), Some(tag_id)) = (
        uuid_filter(query.folder_id.as_deref()),
        uuid_filter(query.tag_id.as_deref()),
    ) else {
        let (_, per_page) = normalize_pagination(query.page, query.per_page);
        return Ok(Envelope::paged(Vec::new(), page_meta(1, per_page, 0)));
    };
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM question_bank_questions q \
         WHERE q.center_id = $1::uuid AND q.deleted_at IS NULL \
           AND ($2::uuid IS NULL OR q.subject_id = $2::uuid) \
           AND ($3::text IS NULL OR q.difficulty = $3) \
           AND ($4::text IS NULL OR q.question_type = $4) \
           AND ($5::text IS NULL OR q.status = $5) \
           AND ($6::text IS NULL OR q.content ILIKE '%' || $6 || '%' \
                OR q.topic ILIKE '%' || $6 || '%') \
           AND ($7::uuid IS NULL OR q.folder_id = $7::uuid) \
           AND ($8::uuid IS NULL OR EXISTS ( \
                SELECT 1 FROM question_tag_links l \
                WHERE l.question_id = q.id AND l.tag_id = $8::uuid \
                  AND l.deleted_at IS NULL))",
    )
    .bind(&center_id)
    .bind(subject_id.as_deref())
    .bind(query.difficulty.as_deref())
    .bind(query.question_type.as_deref())
    .bind(query.status.as_deref())
    .bind(search.as_deref())
    .bind(folder_id.as_deref())
    .bind(tag_id.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {QUESTION_COLUMNS} FROM question_bank_questions q \
         JOIN subjects s ON s.id = q.subject_id \
         WHERE q.center_id = $1::uuid AND q.deleted_at IS NULL \
           AND ($2::uuid IS NULL OR q.subject_id = $2::uuid) \
           AND ($3::text IS NULL OR q.difficulty = $3) \
           AND ($4::text IS NULL OR q.question_type = $4) \
           AND ($5::text IS NULL OR q.status = $5) \
           AND ($6::text IS NULL OR q.content ILIKE '%' || $6 || '%' \
                OR q.topic ILIKE '%' || $6 || '%') \
           AND ($7::uuid IS NULL OR q.folder_id = $7::uuid) \
           AND ($8::uuid IS NULL OR EXISTS ( \
                SELECT 1 FROM question_tag_links l \
                WHERE l.question_id = q.id AND l.tag_id = $8::uuid \
                  AND l.deleted_at IS NULL)) \
         ORDER BY q.created_at DESC, q.id DESC \
         LIMIT $9 OFFSET $10"
    )))
    .bind(&center_id)
    .bind(subject_id.as_deref())
    .bind(query.difficulty.as_deref())
    .bind(query.question_type.as_deref())
    .bind(query.status.as_deref())
    .bind(search.as_deref())
    .bind(folder_id.as_deref())
    .bind(tag_id.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut questions = Vec::with_capacity(rows.len());
    for row in &rows {
        questions.push(question_from_row(row, caller.user_id())?);
    }
    Ok(Envelope::paged(questions, page_meta(page, per_page, total)))
}

#[utoipa::path(
    post,
    path = "/api/v1/question-bank",
    tag = "exams",
    description = "Add one question to the bank of a subject of the caller's center: difficulty EASY/MEDIUM/HARD, type SINGLE_CHOICE/MULTIPLE_CHOICE/TRUE_FALSE/SHORT_ANSWER, content up to 5000 characters (LaTeX/code markup allowed as text), options with stable ids and the correct option ids for choice questions (exactly one correct for single choice and true/false, at least one and not all for multiple choice), accepted answers for short answer, optional topic/explanation, points greater than 0 and at most 100 (default 1), status active (default) or archived. A subject outside the center answers SUBJECT_NOT_FOUND. Requires permission questions:create (ACADEMIC_MANAGER/TEACHER/EXAMINER).",
    request_body = QuestionRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created bank question", body = Envelope<BankQuestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_question(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<QuestionRequest>,
) -> Result<(StatusCode, Json<Envelope<BankQuestion>>), ApiError> {
    let (caller, center_id, _roles) =
        require_exams(&state, &headers, "questions:create", &BANK_WRITE_ROLES).await?;
    let validated = validate_question(&body)?;
    if uuid::Uuid::parse_str(&body.subject_id).is_err() {
        return Err(subject_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let subject_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM subjects \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL)",
    )
    .bind(&body.subject_id)
    .bind(&center_id)
    .fetch_one(&mut *tx)
    .await?;
    if !subject_exists {
        return Err(subject_not_found());
    }
    let question_id: String = sqlx::query_scalar(
        "INSERT INTO question_bank_questions \
             (center_id, subject_id, topic, difficulty, question_type, \
              content, options, correct_option_ids, accepted_answers, \
              explanation, points, status, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7::jsonb, \
                 $8::jsonb, $9::jsonb, $10, $11::numeric, $12, \
                 $13::uuid, $13::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&body.subject_id)
    .bind(validated.topic.as_deref())
    .bind(&validated.difficulty)
    .bind(&validated.question_type)
    .bind(&validated.content)
    .bind(serde_json::to_string(&validated.options).map_err(|_| ApiError::internal())?)
    .bind(serde_json::to_string(&validated.correct_option_ids).map_err(|_| ApiError::internal())?)
    .bind(serde_json::to_string(&validated.accepted_answers).map_err(|_| ApiError::internal())?)
    .bind(validated.explanation.as_deref())
    .bind(validated.points)
    .bind(&validated.status)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "question_bank.question_created",
        "question_bank_question",
        &question_id,
    )
    .await?;
    tx.commit().await?;
    let question = load_question(&state, &center_id, &question_id, caller.user_id()).await?;
    Ok((StatusCode::CREATED, Envelope::ok(question)))
}

pub(crate) fn subject_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SUBJECT_NOT_FOUND",
        "Subject not found.",
    )
}

#[utoipa::path(
    get,
    path = "/api/v1/question-bank/{id}",
    tag = "exams",
    description = "One bank question with its answer key. A question outside the caller's center answers BANK_QUESTION_NOT_FOUND. Requires permission questions:read (SUPER_ADMIN/ACADEMIC_MANAGER/TEACHER/EXAMINER).",
    params(("id" = String, Path, description = "Bank question id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Bank question", body = Envelope<BankQuestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_question(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<BankQuestion>>, ApiError> {
    let (caller, center_id, _roles) =
        require_exams(&state, &headers, "questions:read", &BANK_READ_ROLES).await?;
    let question = load_question(&state, &center_id, &id, caller.user_id()).await?;
    Ok(Envelope::ok(question))
}

#[utoipa::path(
    put,
    path = "/api/v1/question-bank/{id}",
    tag = "exams",
    description = "Fully replace one bank question (same body and validation as create; the subject may change within the center). Papers already generated keep their snapshot, so editing never changes a handed-out paper. ACADEMIC_MANAGER edits any question of the center; TEACHER/EXAMINER only their own, others answer BANK_QUESTION_NOT_FOUND. Requires permission questions:update.",
    params(("id" = String, Path, description = "Bank question id")),
    request_body = QuestionRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated bank question", body = Envelope<BankQuestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_question(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<QuestionRequest>,
) -> Result<Json<Envelope<BankQuestion>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "questions:update", &BANK_WRITE_ROLES).await?;
    let existing = load_question(&state, &center_id, &id, caller.user_id()).await?;
    ensure_question_write_scope(&state, &center_id, caller.user_id(), &existing, &roles).await?;
    let validated = validate_question(&body)?;
    if uuid::Uuid::parse_str(&body.subject_id).is_err() {
        return Err(subject_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let subject_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM subjects \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL)",
    )
    .bind(&body.subject_id)
    .bind(&center_id)
    .fetch_one(&mut *tx)
    .await?;
    if !subject_exists {
        return Err(subject_not_found());
    }
    sqlx::query(
        "UPDATE question_bank_questions SET \
             subject_id = $3::uuid, topic = $4, difficulty = $5, \
             question_type = $6, content = $7, options = $8::jsonb, \
             correct_option_ids = $9::jsonb, \
             accepted_answers = $10::jsonb, explanation = $11, \
             points = $12::numeric, status = $13, \
             updated_at = now(), updated_by = $14::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&id)
    .bind(&center_id)
    .bind(&body.subject_id)
    .bind(validated.topic.as_deref())
    .bind(&validated.difficulty)
    .bind(&validated.question_type)
    .bind(&validated.content)
    .bind(serde_json::to_string(&validated.options).map_err(|_| ApiError::internal())?)
    .bind(serde_json::to_string(&validated.correct_option_ids).map_err(|_| ApiError::internal())?)
    .bind(serde_json::to_string(&validated.accepted_answers).map_err(|_| ApiError::internal())?)
    .bind(validated.explanation.as_deref())
    .bind(validated.points)
    .bind(&validated.status)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "question_bank.question_updated",
        "question_bank_question",
        &id,
    )
    .await?;
    tx.commit().await?;
    let question = load_question(&state, &center_id, &id, caller.user_id()).await?;
    Ok(Envelope::ok(question))
}

#[utoipa::path(
    delete,
    path = "/api/v1/question-bank/{id}",
    tag = "exams",
    description = "Soft-delete one bank question; generated papers keep their snapshot. Same write scope as update (ACADEMIC_MANAGER whole center, TEACHER/EXAMINER own questions). Requires permission questions:update.",
    params(("id" = String, Path, description = "Bank question id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Deleted bank question", body = Envelope<BankQuestion>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_question(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<BankQuestion>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "questions:update", &BANK_WRITE_ROLES).await?;
    let existing = load_question(&state, &center_id, &id, caller.user_id()).await?;
    ensure_question_write_scope(&state, &center_id, caller.user_id(), &existing, &roles).await?;
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE question_bank_questions \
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
        "question_bank.question_deleted",
        "question_bank_question",
        &id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(existing))
}

// ---------------------------------------------------------------------
// Quiz definition handlers
// ---------------------------------------------------------------------

#[utoipa::path(
    get,
    path = "/api/v1/quizzes",
    tag = "exams",
    description = "List quiz definitions, newest first, paginated page/perPage (default 20, max 100), filtered by classId and status. SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/EXAMINER see the whole center, TEACHER only quizzes of classes they teach, STUDENT only published quizzes of classes they are actively enrolled in. Requires permission quizzes:read.",
    params(QuizzesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of quizzes", body = Envelope<Vec<Quiz>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_quizzes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QuizzesQuery>,
) -> Result<Json<Envelope<Vec<Quiz>>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "quizzes:read", &QUIZ_READ_ROLES).await?;
    if let Some(status) = query.status.as_deref() {
        if !QUIZ_STATUSES.contains(&status) {
            return Err(ApiError::validation(
                "status must be draft, published or closed.",
            ));
        }
    }
    let uuid_filter = |raw: Option<&str>| -> Option<Option<String>> {
        match raw {
            None => Some(None),
            Some(value) if uuid::Uuid::parse_str(value).is_ok() => Some(Some(value.to_string())),
            Some(_) => None,
        }
    };
    let (Some(class_id), Some(folder_id), Some(tag_id)) = (
        uuid_filter(query.class_id.as_deref()),
        uuid_filter(query.folder_id.as_deref()),
        uuid_filter(query.tag_id.as_deref()),
    ) else {
        let (_, per_page) = normalize_pagination(query.page, query.per_page);
        return Ok(Envelope::paged(Vec::new(), page_meta(1, per_page, 0)));
    };
    // Scope flags mirror ensure_quiz_read_scope: oversight and
    // examiner roles see the center, a teacher only their
    // classes, a student only published quizzes of enrolled
    // classes. A caller holding several roles gets the union.
    let whole_center = has_role(
        &roles,
        &[
            "SUPER_ADMIN",
            "ACADEMIC_MANAGER",
            "CLASS_COORDINATOR",
            "EXAMINER",
        ],
    );
    let teacher_scope = has_role(&roles, &["TEACHER"]);
    let student_scope = has_role(&roles, &["STUDENT"]);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope_sql = "($4 OR ($5 AND c.teacher_id = $3::uuid) \
         OR ($6 AND z.status = 'published' AND EXISTS ( \
             SELECT 1 FROM enrollments e \
             WHERE e.class_id = z.class_id \
               AND e.student_id = $3::uuid \
               AND e.status = 'active' AND e.deleted_at IS NULL)) \
         OR (($5 OR $10) AND EXISTS ( \
             SELECT 1 FROM bank_shares sh \
             WHERE sh.center_id = z.center_id \
               AND sh.shared_with_user_id = $3::uuid \
               AND sh.deleted_at IS NULL \
               AND ((sh.target_type = 'quiz' \
                     AND sh.target_id = z.id) \
                    OR (z.folder_id IS NOT NULL \
                        AND sh.target_type = 'folder' \
                        AND sh.target_id = z.folder_id)))))";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM quizzes z \
         JOIN classes c ON c.id = z.class_id \
         WHERE z.center_id = $1::uuid AND z.deleted_at IS NULL \
           AND c.deleted_at IS NULL \
           AND ($2::uuid IS NULL OR z.class_id = $2::uuid) \
           AND {scope_sql} \
           AND ($7::text IS NULL OR z.status = $7) \
           AND ($8::uuid IS NULL OR z.folder_id = $8::uuid) \
           AND ($9::uuid IS NULL OR EXISTS ( \
                SELECT 1 FROM quiz_tag_links l \
                WHERE l.quiz_id = z.id AND l.tag_id = $9::uuid \
                  AND l.deleted_at IS NULL))"
    )))
    .bind(&center_id)
    .bind(class_id.as_deref())
    .bind(caller.user_id())
    .bind(whole_center)
    .bind(teacher_scope)
    .bind(student_scope)
    .bind(query.status.as_deref())
    .bind(folder_id.as_deref())
    .bind(tag_id.as_deref())
    .bind(has_role(&roles, &["EXAMINER"]))
    .fetch_one(&state.pool)
    .await?;
    // QUIZ_COLUMNS references the caller as $3; the bind order
    // below keeps that position.
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {QUIZ_COLUMNS} FROM quizzes z \
         JOIN classes c ON c.id = z.class_id \
         JOIN subjects s ON s.id = z.subject_id \
         WHERE z.center_id = $1::uuid AND z.deleted_at IS NULL \
           AND c.deleted_at IS NULL \
           AND ($2::uuid IS NULL OR z.class_id = $2::uuid) \
           AND {scope_sql} \
           AND ($7::text IS NULL OR z.status = $7) \
           AND ($8::uuid IS NULL OR z.folder_id = $8::uuid) \
           AND ($9::uuid IS NULL OR EXISTS ( \
                SELECT 1 FROM quiz_tag_links l \
                WHERE l.quiz_id = z.id AND l.tag_id = $9::uuid \
                  AND l.deleted_at IS NULL)) \
         ORDER BY z.created_at DESC, z.id DESC \
         LIMIT $11 OFFSET $12"
    )))
    .bind(&center_id)
    .bind(class_id.as_deref())
    .bind(caller.user_id())
    .bind(whole_center)
    .bind(teacher_scope)
    .bind(student_scope)
    .bind(query.status.as_deref())
    .bind(folder_id.as_deref())
    .bind(tag_id.as_deref())
    .bind(has_role(&roles, &["EXAMINER"]))
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut quizzes = Vec::with_capacity(rows.len());
    for row in &rows {
        quizzes.push(quiz_from_row(row)?);
    }
    Ok(Envelope::paged(quizzes, page_meta(page, per_page, total)))
}

struct ValidatedQuiz {
    title: String,
    description: Option<String>,
    quiz_kind: String,
    duration_minutes: i64,
    easy_count: i64,
    medium_count: i64,
    hard_count: i64,
    max_attempts: i64,
    gradebook_weight: f64,
    show_answers_after: bool,
    status: String,
    opens_at: Option<String>,
    closes_at: Option<String>,
}

/// Raw quiz fields from a create body or a merged update,
/// validated together so both paths enforce identical rules.
/// `status_scope` distinguishes creating (draft/published
/// only) from updating (closed allowed).
struct QuizFieldsInput<'a> {
    title: &'a str,
    description: Option<&'a str>,
    quiz_kind: Option<&'a str>,
    duration_minutes: Option<i64>,
    easy_count: i64,
    medium_count: i64,
    hard_count: i64,
    max_attempts: Option<i64>,
    gradebook_weight: Option<f64>,
    show_answers_after: bool,
    status: Option<&'a str>,
    opens_at: Option<&'a str>,
    closes_at: Option<&'a str>,
    status_scope: QuizStatusScope,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuizStatusScope {
    Create,
    Update,
}

fn validate_quiz_fields(input: &QuizFieldsInput<'_>) -> Result<ValidatedQuiz, ApiError> {
    let QuizFieldsInput {
        title,
        description,
        quiz_kind,
        duration_minutes,
        easy_count,
        medium_count,
        hard_count,
        max_attempts,
        gradebook_weight,
        show_answers_after,
        status,
        opens_at,
        closes_at,
        status_scope,
    } = *input;
    let title = title.trim();
    if title.is_empty() || title.chars().count() > MAX_QUIZ_TITLE_CHARS {
        return Err(ApiError::validation(
            "title must be between 1 and 200 characters.",
        ));
    }
    let description = trimmed_optional(
        description,
        MAX_QUIZ_DESCRIPTION_CHARS,
        "description must be at most 2000 characters.",
    )?;
    let quiz_kind = quiz_kind.unwrap_or("quick");
    if !QUIZ_KINDS.contains(&quiz_kind) {
        return Err(ApiError::validation(
            "quizKind must be quick, midterm or final_module.",
        ));
    }
    let duration_minutes = duration_minutes.unwrap_or(15);
    if !(MIN_DURATION_MINUTES..=MAX_DURATION_MINUTES).contains(&duration_minutes) {
        return Err(ApiError::validation(
            "durationMinutes must be between 1 and 600.",
        ));
    }
    validate_mix(easy_count, medium_count, hard_count)?;
    let max_attempts = max_attempts.unwrap_or(1);
    if !(1..=MAX_ATTEMPTS_LIMIT).contains(&max_attempts) {
        return Err(ApiError::validation(
            "maxAttempts must be between 1 and 10.",
        ));
    }
    let gradebook_weight = gradebook_weight.unwrap_or(1.0);
    if !gradebook_weight.is_finite()
        || gradebook_weight <= 0.0
        || gradebook_weight > MAX_GRADEBOOK_WEIGHT
    {
        return Err(ApiError::validation(
            "gradebookWeight must be greater than 0 and at most 100.",
        ));
    }
    let status = status.unwrap_or("draft");
    let allowed: &[&str] = if status_scope == QuizStatusScope::Update {
        &QUIZ_STATUSES
    } else {
        &["draft", "published"]
    };
    if !allowed.contains(&status) {
        return Err(ApiError::validation(
            "status must be draft or published when creating a quiz.",
        ));
    }
    let opens_at = validate_optional_timestamp(opens_at, "opensAt must be an RFC 3339 timestamp.")?;
    let closes_at =
        validate_optional_timestamp(closes_at, "closesAt must be an RFC 3339 timestamp.")?;
    Ok(ValidatedQuiz {
        title: title.to_string(),
        description,
        quiz_kind: quiz_kind.to_string(),
        duration_minutes,
        easy_count,
        medium_count,
        hard_count,
        max_attempts,
        gradebook_weight: round_two_decimals(gradebook_weight),
        show_answers_after,
        status: status.to_string(),
        opens_at,
        closes_at,
    })
}

async fn ensure_window_order(
    state: &AppState,
    opens_at: Option<&str>,
    closes_at: Option<&str>,
) -> Result<(), ApiError> {
    if let (Some(opens), Some(closes)) = (opens_at, closes_at) {
        let ordered: bool = sqlx::query_scalar("SELECT $1::timestamptz < $2::timestamptz")
            .bind(opens)
            .bind(closes)
            .fetch_one(&state.pool)
            .await?;
        if !ordered {
            return Err(ApiError::validation("closesAt must be after opensAt."));
        }
    }
    Ok(())
}

#[utoipa::path(
    post,
    path = "/api/v1/quizzes",
    tag = "exams",
    description = "Create a quiz definition for one class: title, kind quick/midterm/final_module, durationMinutes 1-600 (default 15), easyCount/mediumCount/hardCount drawn from the bank of the class course's subject (each 0-200, total 1-200), maxAttempts 1-10 (default 1), gradebookWeight coefficient for the weighted class gradebook (greater than 0, at most 100, default 1), showAnswersAfter, status draft (default) or published, optional opensAt/closesAt RFC 3339 window. The subject is derived from the class course. ACADEMIC_MANAGER creates for any class of the center, TEACHER only classes they teach; a class outside scope answers CLASS_NOT_FOUND. Requires permission quizzes:create.",
    request_body = CreateQuizRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created quiz", body = Envelope<Quiz>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_quiz(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateQuizRequest>,
) -> Result<(StatusCode, Json<Envelope<Quiz>>), ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "quizzes:create", &QUIZ_WRITE_ROLES).await?;
    let validated = validate_quiz_fields(&QuizFieldsInput {
        title: &body.title,
        description: body.description.as_deref(),
        quiz_kind: body.quiz_kind.as_deref(),
        duration_minutes: body.duration_minutes,
        easy_count: body.easy_count,
        medium_count: body.medium_count,
        hard_count: body.hard_count,
        max_attempts: body.max_attempts,
        gradebook_weight: body.gradebook_weight,
        show_answers_after: body.show_answers_after,
        status: body.status.as_deref(),
        opens_at: body.opens_at.as_deref(),
        closes_at: body.closes_at.as_deref(),
        status_scope: QuizStatusScope::Create,
    })?;
    ensure_window_order(
        &state,
        validated.opens_at.as_deref(),
        validated.closes_at.as_deref(),
    )
    .await?;
    if uuid::Uuid::parse_str(&body.class_id).is_err() {
        return Err(class_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let class_row = sqlx::query(
        "SELECT c.teacher_id::text AS teacher_id, \
             co.subject_id::text AS subject_id, c.status \
         FROM classes c JOIN courses co ON co.id = c.course_id \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL AND co.deleted_at IS NULL",
    )
    .bind(&body.class_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(class_row) = class_row else {
        return Err(class_not_found());
    };
    let class_teacher_id: Option<String> = class_row.try_get("teacher_id")?;
    if !has_role(&roles, &["ACADEMIC_MANAGER"])
        && class_teacher_id.as_deref() != Some(caller.user_id())
    {
        return Err(class_not_found());
    }
    if class_row.try_get::<String, _>("status")? == "cancelled" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "INVALID_STATE_TRANSITION",
            "A cancelled class cannot receive a new quiz.",
        ));
    }
    let subject_id: String = class_row.try_get("subject_id")?;
    let quiz_id: String = sqlx::query_scalar(
        "INSERT INTO quizzes \
             (center_id, class_id, subject_id, title, description, \
              quiz_kind, duration_minutes, easy_count, medium_count, \
              hard_count, max_attempts, gradebook_weight, \
              show_answers_after, status, \
              opens_at, closes_at, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, $7, $8, \
                 $9, $10, $11, $12::numeric, $13, $14, \
                 $15::timestamptz, $16::timestamptz, \
                 $17::uuid, $17::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&body.class_id)
    .bind(&subject_id)
    .bind(&validated.title)
    .bind(validated.description.as_deref())
    .bind(&validated.quiz_kind)
    .bind(validated.duration_minutes)
    .bind(validated.easy_count)
    .bind(validated.medium_count)
    .bind(validated.hard_count)
    .bind(validated.max_attempts)
    .bind(validated.gradebook_weight)
    .bind(validated.show_answers_after)
    .bind(&validated.status)
    .bind(validated.opens_at.as_deref())
    .bind(validated.closes_at.as_deref())
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "quiz.created",
        "quiz",
        &quiz_id,
    )
    .await?;
    tx.commit().await?;
    let scope = load_quiz_scope(&state, &center_id, &quiz_id, caller.user_id()).await?;
    Ok((StatusCode::CREATED, Envelope::ok(scope.quiz)))
}

pub(crate) fn class_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "CLASS_NOT_FOUND", "Class not found.")
}

#[utoipa::path(
    get,
    path = "/api/v1/quizzes/{id}",
    tag = "exams",
    description = "One quiz definition, scoped like the list (oversight/examiner whole center, teacher own classes, student published quizzes of enrolled classes); outside scope answers QUIZ_NOT_FOUND. Requires permission quizzes:read.",
    params(("id" = String, Path, description = "Quiz id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Quiz", body = Envelope<Quiz>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_quiz(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<Quiz>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "quizzes:read", &QUIZ_READ_ROLES).await?;
    let scope = load_quiz_scope(&state, &center_id, &id, caller.user_id()).await?;
    if ensure_quiz_read_scope(&scope, caller.user_id(), &roles).is_err()
        && !has_share_access(
            &state,
            &center_id,
            caller.user_id(),
            "quiz",
            &id,
            scope.quiz.folder_id.as_deref(),
            "read",
        )
        .await?
    {
        return Err(quiz_not_found());
    }
    Ok(Envelope::ok(scope.quiz))
}

#[utoipa::path(
    put,
    path = "/api/v1/quizzes/{id}",
    tag = "exams",
    description = "Partially update a quiz definition (title, description, kind, duration, difficulty mix, maxAttempts, gradebookWeight, showAnswersAfter, status draft/published/closed, open/close window; omitted fields keep their values, an empty description/opensAt/closesAt clears it). Changing the difficulty mix or returning a published quiz to draft after attempts exist answers INVALID_STATE_TRANSITION. ACADEMIC_MANAGER updates any quiz, TEACHER only quizzes of classes they teach. Requires permission quizzes:create.",
    params(("id" = String, Path, description = "Quiz id")),
    request_body = UpdateQuizRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated quiz", body = Envelope<Quiz>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_quiz(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<UpdateQuizRequest>,
) -> Result<Json<Envelope<Quiz>>, ApiError> {
    let (caller, center_id, roles) = require_exams(
        &state,
        &headers,
        "quizzes:create",
        &["ACADEMIC_MANAGER", "TEACHER", "EXAMINER"],
    )
    .await?;
    let scope = load_quiz_scope(&state, &center_id, &id, caller.user_id()).await?;
    // EXAMINER reaches update only through an `edit` share;
    // creation stays ACADEMIC_MANAGER/TEACHER (feature 95).
    if ensure_quiz_staff_scope(&scope, caller.user_id(), &roles, ExaminerScope::Denied).is_err()
        && !has_share_access(
            &state,
            &center_id,
            caller.user_id(),
            "quiz",
            &id,
            scope.quiz.folder_id.as_deref(),
            "edit",
        )
        .await?
    {
        return Err(quiz_not_found());
    }
    let current = &scope.quiz;
    let validated = validate_quiz_fields(&QuizFieldsInput {
        title: body.title.as_deref().unwrap_or(&current.title),
        description: match body.description.as_deref() {
            Some(value) => Some(value),
            None => current.description.as_deref(),
        },
        quiz_kind: body.quiz_kind.as_deref().or(Some(&current.quiz_kind)),
        duration_minutes: body.duration_minutes.or(Some(current.duration_minutes)),
        easy_count: body.easy_count.unwrap_or(current.easy_count),
        medium_count: body.medium_count.unwrap_or(current.medium_count),
        hard_count: body.hard_count.unwrap_or(current.hard_count),
        max_attempts: body.max_attempts.or(Some(current.max_attempts)),
        gradebook_weight: body.gradebook_weight.or(Some(current.gradebook_weight)),
        show_answers_after: body
            .show_answers_after
            .unwrap_or(current.show_answers_after),
        status: body.status.as_deref().or(Some(&current.status)),
        opens_at: body.opens_at.as_deref(),
        closes_at: body.closes_at.as_deref(),
        status_scope: QuizStatusScope::Update,
    })?;
    // Stored timestamps come back in PostgreSQL text form, not
    // RFC 3339, so an omitted window field keeps the stored
    // value instead of round-tripping through validation; an
    // empty string clears it (validated to None above).
    let mut validated = validated;
    if body.opens_at.is_none() {
        validated.opens_at = current.opens_at.clone();
    }
    if body.closes_at.is_none() {
        validated.closes_at = current.closes_at.clone();
    }
    ensure_window_order(
        &state,
        validated.opens_at.as_deref(),
        validated.closes_at.as_deref(),
    )
    .await?;
    let mix_changed = validated.easy_count != current.easy_count
        || validated.medium_count != current.medium_count
        || validated.hard_count != current.hard_count;
    let back_to_draft = validated.status == "draft" && current.status != "draft";
    if current.attempt_count > 0 && (mix_changed || back_to_draft) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "INVALID_STATE_TRANSITION",
            "The difficulty mix and draft status are locked once attempts exist.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE quizzes SET title = $3, description = $4, \
             quiz_kind = $5, duration_minutes = $6, easy_count = $7, \
             medium_count = $8, hard_count = $9, max_attempts = $10, \
             gradebook_weight = $11::numeric, \
             show_answers_after = $12, status = $13, \
             opens_at = $14::timestamptz, \
             closes_at = $15::timestamptz, \
             updated_at = now(), updated_by = $16::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&id)
    .bind(&center_id)
    .bind(&validated.title)
    .bind(validated.description.as_deref())
    .bind(&validated.quiz_kind)
    .bind(validated.duration_minutes)
    .bind(validated.easy_count)
    .bind(validated.medium_count)
    .bind(validated.hard_count)
    .bind(validated.max_attempts)
    .bind(validated.gradebook_weight)
    .bind(validated.show_answers_after)
    .bind(&validated.status)
    .bind(validated.opens_at.as_deref())
    .bind(validated.closes_at.as_deref())
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "quiz.updated",
        "quiz",
        &id,
    )
    .await?;
    tx.commit().await?;
    let scope = load_quiz_scope(&state, &center_id, &id, caller.user_id()).await?;
    Ok(Envelope::ok(scope.quiz))
}

#[utoipa::path(
    post,
    path = "/api/v1/quizzes/{id}/generate",
    tag = "exams",
    description = "Generate one randomized preview paper for a quiz, answer key included, without persisting it: exactly easyCount/mediumCount/hardCount active bank questions of the quiz subject, drawn without replacement, question order and option order shuffled. A bank that cannot cover the mix answers 422 QUIZ_QUESTION_BANK_INSUFFICIENT with details.shortages per difficulty. ACADEMIC_MANAGER and EXAMINER generate for any quiz of the center, TEACHER only quizzes of classes they teach. Requires permission quizzes:generate.",
    params(("id" = String, Path, description = "Quiz id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Generated preview paper", body = Envelope<GeneratedPaper>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn generate_quiz_paper(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<GeneratedPaper>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "quizzes:generate", &QUIZ_GENERATE_ROLES).await?;
    let scope = load_quiz_scope(&state, &center_id, &id, caller.user_id()).await?;
    if ensure_quiz_staff_scope(&scope, caller.user_id(), &roles, ExaminerScope::Allowed).is_err()
        && !has_share_access(
            &state,
            &center_id,
            caller.user_id(),
            "quiz",
            &id,
            scope.quiz.folder_id.as_deref(),
            "use",
        )
        .await?
    {
        return Err(quiz_not_found());
    }
    let candidates = load_candidates(&state, &center_id, &scope.quiz.subject_id).await?;
    let mut rng = production_rng();
    let paper = generate_paper(
        &candidates,
        scope.quiz.easy_count,
        scope.quiz.medium_count,
        scope.quiz.hard_count,
        &mut rng,
    )
    .map_err(|shortages| insufficient_error(&shortages))?;
    let max_score = round_two_decimals(paper.iter().map(|question| question.points).sum());
    Ok(Envelope::ok(GeneratedPaper {
        quiz_id: scope.quiz.id.clone(),
        total_questions: i64::try_from(paper.len()).unwrap_or(0),
        easy_count: scope.quiz.easy_count,
        medium_count: scope.quiz.medium_count,
        hard_count: scope.quiz.hard_count,
        max_score,
        questions: paper
            .iter()
            .map(|question| paper_question(question, KeyReveal::Revealed, None, None))
            .collect(),
    }))
}

// ---------------------------------------------------------------------
// Attempt handlers
// ---------------------------------------------------------------------

/// Effective deadline of an attempt (aliases `a` = attempt,
/// `z` = quiz): start plus duration plus every paused
/// second, including the current pause span while paused
/// (feature 93). While paused the deadline therefore moves
/// with `now()` and the remaining time stays frozen;
/// resuming folds the span into `paused_total_seconds`.
/// Shared by the attempt payload, the start/submit paths
/// and the proctoring board so they can never disagree.
pub(crate) const ATTEMPT_DEADLINE_EXPR: &str = "(a.started_at \
     + make_interval(mins => z.duration_minutes, \
         secs => a.paused_total_seconds \
           + CASE WHEN a.paused_at IS NULL THEN 0 \
               ELSE floor(extract(epoch FROM now() - a.paused_at))::bigint \
             END))";

fn attempt_columns() -> String {
    format!(
        "a.id::text AS id, a.quiz_id::text AS quiz_id, \
         z.title AS quiz_title, a.class_id::text AS class_id, \
         c.teacher_id::text AS class_teacher_id, \
         a.student_id::text AS student_id, u.full_name AS student_name, \
         a.attempt_number, a.status, z.duration_minutes, \
         z.show_answers_after, \
         a.started_at::text AS started_at, \
         {ATTEMPT_DEADLINE_EXPR}::text AS deadline_at, \
         (a.paused_at IS NOT NULL) AS is_paused, \
         a.paused_at::text AS paused_at, \
         a.paused_total_seconds::bigint AS paused_total_seconds, \
         a.pause_reason, a.voided_at::text AS voided_at, \
         a.void_reason, a.force_submit_reason, \
         a.submitted_at::text AS submitted_at, \
         a.score::float8 AS score, a.max_score::float8 AS max_score, \
         a.correct_count, a.submitted_late, a.late_seconds, \
         (SELECT count(*) FROM quiz_attempt_events ev \
           WHERE ev.attempt_id = a.id AND ev.deleted_at IS NULL) \
           AS integrity_event_count, \
         (SELECT count(*) FROM quiz_attempt_events ev \
           WHERE ev.attempt_id = a.id AND ev.deleted_at IS NULL \
             AND ev.event_type = 'tab_hidden') \
           AS tab_switch_count, \
         a.paper::text AS paper, \
         a.answers::text AS answers, \
         EXISTS (SELECT 1 FROM parent_student_links l \
           WHERE l.parent_user_id = $3::uuid \
             AND l.student_user_id = a.student_id \
             AND l.center_id = a.center_id \
             AND l.deleted_at IS NULL) AS parent_linked, \
         (now() > {ATTEMPT_DEADLINE_EXPR} \
           + make_interval(secs => $4)) AS past_deadline"
    )
}

/// Builds the attempt payload from its snapshot, scrubbing
/// the answer key unless `reveal_key` allows it. Grading flags
/// follow the same reveal rule for students and parents;
/// staff pass `reveal_key` and always see both.
fn attempt_from_row(
    row: &sqlx::postgres::PgRow,
    reveal: KeyReveal,
) -> Result<QuizAttempt, ApiError> {
    let reveal_key = reveal == KeyReveal::Revealed;
    let paper: Vec<SnapshotQuestion> = serde_json::from_str(&row.try_get::<String, _>("paper")?)
        .map_err(|_| ApiError::internal())?;
    let answers: Vec<AttemptAnswer> = match row.try_get::<Option<String>, _>("answers")? {
        Some(text) => serde_json::from_str(&text).map_err(|_| ApiError::internal())?,
        None => Vec::new(),
    };
    let status: String = row.try_get("status")?;
    let submitted = status == "submitted";
    let questions = paper
        .iter()
        .map(|snapshot| {
            let answer = answers
                .iter()
                .find(|answer| answer.question_id == snapshot.question_id);
            let correct = if submitted && reveal_key {
                Some(grade_answer(snapshot, answer))
            } else {
                None
            };
            paper_question(
                snapshot,
                if reveal_key && submitted {
                    KeyReveal::Revealed
                } else {
                    KeyReveal::Scrubbed
                },
                if submitted { answer } else { None },
                correct,
            )
        })
        .collect();
    Ok(QuizAttempt {
        id: row.try_get("id")?,
        quiz_id: row.try_get("quiz_id")?,
        quiz_title: row.try_get("quiz_title")?,
        class_id: row.try_get("class_id")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        attempt_number: row.try_get("attempt_number")?,
        status,
        duration_minutes: row.try_get("duration_minutes")?,
        started_at: row.try_get("started_at")?,
        deadline_at: row.try_get("deadline_at")?,
        is_paused: row.try_get("is_paused")?,
        paused_at: row.try_get("paused_at")?,
        paused_total_seconds: row.try_get("paused_total_seconds")?,
        pause_reason: row.try_get("pause_reason")?,
        voided_at: row.try_get("voided_at")?,
        void_reason: row.try_get("void_reason")?,
        force_submit_reason: row.try_get("force_submit_reason")?,
        submitted_at: row.try_get("submitted_at")?,
        score: row.try_get("score")?,
        max_score: row.try_get("max_score")?,
        correct_count: row.try_get("correct_count")?,
        total_questions: i64::try_from(paper.len()).unwrap_or(0),
        submitted_late: row.try_get("submitted_late")?,
        late_seconds: row.try_get("late_seconds")?,
        integrity_event_count: row.try_get("integrity_event_count")?,
        tab_switch_count: row.try_get("tab_switch_count")?,
        show_answers_after: row.try_get("show_answers_after")?,
        questions,
    })
}

/// Loads one attempt and applies the read scope, returning
/// the payload with the key revealed exactly when the
/// caller's relation allows it.
async fn load_attempt_for_caller(
    state: &AppState,
    center_id: &str,
    attempt_id: &str,
    caller_id: &str,
    roles: &[String],
) -> Result<QuizAttempt, ApiError> {
    if uuid::Uuid::parse_str(attempt_id).is_err() {
        return Err(attempt_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM quiz_attempts a \
         JOIN quizzes z ON z.id = a.quiz_id \
         JOIN classes c ON c.id = a.class_id \
         JOIN users u ON u.id = a.student_id \
         WHERE a.id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL",
        attempt_columns()
    )))
    .bind(attempt_id)
    .bind(center_id)
    .bind(caller_id)
    .bind(SUBMIT_GRACE_SECONDS)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(attempt_not_found());
    };
    let class_teacher_id: Option<String> = row.try_get("class_teacher_id")?;
    let parent_linked: bool = row.try_get("parent_linked")?;
    let student_id: String = row.try_get("student_id")?;
    let status: String = row.try_get("status")?;
    let show_answers_after: bool = row.try_get("show_answers_after")?;
    let staff = has_role(roles, &ATTEMPT_OVERSIGHT_ROLES)
        || (has_role(roles, &["TEACHER"]) && class_teacher_id.as_deref() == Some(caller_id));
    let own = has_role(roles, &["STUDENT"]) && student_id == caller_id;
    let parent = has_role(roles, &["PARENT"]) && parent_linked && status == "submitted";
    if !staff && !own && !parent {
        return Err(attempt_not_found());
    }
    // Staff see the key on a submitted attempt (attempt_from_row
    // only reveals after submission); the student and a linked
    // parent see it only when the quiz allows showing answers.
    let reveal = if staff || show_answers_after {
        KeyReveal::Revealed
    } else {
        KeyReveal::Scrubbed
    };
    attempt_from_row(&row, reveal)
}

#[utoipa::path(
    post,
    path = "/api/v1/quizzes/{id}/attempts",
    tag = "exams",
    description = "Start the caller's own attempt on a published, currently open quiz of a class they are actively enrolled in: the server draws a fresh randomized paper (exact difficulty mix, shuffled question and option order, answer key scrubbed) and stores it as the attempt snapshot. Starting again while an attempt is in progress returns that same attempt instead of a new paper; an in-progress attempt past its deadline is expired first. A student holds one live exam session at a time: an in-progress attempt on another quiz answers 409 QUIZ_ATTEMPT_IN_PROGRESS with details naming that session. A quiz that is not published or outside its window answers 422 QUIZ_NOT_OPEN, an exhausted allowance 409 QUIZ_ATTEMPT_LIMIT_REACHED (proctor-voided attempts do not count against the allowance, feature 93), a bank that cannot cover the mix 422 QUIZ_QUESTION_BANK_INSUFFICIENT. Practice packs (feature 99): when a published pack covers the subject of a quick quiz, starting charges one credit atomically from the student's earliest-expiring usable entitlement in the same transaction; no usable pack answers 409 PRACTICE_PACK_REQUIRED, an expired one PRACTICE_PACK_EXPIRED and a spent one PRACTICE_PACK_CREDITS_EXHAUSTED, while midterm/final quizzes and subjects without a published pack stay free and past attempts/results are never locked. Exam OTP (feature 102): when the center policy enables it, starting a midterm/final_module exam consumes one verified exam OTP (see /quizzes/{id}/exam-otp/request + verify) in the start transaction, or answers 403 EXAM_OTP_REQUIRED creating nothing; quick quizzes are never gated and an in-progress attempt is returned without re-verification. Requires permission quiz-attempts:create (STUDENT only).",
    params(("id" = String, Path, description = "Quiz id")),
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Started attempt with its paper", body = Envelope<QuizAttempt>), (status = 200, description = "The in-progress attempt, returned unchanged", body = Envelope<QuizAttempt>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn start_attempt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Envelope<QuizAttempt>>), ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "quiz-attempts:create", &["STUDENT"]).await?;
    let scope = load_quiz_scope(&state, &center_id, &id, caller.user_id()).await?;
    if !scope.enrolled || scope.quiz.status != "published" {
        // Draft/closed quizzes and other classes' quizzes are
        // indistinguishable from missing ones for a student;
        // a published quiz outside its window is QUIZ_NOT_OPEN.
        if scope.enrolled && scope.quiz.status == "closed" {
            return Err(quiz_not_open());
        }
        return Err(quiz_not_found());
    }
    if !scope.is_open_now {
        return Err(quiz_not_open());
    }

    let mut tx = state.pool.begin().await?;
    // Locking the student row serializes attempt starts across
    // every quiz (one live exam session at a time), and the
    // quiz row serializes the allowance check, so two
    // concurrent starts cannot both pass or create two
    // in-progress papers. Lock order is student, then quiz.
    sqlx::query("SELECT id FROM users WHERE id = $1::uuid FOR UPDATE")
        .bind(caller.user_id())
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query("SELECT id FROM quizzes WHERE id = $1::uuid FOR UPDATE")
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
    // Expire stale in-progress attempts past their effective
    // deadline (this quiz or any other) so an abandoned
    // paper stops blocking a fresh start. A proctor-paused
    // attempt (feature 93) never expires: its deadline is
    // frozen until a proctor resumes it.
    sqlx::query(
        "UPDATE quiz_attempts a SET status = 'expired', \
             updated_at = now(), updated_by = $2::uuid \
         FROM quizzes z \
         WHERE z.id = a.quiz_id \
           AND a.student_id = $1::uuid \
           AND a.status = 'in_progress' AND a.deleted_at IS NULL \
           AND a.paused_at IS NULL \
           AND now() > a.started_at + make_interval( \
               mins => z.duration_minutes, \
               secs => a.paused_total_seconds + $3)",
    )
    .bind(caller.user_id())
    .bind(caller.user_id())
    .bind(SUBMIT_GRACE_SECONDS)
    .execute(&mut *tx)
    .await?;
    let in_progress: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM quiz_attempts \
         WHERE quiz_id = $1::uuid AND student_id = $2::uuid \
           AND status = 'in_progress' AND deleted_at IS NULL",
    )
    .bind(&id)
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(attempt_id) = in_progress {
        tx.commit().await?;
        let attempt =
            load_attempt_for_caller(&state, &center_id, &attempt_id, caller.user_id(), &roles)
                .await?;
        return Ok((StatusCode::OK, Envelope::ok(attempt)));
    }
    // One live exam session at a time: an in-progress attempt
    // on another quiz (stale ones were expired above) refuses
    // this start and names the session to finish first.
    let other_session = sqlx::query(
        "SELECT a.id::text AS attempt_id, a.quiz_id::text AS quiz_id, \
             z.title AS quiz_title, \
             (a.started_at + make_interval( \
                 mins => z.duration_minutes, \
                 secs => a.paused_total_seconds \
                   + CASE WHEN a.paused_at IS NULL THEN 0 \
                       ELSE floor(extract(epoch FROM now() - a.paused_at))::bigint \
                     END))::text AS deadline_at \
         FROM quiz_attempts a JOIN quizzes z ON z.id = a.quiz_id \
         WHERE a.student_id = $1::uuid AND a.quiz_id <> $2::uuid \
           AND a.status = 'in_progress' AND a.deleted_at IS NULL",
    )
    .bind(caller.user_id())
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(other) = other_session {
        let mut error = ApiError::new(
            StatusCode::CONFLICT,
            "QUIZ_ATTEMPT_IN_PROGRESS",
            "You already have an exam in progress; finish it before starting another.",
        );
        error.details = Some(serde_json::json!({
            "attemptId": other.try_get::<String, _>("attempt_id")?,
            "quizId": other.try_get::<String, _>("quiz_id")?,
            "quizTitle": other.try_get::<String, _>("quiz_title")?,
            "deadlineAt": other.try_get::<String, _>("deadline_at")?,
        }));
        return Err(error);
    }
    // Voided attempts (proctor reassign, feature 93) do not
    // count against the allowance: voiding is exactly how a
    // proctor grants a fresh attempt. The attempt number
    // still keeps increasing across voided attempts so the
    // (quiz, student, attempt_number) unique index holds.
    let used: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM quiz_attempts \
         WHERE quiz_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL AND status <> 'voided'",
    )
    .bind(&id)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    let next_attempt_number: i64 = sqlx::query_scalar(
        "SELECT COALESCE(max(attempt_number), 0) + 1 \
         FROM quiz_attempts \
         WHERE quiz_id = $1::uuid AND student_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&id)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    if used >= scope.quiz.max_attempts {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "QUIZ_ATTEMPT_LIMIT_REACHED",
            "You have used all attempts for this quiz.",
        ));
    }
    let candidates = load_candidates(&state, &center_id, &scope.quiz.subject_id).await?;
    let mut rng = production_rng();
    let paper = generate_paper(
        &candidates,
        scope.quiz.easy_count,
        scope.quiz.medium_count,
        scope.quiz.hard_count,
        &mut rng,
    )
    .map_err(|shortages| insufficient_error(&shortages))?;
    let max_score = round_two_decimals(paper.iter().map(|question| question.points).sum());
    // Practice packs (feature 99): a quick quiz whose
    // subject a published pack covers charges one credit
    // atomically in this transaction; midterm/final exams
    // and subjects without a published pack stay free.
    // Charging after paper generation means a bank shortage
    // never spends a credit, and returning the in-progress
    // attempt above never charges twice. An expired or
    // exhausted pack refuses here, before any attempt row
    // exists, and never locks attempts already produced.
    let pack_charge = crate::modules::billing::practice_packs::charge_attempt_credit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        &scope.quiz.subject_id,
        &scope.quiz.quiz_kind,
    )
    .await?;
    // Exam-entry OTP (feature 102): an important exam
    // (midterm/final_module) under a center policy that
    // enables it consumes one verified OTP in this same
    // transaction, or the start answers EXAM_OTP_REQUIRED
    // and nothing is created or charged. Quick quizzes and
    // policy-off centers pass untouched, and returning the
    // in-progress attempt above never re-gates a student
    // already inside the exam.
    crate::modules::anti_abuse::handler::consume_exam_otp_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        &id,
        &scope.quiz.quiz_kind,
    )
    .await?;
    let attempt_id: String = sqlx::query_scalar(
        "INSERT INTO quiz_attempts \
             (center_id, quiz_id, class_id, student_id, \
              attempt_number, paper, max_score, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, \
                 $6::jsonb, $7::numeric, $4::uuid, $4::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&id)
    .bind(&scope.quiz.class_id)
    .bind(caller.user_id())
    .bind(next_attempt_number)
    .bind(serde_json::to_string(&paper).map_err(|_| ApiError::internal())?)
    .bind(max_score)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(charge) = &pack_charge {
        crate::modules::billing::practice_packs::record_attempt_charge_tx(
            &mut tx,
            &center_id,
            caller.user_id(),
            &id,
            &attempt_id,
            charge,
        )
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "quiz_attempt.started",
        "quiz_attempt",
        &attempt_id,
    )
    .await?;
    tx.commit().await?;
    let attempt =
        load_attempt_for_caller(&state, &center_id, &attempt_id, caller.user_id(), &roles).await?;
    Ok((StatusCode::CREATED, Envelope::ok(attempt)))
}

fn quiz_not_open() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "QUIZ_NOT_OPEN",
        "This quiz is not open right now.",
    )
}

/// Appends one row to the attempt integrity log inside the
/// caller's transaction. Client signals and server
/// late-submission records share the table; the event row
/// itself is the audit trail, so no `audit_logs` entry is
/// written per event.
#[expect(
    clippy::too_many_arguments,
    reason = "one insert with tenant, attempt, quiz, student, type, source and detail"
)]
async fn insert_attempt_event_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    attempt_id: &str,
    quiz_id: &str,
    student_id: &str,
    event_type: &str,
    source: &str,
    detail: Option<&str>,
) -> Result<String, ApiError> {
    let event_id: String = sqlx::query_scalar(
        "INSERT INTO quiz_attempt_events \
             (center_id, attempt_id, quiz_id, student_id, \
              event_type, source, detail, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, \
                 $7, $4::uuid, $4::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(attempt_id)
    .bind(quiz_id)
    .bind(student_id)
    .bind(event_type)
    .bind(source)
    .bind(detail)
    .fetch_one(&mut **tx)
    .await?;
    Ok(event_id)
}

#[utoipa::path(
    get,
    path = "/api/v1/quiz-attempts/{id}",
    tag = "exams",
    description = "One attempt with its paper. Staff (oversight roles, the class teacher) see the answer key after submission; the student themself and a parent linked to the student (submitted attempts only) see the key with explanations only when the quiz sets showAnswersAfter, otherwise just the score. Outside scope answers QUIZ_ATTEMPT_NOT_FOUND. Requires permission quiz-attempts:read.",
    params(("id" = String, Path, description = "Quiz attempt id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Quiz attempt", body = Envelope<QuizAttempt>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_attempt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Envelope<QuizAttempt>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "quiz-attempts:read", &ATTEMPT_READ_ROLES).await?;
    let attempt =
        load_attempt_for_caller(&state, &center_id, &id, caller.user_id(), &roles).await?;
    Ok(Envelope::ok(attempt))
}

#[utoipa::path(
    post,
    path = "/api/v1/quiz-attempts/{id}/submit",
    tag = "exams",
    description = "Submit the caller's own in-progress attempt for immediate auto-grading against the paper snapshot: exact option-set match for choice questions, normalized text match for short answers, unanswered questions count as wrong. The response carries the score and, when the quiz sets showAnswersAfter, the per-question key with explanations. Submitting again answers 409 QUIZ_ATTEMPT_ALREADY_SUBMITTED; a proctor-paused attempt answers 409 QUIZ_ATTEMPT_PAUSED and a proctor-voided one 409 QUIZ_ATTEMPT_VOIDED (feature 93), and the deadline already includes all paused time; submitting after the nominal deadline but inside the short grace is accepted, flagged submittedLate with lateSeconds and logged as a server integrity event; submitting after the grace expires the attempt, logs late_submission_rejected and answers 422 QUIZ_ATTEMPT_EXPIRED. The best submitted attempt feeds the class gradebook quiz column. Requires permission quiz-attempts:submit (STUDENT only).",
    params(("id" = String, Path, description = "Quiz attempt id")),
    request_body = SubmitAttemptRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Graded attempt", body = Envelope<QuizAttempt>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn submit_attempt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<SubmitAttemptRequest>,
) -> Result<Json<Envelope<QuizAttempt>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "quiz-attempts:submit", &["STUDENT"]).await?;
    if uuid::Uuid::parse_str(&id).is_err() {
        return Err(attempt_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let row = sqlx::query(
        "SELECT a.student_id::text AS student_id, a.status, \
             a.quiz_id::text AS quiz_id, \
             a.paper::text AS paper, \
             (a.paused_at IS NOT NULL) AS is_paused, \
             (now() > a.started_at + make_interval( \
                 mins => z.duration_minutes, \
                 secs => a.paused_total_seconds + $3)) \
               AS past_deadline, \
             floor(extract(epoch FROM now() - (a.started_at \
                 + make_interval(mins => z.duration_minutes, \
                     secs => a.paused_total_seconds))))::bigint \
               AS late_seconds \
         FROM quiz_attempts a JOIN quizzes z ON z.id = a.quiz_id \
         WHERE a.id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL \
         FOR UPDATE OF a",
    )
    .bind(&id)
    .bind(&center_id)
    .bind(SUBMIT_GRACE_SECONDS)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(attempt_not_found());
    };
    if row.try_get::<String, _>("student_id")? != caller.user_id() {
        return Err(attempt_not_found());
    }
    let status: String = row.try_get("status")?;
    if status == "submitted" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "QUIZ_ATTEMPT_ALREADY_SUBMITTED",
            "This attempt has already been submitted.",
        ));
    }
    if status == "voided" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "QUIZ_ATTEMPT_VOIDED",
            "This attempt was voided by a proctor; start the fresh attempt instead.",
        ));
    }
    // A proctor pause (feature 93) blocks submitting (and
    // therefore answering, since answers only arrive with
    // the submit) until a proctor resumes the attempt; the
    // deadline stays frozen meanwhile, so the pause itself
    // can never expire the attempt.
    if row.try_get::<bool, _>("is_paused")? {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "QUIZ_ATTEMPT_PAUSED",
            "This attempt is paused by a proctor; wait for it to be resumed.",
        ));
    }
    if status == "expired" || row.try_get::<bool, _>("past_deadline")? {
        if status != "expired" {
            sqlx::query(
                "UPDATE quiz_attempts SET status = 'expired', \
                     updated_at = now(), updated_by = $2::uuid \
                 WHERE id = $1::uuid",
            )
            .bind(&id)
            .bind(caller.user_id())
            .execute(&mut *tx)
            .await?;
            let late_seconds: i64 = row.try_get("late_seconds")?;
            insert_attempt_event_tx(
                &mut tx,
                &center_id,
                &id,
                &row.try_get::<String, _>("quiz_id")?,
                caller.user_id(),
                "late_submission_rejected",
                "server",
                Some(&format!(
                    "Submit arrived {late_seconds} seconds after the deadline, past the grace period."
                )),
            )
            .await?;
            tx.commit().await?;
        }
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "QUIZ_ATTEMPT_EXPIRED",
            "The time limit for this attempt has passed.",
        ));
    }
    let paper: Vec<SnapshotQuestion> = serde_json::from_str(&row.try_get::<String, _>("paper")?)
        .map_err(|_| ApiError::internal())?;
    if body.answers.len() > paper.len() {
        return Err(ApiError::validation(
            "answers must reference questions of this attempt paper.",
        ));
    }
    // Capacity is bounded by the attempt paper size, never by
    // the raw client-supplied answer count alone.
    let mut seen: Vec<&str> = Vec::with_capacity(body.answers.len().min(paper.len()));
    for answer in &body.answers {
        if !paper
            .iter()
            .any(|question| question.question_id == answer.question_id)
        {
            return Err(ApiError::validation(
                "answers must reference questions of this attempt paper.",
            ));
        }
        if seen.contains(&answer.question_id.as_str()) {
            return Err(ApiError::validation(
                "each question may be answered at most once.",
            ));
        }
        seen.push(answer.question_id.as_str());
    }
    let (score, correct_count) = grade_paper(&paper, &body.answers);
    // Inside the grace period but past the nominal deadline
    // the submit is accepted and flagged late, with a server
    // integrity event staff can review.
    let late_seconds: i64 = row.try_get("late_seconds")?;
    let submitted_late = late_seconds > 0;
    sqlx::query(
        "UPDATE quiz_attempts SET status = 'submitted', \
             answers = $2::jsonb, score = $3::numeric, \
             correct_count = $4, submitted_at = now(), \
             submitted_late = $6, \
             late_seconds = CASE WHEN $6 THEN $7::integer END, \
             updated_at = now(), updated_by = $5::uuid \
         WHERE id = $1::uuid",
    )
    .bind(&id)
    .bind(serde_json::to_string(&body.answers).map_err(|_| ApiError::internal())?)
    .bind(score)
    .bind(correct_count)
    .bind(caller.user_id())
    .bind(submitted_late)
    .bind(late_seconds)
    .execute(&mut *tx)
    .await?;
    if submitted_late {
        insert_attempt_event_tx(
            &mut tx,
            &center_id,
            &id,
            &row.try_get::<String, _>("quiz_id")?,
            caller.user_id(),
            "late_submission",
            "server",
            Some(&format!(
                "Submitted {late_seconds} seconds after the deadline, inside the grace period."
            )),
        )
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "quiz_attempt.submitted",
        "quiz_attempt",
        &id,
    )
    .await?;
    tx.commit().await?;
    let attempt =
        load_attempt_for_caller(&state, &center_id, &id, caller.user_id(), &roles).await?;
    Ok(Envelope::ok(attempt))
}

#[utoipa::path(
    get,
    path = "/api/v1/quizzes/{id}/attempts",
    tag = "exams",
    description = "Staff list of attempts on one quiz, newest first, paginated page/perPage (default 20, max 100), filtered by status. Oversight roles see any quiz of the center, the class TEACHER their own classes; students and parents read single attempts instead. Requires permission quiz-attempts:read.",
    params(("id" = String, Path, description = "Quiz id"), AttemptsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of attempt summaries", body = Envelope<Vec<QuizAttemptSummary>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_quiz_attempts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<AttemptsQuery>,
) -> Result<Json<Envelope<Vec<QuizAttemptSummary>>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "quiz-attempts:read", &ATTEMPT_READ_ROLES).await?;
    if !has_role(&roles, &ATTEMPT_OVERSIGHT_ROLES) && !has_role(&roles, &["TEACHER"]) {
        return Err(permission_denied());
    }
    if let Some(status) = query.status.as_deref() {
        if !["in_progress", "submitted", "expired", "voided"].contains(&status) {
            return Err(ApiError::validation(
                "status must be in_progress, submitted, expired or voided.",
            ));
        }
    }
    let scope = load_quiz_scope(&state, &center_id, &id, caller.user_id()).await?;
    let allowed = has_role(&roles, &ATTEMPT_OVERSIGHT_ROLES)
        || scope.class_teacher_id.as_deref() == Some(caller.user_id());
    if !allowed {
        return Err(quiz_not_found());
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM quiz_attempts \
         WHERE quiz_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR status = $3)",
    )
    .bind(&id)
    .bind(&center_id)
    .bind(query.status.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(
        "SELECT a.id::text AS id, a.student_id::text AS student_id, \
             u.full_name AS student_name, a.attempt_number, a.status, \
             (a.paused_at IS NOT NULL) AS is_paused, \
             a.paused_at::text AS paused_at, \
             a.paused_total_seconds::bigint AS paused_total_seconds, \
             (a.started_at + make_interval( \
                 mins => z.duration_minutes, \
                 secs => a.paused_total_seconds \
                   + CASE WHEN a.paused_at IS NULL THEN 0 \
                       ELSE floor(extract(epoch FROM now() - a.paused_at))::bigint \
                     END))::text AS deadline_at, \
             a.started_at::text AS started_at, \
             a.submitted_at::text AS submitted_at, \
             a.score::float8 AS score, a.max_score::float8 AS max_score, \
             a.correct_count, a.submitted_late, \
             (SELECT count(*) FROM quiz_attempt_events ev \
               WHERE ev.attempt_id = a.id AND ev.deleted_at IS NULL) \
               AS integrity_event_count, \
             (SELECT count(*) FROM quiz_attempt_events ev \
               WHERE ev.attempt_id = a.id AND ev.deleted_at IS NULL \
                 AND ev.event_type = 'tab_hidden') \
               AS tab_switch_count, \
             jsonb_array_length(a.paper) AS total_questions \
         FROM quiz_attempts a JOIN users u ON u.id = a.student_id \
         JOIN quizzes z ON z.id = a.quiz_id \
         WHERE a.quiz_id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL \
           AND ($3::text IS NULL OR a.status = $3) \
         ORDER BY a.started_at DESC, a.id DESC \
         LIMIT $4 OFFSET $5",
    )
    .bind(&id)
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut summaries = Vec::with_capacity(rows.len());
    for row in &rows {
        summaries.push(QuizAttemptSummary {
            id: row.try_get("id")?,
            student_id: row.try_get("student_id")?,
            student_name: row.try_get("student_name")?,
            attempt_number: row.try_get("attempt_number")?,
            status: row.try_get("status")?,
            is_paused: row.try_get("is_paused")?,
            paused_at: row.try_get("paused_at")?,
            paused_total_seconds: row.try_get("paused_total_seconds")?,
            deadline_at: row.try_get("deadline_at")?,
            started_at: row.try_get("started_at")?,
            submitted_at: row.try_get("submitted_at")?,
            score: row.try_get("score")?,
            max_score: row.try_get("max_score")?,
            correct_count: row.try_get("correct_count")?,
            total_questions: row.try_get("total_questions")?,
            submitted_late: row.try_get("submitted_late")?,
            integrity_event_count: row.try_get("integrity_event_count")?,
            tab_switch_count: row.try_get("tab_switch_count")?,
        });
    }
    Ok(Envelope::paged(summaries, page_meta(page, per_page, total)))
}

// ---------------------------------------------------------------------
// Integrity event handlers
// ---------------------------------------------------------------------

/// Validates one client-reported integrity event: only the
/// five client types, detail trimmed and capped. Server
/// late-submission types are never accepted from a client.
fn validate_client_event(
    request: &ReportAttemptEventRequest,
) -> Result<(String, Option<String>), ApiError> {
    if !CLIENT_EVENT_TYPES.contains(&request.event_type.as_str()) {
        return Err(ApiError::validation(
            "eventType must be tab_hidden, window_blur, fullscreen_exit, copy_attempt or paste_attempt.",
        ));
    }
    let detail = trimmed_optional(
        request.detail.as_deref(),
        MAX_EVENT_DETAIL_CHARS,
        "detail must be at most 500 characters.",
    )?;
    Ok((request.event_type.clone(), detail))
}

fn event_from_row(row: &sqlx::postgres::PgRow) -> Result<QuizAttemptEvent, ApiError> {
    Ok(QuizAttemptEvent {
        id: row.try_get("id")?,
        attempt_id: row.try_get("attempt_id")?,
        event_type: row.try_get("event_type")?,
        source: row.try_get("source")?,
        detail: row.try_get("detail")?,
        occurred_at: row.try_get("occurred_at")?,
    })
}

#[utoipa::path(
    post,
    path = "/api/v1/quiz-attempts/{id}/events",
    tag = "exams",
    description = "Report one integrity signal (tab_hidden, window_blur, fullscreen_exit, copy_attempt, paste_attempt) on the caller's own in-progress attempt; the server stamps the receipt time and appends it to the attempt integrity log for staff review. The log only records, it never changes the score. An attempt that is not in progress answers 422 INVALID_STATE_TRANSITION, more than 500 client events on one attempt 429 RATE_LIMIT_EXCEEDED, another student's attempt QUIZ_ATTEMPT_NOT_FOUND. Requires permission quiz-attempts:report-event (STUDENT only).",
    params(("id" = String, Path, description = "Quiz attempt id")),
    request_body = ReportAttemptEventRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Recorded integrity event", body = Envelope<QuizAttemptEvent>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn report_attempt_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ReportAttemptEventRequest>,
) -> Result<(StatusCode, Json<Envelope<QuizAttemptEvent>>), ApiError> {
    let (caller, center_id, _roles) =
        require_exams(&state, &headers, "quiz-attempts:report-event", &["STUDENT"]).await?;
    let (event_type, detail) = validate_client_event(&body)?;
    if uuid::Uuid::parse_str(&id).is_err() {
        return Err(attempt_not_found());
    }
    let mut tx = state.pool.begin().await?;
    // Locking the attempt row keeps the status check and the
    // per-attempt event cap atomic against concurrent reports
    // and a racing submit.
    let row = sqlx::query(
        "SELECT student_id::text AS student_id, status, \\
             quiz_id::text AS quiz_id \\
         FROM quiz_attempts \\
         WHERE id = $1::uuid AND center_id = $2::uuid \\
           AND deleted_at IS NULL \\
         FOR UPDATE",
    )
    .bind(&id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(attempt_not_found());
    };
    if row.try_get::<String, _>("student_id")? != caller.user_id() {
        return Err(attempt_not_found());
    }
    if row.try_get::<String, _>("status")? != "in_progress" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "Integrity events are only recorded while the attempt is in progress.",
        ));
    }
    let client_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM quiz_attempt_events \\
         WHERE attempt_id = $1::uuid AND source = 'client' \\
           AND deleted_at IS NULL",
    )
    .bind(&id)
    .fetch_one(&mut *tx)
    .await?;
    if client_events >= MAX_CLIENT_EVENTS_PER_ATTEMPT {
        return Err(ApiError::too_many_requests(
            "RATE_LIMIT_EXCEEDED",
            "Too many integrity events reported for this attempt.",
            60,
        ));
    }
    let event_id = insert_attempt_event_tx(
        &mut tx,
        &center_id,
        &id,
        &row.try_get::<String, _>("quiz_id")?,
        caller.user_id(),
        &event_type,
        "client",
        detail.as_deref(),
    )
    .await?;
    tx.commit().await?;
    let row = sqlx::query(
        "SELECT id::text AS id, attempt_id::text AS attempt_id, \\
             event_type, source, detail, \\
             occurred_at::text AS occurred_at \\
         FROM quiz_attempt_events WHERE id = $1::uuid",
    )
    .bind(&event_id)
    .fetch_one(&state.pool)
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(event_from_row(&row)?)))
}

#[utoipa::path(
    get,
    path = "/api/v1/quiz-attempts/{id}/events",
    tag = "exams",
    description = "Integrity log of one attempt in chronological order, paginated page/perPage (default 20, max 100): client signals reported while in progress plus server late-submission records. Staff (oversight roles, the class teacher) and the student themself may read it; a parent may not. Outside scope answers QUIZ_ATTEMPT_NOT_FOUND. Requires permission quiz-attempts:read.",
    params(("id" = String, Path, description = "Quiz attempt id"), AttemptEventsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of integrity events", body = Envelope<Vec<QuizAttemptEvent>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_attempt_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<AttemptEventsQuery>,
) -> Result<Json<Envelope<Vec<QuizAttemptEvent>>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "quiz-attempts:read", &ATTEMPT_READ_ROLES).await?;
    if uuid::Uuid::parse_str(&id).is_err() {
        return Err(attempt_not_found());
    }
    let row = sqlx::query(
        "SELECT a.student_id::text AS student_id, \\
             c.teacher_id::text AS class_teacher_id \\
         FROM quiz_attempts a JOIN classes c ON c.id = a.class_id \\
         WHERE a.id = $1::uuid AND a.center_id = $2::uuid \\
           AND a.deleted_at IS NULL",
    )
    .bind(&id)
    .bind(&center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(attempt_not_found());
    };
    let class_teacher_id: Option<String> = row.try_get("class_teacher_id")?;
    let staff = has_role(&roles, &ATTEMPT_OVERSIGHT_ROLES)
        || (has_role(&roles, &["TEACHER"])
            && class_teacher_id.as_deref() == Some(caller.user_id()));
    let own = has_role(&roles, &["STUDENT"])
        && row.try_get::<String, _>("student_id")? == caller.user_id();
    if !staff && !own {
        return Err(attempt_not_found());
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM quiz_attempt_events \\
         WHERE attempt_id = $1::uuid AND center_id = $2::uuid \\
           AND deleted_at IS NULL",
    )
    .bind(&id)
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(
        "SELECT id::text AS id, attempt_id::text AS attempt_id, \\
             event_type, source, detail, \\
             occurred_at::text AS occurred_at \\
         FROM quiz_attempt_events \\
         WHERE attempt_id = $1::uuid AND center_id = $2::uuid \\
           AND deleted_at IS NULL \\
         ORDER BY occurred_at ASC, id ASC \\
         LIMIT $3 OFFSET $4",
    )
    .bind(&id)
    .bind(&center_id)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut events = Vec::with_capacity(rows.len());
    for row in &rows {
        events.push(event_from_row(row)?);
    }
    Ok(Envelope::paged(events, page_meta(page, per_page, total)))
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(id: &str, difficulty: &str) -> SnapshotQuestion {
        SnapshotQuestion {
            question_id: id.to_string(),
            difficulty: difficulty.to_string(),
            question_type: "SINGLE_CHOICE".to_string(),
            topic: None,
            content: format!("Question {id}"),
            options: ["a", "b", "c", "d"]
                .iter()
                .map(|option| QuestionOption {
                    id: (*option).to_string(),
                    label: format!("Option {option}"),
                })
                .collect(),
            correct_option_ids: vec!["b".to_string()],
            accepted_answers: Vec::new(),
            explanation: Some("Because b.".to_string()),
            points: 1.0,
        }
    }

    fn bank() -> Vec<SnapshotQuestion> {
        let mut candidates = Vec::new();
        for index in 0..10 {
            candidates.push(snapshot(&format!("easy-{index}"), "EASY"));
            candidates.push(snapshot(&format!("medium-{index}"), "MEDIUM"));
            candidates.push(snapshot(&format!("hard-{index}"), "HARD"));
        }
        candidates
    }

    #[test]
    fn generate_paper_draws_exact_mix_without_duplicates() {
        let candidates = bank();
        let mut rng = PaperRng(42);
        let paper = generate_paper(&candidates, 5, 10, 5, &mut rng).expect("bank covers the mix");
        assert_eq!(paper.len(), 20, "paper holds the full mix");
        for (difficulty, expected) in [("EASY", 5), ("MEDIUM", 10), ("HARD", 5)] {
            assert_eq!(
                paper
                    .iter()
                    .filter(|question| question.difficulty == difficulty)
                    .count(),
                expected,
                "{difficulty} count matches the configuration"
            );
        }
        let mut ids: Vec<&str> = paper
            .iter()
            .map(|question| question.question_id.as_str())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 20, "no question is drawn twice");
        for question in &paper {
            let mut option_ids: Vec<&str> = question
                .options
                .iter()
                .map(|option| option.id.as_str())
                .collect();
            option_ids.sort_unstable();
            assert_eq!(
                option_ids,
                ["a", "b", "c", "d"],
                "shuffling keeps every option exactly once"
            );
        }
    }

    #[test]
    fn generate_paper_shuffles_per_seed() {
        let candidates = bank();
        let first =
            generate_paper(&candidates, 5, 5, 5, &mut PaperRng(1)).expect("bank covers the mix");
        let second =
            generate_paper(&candidates, 5, 5, 5, &mut PaperRng(2)).expect("bank covers the mix");
        let first_ids: Vec<&str> = first
            .iter()
            .map(|question| question.question_id.as_str())
            .collect();
        let second_ids: Vec<&str> = second
            .iter()
            .map(|question| question.question_id.as_str())
            .collect();
        assert_ne!(
            first_ids, second_ids,
            "two students receive differently ordered papers"
        );
        // The same seed reproduces the same paper, which is
        // what makes generation testable.
        let replay =
            generate_paper(&candidates, 5, 5, 5, &mut PaperRng(1)).expect("bank covers the mix");
        let replay_ids: Vec<&str> = replay
            .iter()
            .map(|question| question.question_id.as_str())
            .collect();
        assert_eq!(first_ids, replay_ids, "same seed, same paper");
    }

    #[test]
    fn generate_paper_reports_every_shortage() {
        let candidates = bank();
        let Err(shortages) = generate_paper(&candidates, 11, 10, 12, &mut PaperRng(7)) else {
            panic!("bank is short on easy and hard");
        };
        assert_eq!(shortages.len(), 2, "both short difficulties named");
        assert_eq!(shortages[0].difficulty, "EASY");
        assert_eq!(shortages[0].requested, 11);
        assert_eq!(shortages[0].available, 10);
        assert_eq!(shortages[1].difficulty, "HARD");
        let error = insufficient_error(&shortages);
        assert_eq!(error.code, "QUIZ_QUESTION_BANK_INSUFFICIENT");
        assert_eq!(error.status, StatusCode::UNPROCESSABLE_ENTITY);
        let details = error.details.expect("shortage details present");
        assert_eq!(details["shortages"][0]["difficulty"], "EASY");
    }

    #[test]
    fn student_paper_scrubs_the_answer_key() {
        let question = snapshot("easy-1", "EASY");
        let student_view = paper_question(&question, KeyReveal::Scrubbed, None, None);
        assert!(student_view.correct_option_ids.is_none());
        assert!(student_view.accepted_answers.is_none());
        assert!(student_view.explanation.is_none());
        let staff_view = paper_question(&question, KeyReveal::Revealed, None, None);
        assert_eq!(
            staff_view.correct_option_ids.as_deref(),
            Some(["b".to_string()].as_slice())
        );
    }

    fn answer(selected: &[&str], text: Option<&str>) -> AttemptAnswer {
        AttemptAnswer {
            question_id: "easy-1".to_string(),
            selected_option_ids: selected.iter().map(|id| (*id).to_string()).collect(),
            answer_text: text.map(str::to_string),
        }
    }

    #[test]
    fn grading_choice_questions_needs_the_exact_set() {
        let mut question = snapshot("easy-1", "EASY");
        assert!(grade_answer(&question, Some(&answer(&["b"], None))));
        assert!(!grade_answer(&question, Some(&answer(&["a"], None))));
        assert!(!grade_answer(&question, Some(&answer(&["b", "c"], None))));
        assert!(!grade_answer(&question, Some(&answer(&[], None))));
        assert!(!grade_answer(&question, None));

        question.question_type = "MULTIPLE_CHOICE".to_string();
        question.correct_option_ids = vec!["a".to_string(), "c".to_string()];
        assert!(grade_answer(&question, Some(&answer(&["c", "a"], None))));
        assert!(!grade_answer(&question, Some(&answer(&["a"], None))));
        assert!(!grade_answer(
            &question,
            Some(&answer(&["a", "c", "d"], None))
        ));
    }

    #[test]
    fn grading_short_answer_normalizes_text() {
        let mut question = snapshot("easy-1", "EASY");
        question.question_type = "SHORT_ANSWER".to_string();
        question.options = Vec::new();
        question.correct_option_ids = Vec::new();
        question.accepted_answers = vec!["Hà Nội".to_string(), "Ha Noi".to_string()];
        assert!(grade_answer(
            &question,
            Some(&answer(&[], Some("  hà   nội ")))
        ));
        assert!(grade_answer(&question, Some(&answer(&[], Some("HA NOI")))));
        assert!(!grade_answer(&question, Some(&answer(&[], Some("Huế")))));
        assert!(!grade_answer(&question, Some(&answer(&[], Some("  ")))));
        assert!(!grade_answer(&question, Some(&answer(&[], None))));
    }

    fn question_request() -> QuestionRequest {
        QuestionRequest {
            subject_id: "00000000-0000-4000-8000-000000000001".to_string(),
            topic: Some(" Vòng lặp ".to_string()),
            difficulty: "EASY".to_string(),
            question_type: "SINGLE_CHOICE".to_string(),
            content: "  2 + 2 = ? ".to_string(),
            options: ["a", "b"]
                .iter()
                .map(|id| QuestionOption {
                    id: (*id).to_string(),
                    label: format!("Đáp án {id}"),
                })
                .collect(),
            correct_option_ids: vec!["a".to_string()],
            accepted_answers: Vec::new(),
            explanation: None,
            points: Some(2.5),
            status: None,
        }
    }

    #[test]
    fn grade_paper_matches_the_submit_rule() {
        // The proctor force-submit (feature 93) grades with
        // this same helper, including the empty-answers case
        // of a student who never submitted anything.
        let paper = vec![snapshot("easy-1", "EASY"), snapshot("easy-2", "EASY")];
        let (score, correct) = grade_paper(&paper, &[answer(&["b"], None)]);
        assert_eq!((score, correct), (1.0, 1));
        let (score, correct) = grade_paper(&paper, &[]);
        assert_eq!((score, correct), (0.0, 0));
    }

    #[test]
    fn validate_question_accepts_each_shape() {
        let validated = validate_question(&question_request()).expect("single choice");
        assert_eq!(validated.topic.as_deref(), Some("Vòng lặp"));
        assert_eq!(validated.content, "2 + 2 = ?");
        assert_eq!(validated.status, "active");

        let mut request = question_request();
        request.question_type = "TRUE_FALSE".to_string();
        validate_question(&request).expect("true/false with two options");

        let mut request = question_request();
        request.question_type = "MULTIPLE_CHOICE".to_string();
        request.options.push(QuestionOption {
            id: "c".to_string(),
            label: "Đáp án c".to_string(),
        });
        request.correct_option_ids = vec!["a".to_string(), "c".to_string()];
        validate_question(&request).expect("multiple choice");

        let mut request = question_request();
        request.question_type = "SHORT_ANSWER".to_string();
        request.options = Vec::new();
        request.correct_option_ids = Vec::new();
        request.accepted_answers = vec!["4".to_string(), " 4 ".to_string()];
        let validated = validate_question(&request).expect("short answer");
        assert_eq!(
            validated.accepted_answers.len(),
            1,
            "duplicate accepted answers collapse"
        );
    }

    #[test]
    fn validate_question_rejects_broken_keys() {
        let mut request = question_request();
        request.correct_option_ids = vec!["a".to_string(), "b".to_string()];
        assert!(
            validate_question(&request).is_err(),
            "single choice, two correct"
        );

        let mut request = question_request();
        request.correct_option_ids = vec!["z".to_string()];
        assert!(
            validate_question(&request).is_err(),
            "correct id not an option"
        );

        let mut request = question_request();
        request.question_type = "MULTIPLE_CHOICE".to_string();
        request.correct_option_ids = vec!["a".to_string(), "b".to_string()];
        assert!(validate_question(&request).is_err(), "every option correct");

        let mut request = question_request();
        request.question_type = "TRUE_FALSE".to_string();
        request.options.push(QuestionOption {
            id: "c".to_string(),
            label: "Đáp án c".to_string(),
        });
        assert!(
            validate_question(&request).is_err(),
            "true/false needs two options"
        );

        let mut request = question_request();
        request.options[1].label = request.options[0].label.clone();
        assert!(validate_question(&request).is_err(), "duplicate labels");

        let mut request = question_request();
        request.question_type = "SHORT_ANSWER".to_string();
        assert!(
            validate_question(&request).is_err(),
            "short answer with options"
        );

        let mut request = question_request();
        request.difficulty = "EXTREME".to_string();
        assert!(validate_question(&request).is_err(), "unknown difficulty");

        let mut request = question_request();
        request.points = Some(0.0);
        assert!(validate_question(&request).is_err(), "zero points");
    }

    #[test]
    fn validate_client_event_accepts_signals_and_rejects_server_types() {
        for event_type in CLIENT_EVENT_TYPES {
            let request = ReportAttemptEventRequest {
                event_type: event_type.to_string(),
                detail: Some("  context  ".to_string()),
            };
            let (validated, detail) = validate_client_event(&request).expect("client signal");
            assert_eq!(validated, event_type);
            assert_eq!(detail.as_deref(), Some("context"));
        }
        // A client can never forge a server late-submission
        // record, and unknown types are refused.
        for event_type in ["late_submission", "late_submission_rejected", "camera_off"] {
            let request = ReportAttemptEventRequest {
                event_type: event_type.to_string(),
                detail: None,
            };
            assert!(validate_client_event(&request).is_err(), "{event_type}");
        }
        let request = ReportAttemptEventRequest {
            event_type: "tab_hidden".to_string(),
            detail: Some("x".repeat(MAX_EVENT_DETAIL_CHARS + 1)),
        };
        assert!(validate_client_event(&request).is_err(), "detail cap");
    }

    #[test]
    fn validate_mix_and_timestamp() {
        assert!(validate_mix(5, 10, 5).is_ok());
        assert!(validate_mix(0, 0, 0).is_err(), "empty paper");
        assert!(validate_mix(201, 0, 0).is_err(), "over the cap");
        assert!(validate_mix(-1, 2, 0).is_err(), "negative count");
        assert!(validate_timestamp("2026-12-17T10:00:00+07:00", "x").is_ok());
        assert!(validate_timestamp("2026-13-17T10:00:00+07:00", "x").is_err());
        assert!(validate_timestamp("17/12/2026 10:00", "x").is_err());
    }
}
