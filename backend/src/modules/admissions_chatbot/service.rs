//! Service layer for the admissions chatbot
//! (feature 69): per-center FAQs with a draft /
//! published / archived lifecycle and an
//! internal conversation ledger (open /
//! escalated / closed). A visitor message is
//! matched locally and deterministically
//! against the published FAQs -- keyword
//! phrases first, then question-token overlap
//! -- the best match answers as the bot, and no
//! match escalates to staff. Handlers
//! authenticate and check the permission; this
//! layer re-checks the matrix role from the
//! caller's roles, so a custom role holding a
//! permission alone reaches nothing.
//!
//! Boundary: no external AI provider is
//! called, no public widget is exposed,
//! nothing is sent outside the system and no
//! visitor name, phone number or email is
//! collected. CRM leads keep the contact
//! details and the sales funnel; landing pages
//! keep the public pages and form submissions.
//! An escalated conversation creates no lead.
//!
//! Assumptions pending the owner's word: the
//! FAQ topics, the channel labels, the
//! keyword-first deterministic matching, the
//! publish gate (at least one keyword), staff
//! replies clearing an escalation back to
//! open, and the roles.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::admissions_chatbot::repository::{
    self, ConversationRow, FaqFields, FaqRow, MatchCandidate, MessageFields, MessageRow, SummaryRow,
};

pub const FAQ_TOPICS: [&str; 8] = [
    "tuition",
    "schedule",
    "courses",
    "enrollment",
    "trial",
    "location",
    "policies",
    "other",
];
pub const FAQ_STATUSES: [&str; 3] = ["draft", "published", "archived"];
pub const CHANNELS: [&str; 5] = ["internal", "website", "facebook", "zalo", "other"];
pub const CONVERSATION_STATUSES: [&str; 3] = ["open", "escalated", "closed"];
pub const SENDER_KINDS: [&str; 2] = ["visitor", "staff"];

/// Roles that may read FAQs, conversations and
/// messages, and work the conversation queue.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage the FAQ knowledge
/// base. Coordinators answer escalations but
/// do not publish bot answers.
const FAQ_MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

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

    pub fn is_faq_manager(&self) -> bool {
        self.has_role(&FAQ_MANAGER_ROLES)
    }
}

fn require_reader(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_reader() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

fn require_faq_manager(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_faq_manager() {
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

fn faq_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "ADMISSIONS_CHATBOT_FAQ_NOT_FOUND",
        "The requested admissions chatbot FAQ does not exist.",
    )
}

fn conversation_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "ADMISSIONS_CHATBOT_CONVERSATION_NOT_FOUND",
        "The requested admissions chatbot conversation does not exist.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "ADMISSIONS_CHATBOT_INVALID_TRANSITION",
        "The FAQ or conversation cannot move to that state from its current state.",
    )
}

fn question_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "ADMISSIONS_CHATBOT_FAQ_QUESTION_ALREADY_EXISTS",
        "Another FAQ of this center already holds that question.",
    )
}

fn faq_not_ready() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "ADMISSIONS_CHATBOT_FAQ_NOT_READY",
        "Add at least one keyword before publishing the FAQ, so the bot can match it.",
    )
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

/// One FAQ stated by staff. Keywords are the
/// phrases the deterministic matcher looks for
/// in a visitor message.
pub struct FaqInput {
    pub topic: Option<String>,
    pub question: String,
    pub answer: String,
    pub keywords: Option<Vec<String>>,
    pub priority: Option<i32>,
}

/// A requested FAQ lifecycle move.
pub struct FaqStatusInput {
    pub status: String,
}

/// One internal conversation to open. Only a
/// channel label and an optional staff assignee
/// are recorded; no visitor contact details
/// exist in this slice.
pub struct ConversationInput {
    pub channel: Option<String>,
    pub assigned_to: Option<String>,
}

/// One message recorded into a conversation:
/// either a visitor message (matched against
/// the published FAQs) or a staff reply.
pub struct MessageInput {
    pub sender_kind: Option<String>,
    pub body: String,
}

/// A manual escalation, optionally handing the
/// conversation to a named staff member.
pub struct EscalateInput {
    pub assigned_to: Option<String>,
}

/// The outcome of recording one message: the
/// conversation after the move, the recorded
/// message, the bot reply when a FAQ matched,
/// and whether the conversation now waits for
/// staff.
#[derive(Debug)]
pub struct MessageExchange {
    pub conversation: ConversationRow,
    pub message: MessageRow,
    pub bot_message: Option<MessageRow>,
    pub escalated: bool,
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

fn clean_choice(
    value: Option<String>,
    allowed: &[&str],
    default: &str,
    message: &'static str,
) -> Result<String, ApiError> {
    match value {
        None => Ok(default.to_string()),
        Some(raw) => clean_required_choice(&raw, allowed, message),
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
    match value {
        None => Ok(None),
        Some(raw) if raw.trim().is_empty() => Ok(None),
        Some(raw) => parse_id(raw.trim())
            .map(Some)
            .map_err(|_| ApiError::validation(message)),
    }
}

/// Keywords are trimmed, lowercased,
/// deduplicated and capped: at most 20 phrases
/// of 1-80 characters each. A draft FAQ may
/// hold none; publishing requires at least one.
pub fn clean_keywords(value: Option<Vec<String>>) -> Result<Vec<String>, ApiError> {
    let mut cleaned: Vec<String> = Vec::new();
    for raw in value.unwrap_or_default() {
        let keyword = raw.trim().to_lowercase();
        if keyword.is_empty() {
            continue;
        }
        if keyword.chars().count() > 80 {
            return Err(ApiError::validation(
                "each keyword must be at most 80 characters.",
            ));
        }
        if !cleaned.contains(&keyword) {
            cleaned.push(keyword);
        }
    }
    if cleaned.len() > 20 {
        return Err(ApiError::validation(
            "keywords must hold at most 20 phrases.",
        ));
    }
    Ok(cleaned)
}

async fn validate_faq_fields(
    pool: &PgPool,
    caller: &Caller,
    input: FaqInput,
    except_id: Option<&str>,
) -> Result<FaqFields, ApiError> {
    let question = clean_label(&input.question, 500, "question must be 1-500 characters.")?;
    if repository::question_taken(pool, &caller.center_id, &question, except_id).await? {
        return Err(question_already_exists());
    }
    let priority = input.priority.unwrap_or(100);
    if !(0..=1000).contains(&priority) {
        return Err(ApiError::validation("priority must be between 0 and 1000."));
    }
    Ok(FaqFields {
        topic: clean_choice(
            input.topic,
            &FAQ_TOPICS,
            "other",
            "topic must be tuition, schedule, courses, enrollment, trial, location, policies or other.",
        )?,
        question,
        answer: clean_label(&input.answer, 4000, "answer must be 1-4000 characters.")?,
        keywords: clean_keywords(input.keywords)?,
        priority,
    })
}

// ---------------------------------------------------------------------
// Deterministic matching
// ---------------------------------------------------------------------

/// Folds one character to its unaccented
/// lowercase base, so a visitor typing without
/// Vietnamese diacritics still matches staff
/// keywords written with them, and the other
/// way round.
fn fold_char(ch: char) -> Option<char> {
    let folded = match ch {
        'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ' | 'ẩ'
        | 'ẫ' | 'ậ' => 'a',
        'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' => 'e',
        'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' => 'i',
        'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ' | 'ở'
        | 'ỡ' | 'ợ' => 'o',
        'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' => 'u',
        'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
        'đ' => 'd',
        other => other,
    };
    if folded.is_alphanumeric() {
        Some(folded)
    } else {
        None
    }
}

/// Normalizes text for matching: lowercase,
/// diacritics folded, punctuation becomes
/// spaces, runs of spaces collapse. The same
/// normalization applies to the visitor
/// message, the keywords and the FAQ question,
/// which is what makes the match deterministic.
pub fn normalize_for_match(value: &str) -> String {
    let mut normalized = String::with_capacity(value.len());
    for ch in value.to_lowercase().chars() {
        match fold_char(ch) {
            Some(folded) => normalized.push(folded),
            None => normalized.push(' '),
        }
    }
    normalized.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Vietnamese function words that carry no
/// topic signal for question-token overlap.
const STOPWORDS: [&str; 24] = [
    "la", "cua", "cho", "co", "khong", "em", "anh", "chi", "minh", "toi", "ban", "xin", "hoi",
    "ve", "va", "cac", "mot", "nhu", "the", "nao", "duoc", "thi", "o", "tai",
];

fn content_tokens(normalized: &str) -> Vec<&str> {
    normalized
        .split_whitespace()
        .filter(|token| token.chars().count() >= 3 && !STOPWORDS.contains(token))
        .collect()
}

/// Scores one FAQ against one visitor message.
/// A keyword phrase found in the message is the
/// strong signal (10 points plus 2 per extra
/// word of the phrase, so a longer, more
/// specific phrase wins); shared content tokens
/// with the FAQ question add 2 points each as
/// the weak signal.
pub fn score_faq(message: &str, question: &str, keywords: &[String]) -> i32 {
    let normalized_message = normalize_for_match(message);
    if normalized_message.is_empty() {
        return 0;
    }
    let padded = format!(" {normalized_message} ");
    let mut score = 0;
    for keyword in keywords {
        let phrase = normalize_for_match(keyword);
        if phrase.is_empty() {
            continue;
        }
        if padded.contains(&format!(" {phrase} ")) {
            let words = i32::try_from(phrase.split_whitespace().count()).unwrap_or(i32::MAX);
            score += 10 + 2 * (words - 1).max(0);
        }
    }
    let message_tokens = content_tokens(&normalized_message);
    let normalized_question = normalize_for_match(question);
    let mut counted: Vec<&str> = Vec::new();
    for token in content_tokens(&normalized_question) {
        if message_tokens.contains(&token) && !counted.contains(&token) {
            counted.push(token);
            score += 2;
        }
    }
    score
}

/// A FAQ answers only at or above this score:
/// one keyword phrase (10+) always qualifies,
/// question-token overlap alone needs at least
/// five shared content tokens.
pub const MATCH_THRESHOLD: i32 = 10;

/// Picks the best published FAQ for one visitor
/// message. Candidates arrive in tie-break
/// order (priority, creation, id) and only a
/// strictly higher score replaces the current
/// best, so equal scores resolve
/// deterministically to the earliest candidate.
pub fn pick_best_match<'a>(
    message: &str,
    candidates: &'a [MatchCandidate],
) -> Option<(&'a MatchCandidate, i32)> {
    let mut best: Option<(&MatchCandidate, i32)> = None;
    for candidate in candidates {
        let score = score_faq(message, &candidate.question, &candidate.keywords);
        if score >= MATCH_THRESHOLD && best.is_none_or(|(_, best_score)| score > best_score) {
            best = Some((candidate, score));
        }
    }
    best
}

// ---------------------------------------------------------------------
// FAQs
// ---------------------------------------------------------------------

pub async fn list_faqs(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    topic: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<FaqRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &FAQ_STATUSES,
            "status must be draft, published or archived.",
        )?;
    }
    if let Some(topic) = topic {
        clean_required_choice(
            topic,
            &FAQ_TOPICS,
            "topic must be tuition, schedule, courses, enrollment, trial, location, policies or other.",
        )?;
    }
    repository::list_faqs(pool, &caller.center_id, status, topic, limit, offset).await
}

pub async fn get_faq(pool: &PgPool, caller: &Caller, faq_id: &str) -> Result<FaqRow, ApiError> {
    require_reader(caller)?;
    let faq_id = parse_id(faq_id).map_err(|_| faq_not_found())?;
    repository::get_faq(pool, &caller.center_id, &faq_id)
        .await?
        .ok_or_else(faq_not_found)
}

pub async fn create_faq(
    pool: &PgPool,
    caller: &Caller,
    input: FaqInput,
) -> Result<FaqRow, ApiError> {
    require_faq_manager(caller)?;
    let fields = validate_faq_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let faq_id =
        repository::insert_faq_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "admissions_chatbot.faq_created",
        "admissions_chatbot_faq",
        &faq_id,
        serde_json::json!({
            "topic": fields.topic,
            "status": "draft",
            "keywordsCount": fields.keywords.len(),
            "priority": fields.priority,
        }),
    )
    .await?;
    tx.commit().await?;
    get_faq(pool, caller, &faq_id).await
}

/// Replaces one FAQ. An archived FAQ is frozen
/// history; bring it back to draft before
/// editing. A published FAQ may be edited in
/// place and the bot answers with the new text
/// from the next message.
pub async fn update_faq(
    pool: &PgPool,
    caller: &Caller,
    faq_id: &str,
    input: FaqInput,
) -> Result<FaqRow, ApiError> {
    require_faq_manager(caller)?;
    let faq_id = parse_id(faq_id).map_err(|_| faq_not_found())?;
    let fields = validate_faq_fields(pool, caller, input, Some(&faq_id)).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_faq_tx(&mut tx, &caller.center_id, &faq_id)
        .await?
        .ok_or_else(faq_not_found)?;
    if locked.status == "archived" {
        return Err(invalid_transition());
    }
    if locked.status == "published" && fields.keywords.is_empty() {
        return Err(faq_not_ready());
    }
    repository::update_faq_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &faq_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "admissions_chatbot.faq_updated",
        "admissions_chatbot_faq",
        &faq_id,
        serde_json::json!({
            "topic": fields.topic,
            "status": locked.status,
            "keywordsCount": fields.keywords.len(),
            "priority": fields.priority,
        }),
    )
    .await?;
    tx.commit().await?;
    get_faq(pool, caller, &faq_id).await
}

/// Moves one FAQ through its lifecycle:
/// draft -> published (needs at least one
/// keyword) -> archived, draft -> archived,
/// published -> draft (unpublish) and
/// archived -> draft (revive). Every other
/// move, including staying in place, is an
/// invalid transition.
pub async fn set_faq_status(
    pool: &PgPool,
    caller: &Caller,
    faq_id: &str,
    input: FaqStatusInput,
) -> Result<FaqRow, ApiError> {
    require_faq_manager(caller)?;
    let target = clean_required_choice(
        &input.status,
        &FAQ_STATUSES,
        "status must be draft, published or archived.",
    )?;
    let faq_id = parse_id(faq_id).map_err(|_| faq_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_faq_tx(&mut tx, &caller.center_id, &faq_id)
        .await?
        .ok_or_else(faq_not_found)?;
    let allowed = matches!(
        (locked.status.as_str(), target.as_str()),
        ("draft", "published" | "archived")
            | ("published", "draft" | "archived")
            | ("archived", "draft")
    );
    if !allowed {
        return Err(invalid_transition());
    }
    if target == "published" && locked.keywords_count < 1 {
        return Err(faq_not_ready());
    }
    repository::set_faq_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &faq_id,
        &target,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "admissions_chatbot.faq_status_changed",
        "admissions_chatbot_faq",
        &faq_id,
        serde_json::json!({
            "topic": locked.topic,
            "fromStatus": locked.status,
            "status": target,
            "keywordsCount": locked.keywords_count,
        }),
    )
    .await?;
    tx.commit().await?;
    get_faq(pool, caller, &faq_id).await
}

/// Soft-deletes one draft or archived FAQ. A
/// published FAQ must be unpublished or
/// archived first, so the bot never loses an
/// answer silently; past bot messages keep
/// citing the deleted FAQ as history.
pub async fn delete_faq(pool: &PgPool, caller: &Caller, faq_id: &str) -> Result<FaqRow, ApiError> {
    require_faq_manager(caller)?;
    let faq_id = parse_id(faq_id).map_err(|_| faq_not_found())?;
    let faq = get_faq(pool, caller, &faq_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_faq_tx(&mut tx, &caller.center_id, &faq_id)
        .await?
        .ok_or_else(faq_not_found)?;
    if !matches!(locked.status.as_str(), "draft" | "archived") {
        return Err(invalid_transition());
    }
    repository::delete_faq_tx(&mut tx, &caller.center_id, &caller.user_id, &faq_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "admissions_chatbot.faq_deleted",
        "admissions_chatbot_faq",
        &faq_id,
        serde_json::json!({
            "topic": locked.topic,
            "status": locked.status,
            "keywordsCount": locked.keywords_count,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(faq)
}

// ---------------------------------------------------------------------
// Conversations and messages
// ---------------------------------------------------------------------

pub async fn list_conversations(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    channel: Option<&str>,
    assigned_to: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ConversationRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &CONVERSATION_STATUSES,
            "status must be open, escalated or closed.",
        )?;
    }
    if let Some(channel) = channel {
        clean_required_choice(
            channel,
            &CHANNELS,
            "channel must be internal, website, facebook, zalo or other.",
        )?;
    }
    let assigned_to = match assigned_to {
        None => None,
        Some(raw) => {
            Some(parse_id(raw).map_err(|_| ApiError::validation("assignedTo must be a user id."))?)
        }
    };
    repository::list_conversations(
        pool,
        &caller.center_id,
        status,
        channel,
        assigned_to.as_deref(),
        limit,
        offset,
    )
    .await
}

pub async fn get_conversation(
    pool: &PgPool,
    caller: &Caller,
    conversation_id: &str,
) -> Result<ConversationRow, ApiError> {
    require_reader(caller)?;
    let conversation_id = parse_id(conversation_id).map_err(|_| conversation_not_found())?;
    repository::get_conversation(pool, &caller.center_id, &conversation_id)
        .await?
        .ok_or_else(conversation_not_found)
}

async fn require_assignee(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    assigned_to: Option<&str>,
) -> Result<(), ApiError> {
    let Some(assigned_to) = assigned_to else {
        return Ok(());
    };
    if repository::assignee_is_reader_tx(tx, &caller.center_id, assigned_to).await? {
        Ok(())
    } else {
        Err(ApiError::validation(
            "assignedTo must be an active staff account of this center.",
        ))
    }
}

pub async fn create_conversation(
    pool: &PgPool,
    caller: &Caller,
    input: ConversationInput,
) -> Result<ConversationRow, ApiError> {
    require_reader(caller)?;
    let channel = clean_choice(
        input.channel,
        &CHANNELS,
        "internal",
        "channel must be internal, website, facebook, zalo or other.",
    )?;
    let assigned_to = clean_optional_id(
        input.assigned_to,
        "assignedTo must be an active staff account of this center.",
    )?;
    let mut tx = pool.begin().await?;
    require_assignee(&mut tx, caller, assigned_to.as_deref()).await?;
    let conversation_id = repository::insert_conversation_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &channel,
        assigned_to.as_deref(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "admissions_chatbot.conversation_created",
        "admissions_chatbot_conversation",
        &conversation_id,
        serde_json::json!({
            "channel": channel,
            "status": "open",
            "hasAssignee": assigned_to.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_conversation(pool, caller, &conversation_id).await
}

pub async fn list_messages(
    pool: &PgPool,
    caller: &Caller,
    conversation_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MessageRow>, i64), ApiError> {
    require_reader(caller)?;
    let conversation = get_conversation(pool, caller, conversation_id).await?;
    repository::list_messages(pool, &caller.center_id, &conversation.id, limit, offset).await
}

/// Records one message into a conversation.
///
/// A visitor message is matched against the
/// published FAQs inside the same transaction:
/// the best match at or above the threshold is
/// appended as the bot reply (citing the FAQ
/// and score, and counting the match on the
/// FAQ); no match escalates the conversation
/// to staff instead of inventing an answer. A
/// staff reply is appended as-is and clears an
/// escalation back to open. A closed
/// conversation accepts no message until it is
/// reopened. Nothing is sent outside the
/// system either way.
pub async fn record_message(
    pool: &PgPool,
    caller: &Caller,
    conversation_id: &str,
    input: MessageInput,
) -> Result<MessageExchange, ApiError> {
    require_reader(caller)?;
    let sender_kind = clean_choice(
        input.sender_kind,
        &SENDER_KINDS,
        "visitor",
        "senderKind must be visitor or staff.",
    )?;
    let body = clean_label(&input.body, 2000, "body must be 1-2000 characters.")?;
    let conversation_id = parse_id(conversation_id).map_err(|_| conversation_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_conversation_tx(&mut tx, &caller.center_id, &conversation_id)
        .await?
        .ok_or_else(conversation_not_found)?;
    if locked.status == "closed" {
        return Err(invalid_transition());
    }
    let mut sequence_no = locked.next_sequence_no;
    let message_id = repository::insert_message_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &conversation_id,
        &MessageFields {
            sequence_no,
            sender_kind: sender_kind.clone(),
            body: body.clone(),
            matched_faq_id: None,
            match_score: None,
            staff_user_id: (sender_kind == "staff").then(|| caller.user_id.clone()),
        },
    )
    .await?;
    sequence_no += 1;

    let mut bot_message_id: Option<String> = None;
    let mut matched_faq_id: Option<String> = None;
    let mut match_score: Option<i32> = None;
    let mut escalated = locked.status == "escalated";
    if sender_kind == "visitor" {
        let candidates = repository::published_candidates_tx(&mut tx, &caller.center_id).await?;
        if let Some((candidate, score)) = pick_best_match(&body, &candidates) {
            bot_message_id = Some(
                repository::insert_message_tx(
                    &mut tx,
                    &caller.center_id,
                    &caller.user_id,
                    &conversation_id,
                    &MessageFields {
                        sequence_no,
                        sender_kind: "bot".to_string(),
                        body: candidate.answer.clone(),
                        matched_faq_id: Some(candidate.id.clone()),
                        match_score: Some(score),
                        staff_user_id: None,
                    },
                )
                .await?,
            );
            repository::record_faq_match_tx(&mut tx, &caller.center_id, &candidate.id).await?;
            matched_faq_id = Some(candidate.id.clone());
            match_score = Some(score);
        } else {
            // No published FAQ answers this:
            // hand the conversation to staff
            // rather than guessing.
            repository::set_conversation_state_tx(
                &mut tx,
                &caller.center_id,
                &caller.user_id,
                &conversation_id,
                "escalated",
                None,
            )
            .await?;
            escalated = true;
        }
    } else if escalated {
        // A staff reply works the escalation:
        // the conversation returns to open.
        repository::set_conversation_state_tx(
            &mut tx,
            &caller.center_id,
            &caller.user_id,
            &conversation_id,
            "open",
            None,
        )
        .await?;
        escalated = false;
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "admissions_chatbot.message_recorded",
        "admissions_chatbot_conversation",
        &conversation_id,
        serde_json::json!({
            "channel": locked.channel,
            "senderKind": sender_kind,
            "botReplied": bot_message_id.is_some(),
            "matchedFaqId": matched_faq_id,
            "matchScore": match_score,
            "escalated": escalated,
        }),
    )
    .await?;
    tx.commit().await?;

    let conversation = get_conversation(pool, caller, &conversation_id).await?;
    let message = repository::get_message(pool, &caller.center_id, &message_id)
        .await?
        .ok_or_else(conversation_not_found)?;
    let bot_message = match bot_message_id {
        None => None,
        Some(id) => repository::get_message(pool, &caller.center_id, &id).await?,
    };
    Ok(MessageExchange {
        conversation,
        message,
        bot_message,
        escalated,
    })
}

/// Manually escalates an open conversation to
/// staff, optionally naming the assignee. An
/// already escalated conversation may be
/// re-escalated only to hand it to an assignee.
pub async fn escalate_conversation(
    pool: &PgPool,
    caller: &Caller,
    conversation_id: &str,
    input: EscalateInput,
) -> Result<ConversationRow, ApiError> {
    require_reader(caller)?;
    let assigned_to = clean_optional_id(
        input.assigned_to,
        "assignedTo must be an active staff account of this center.",
    )?;
    let conversation_id = parse_id(conversation_id).map_err(|_| conversation_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_conversation_tx(&mut tx, &caller.center_id, &conversation_id)
        .await?
        .ok_or_else(conversation_not_found)?;
    if locked.status == "closed" || (locked.status == "escalated" && assigned_to.is_none()) {
        return Err(invalid_transition());
    }
    require_assignee(&mut tx, caller, assigned_to.as_deref()).await?;
    repository::set_conversation_state_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &conversation_id,
        "escalated",
        assigned_to.as_deref().map(Some),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "admissions_chatbot.conversation_escalated",
        "admissions_chatbot_conversation",
        &conversation_id,
        serde_json::json!({
            "channel": locked.channel,
            "fromStatus": locked.status,
            "status": "escalated",
            "hasAssignee": assigned_to.is_some() || locked.assigned_to.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_conversation(pool, caller, &conversation_id).await
}

async fn move_conversation(
    pool: &PgPool,
    caller: &Caller,
    conversation_id: &str,
    target: &str,
    allowed_from: &[&str],
    action: &str,
) -> Result<ConversationRow, ApiError> {
    require_reader(caller)?;
    let conversation_id = parse_id(conversation_id).map_err(|_| conversation_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_conversation_tx(&mut tx, &caller.center_id, &conversation_id)
        .await?
        .ok_or_else(conversation_not_found)?;
    if !allowed_from.contains(&locked.status.as_str()) {
        return Err(invalid_transition());
    }
    repository::set_conversation_state_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &conversation_id,
        target,
        None,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        action,
        "admissions_chatbot_conversation",
        &conversation_id,
        serde_json::json!({
            "channel": locked.channel,
            "fromStatus": locked.status,
            "status": target,
            "hasAssignee": locked.assigned_to.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_conversation(pool, caller, &conversation_id).await
}

/// Closes an open or escalated conversation.
/// The ledger stays as history.
pub async fn close_conversation(
    pool: &PgPool,
    caller: &Caller,
    conversation_id: &str,
) -> Result<ConversationRow, ApiError> {
    move_conversation(
        pool,
        caller,
        conversation_id,
        "closed",
        &["open", "escalated"],
        "admissions_chatbot.conversation_closed",
    )
    .await
}

/// Reopens a closed conversation back to open.
pub async fn reopen_conversation(
    pool: &PgPool,
    caller: &Caller,
    conversation_id: &str,
) -> Result<ConversationRow, ApiError> {
    move_conversation(
        pool,
        caller,
        conversation_id,
        "open",
        &["closed"],
        "admissions_chatbot.conversation_reopened",
    )
    .await
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, question: &str, keywords: &[&str]) -> MatchCandidate {
        MatchCandidate {
            id: id.to_string(),
            question: question.to_string(),
            answer: format!("Answer {id}"),
            keywords: keywords
                .iter()
                .map(std::string::ToString::to_string)
                .collect(),
        }
    }

    #[test]
    fn normalization_folds_vietnamese_diacritics() {
        assert_eq!(
            normalize_for_match("Học phí khóa IELTS là bao nhiêu?"),
            "hoc phi khoa ielts la bao nhieu"
        );
        assert_eq!(
            normalize_for_match("  ĐĂNG   KÝ học thử! "),
            "dang ky hoc thu"
        );
        assert_eq!(normalize_for_match("?!..."), "");
    }

    #[test]
    fn keyword_phrase_matches_without_diacritics() {
        let score = score_faq(
            "Cho em hoi hoc phi khoa ielts a",
            "Học phí khóa IELTS là bao nhiêu?",
            &["học phí".to_string()],
        );
        // Keyword phrase 10 + 2, plus the shared
        // content tokens hoc/phi/khoa/ielts (8).
        assert_eq!(score, 20);
        assert!(score >= MATCH_THRESHOLD);
    }

    #[test]
    fn longer_keyword_phrase_scores_higher() {
        let short = score_faq("hoc phi the nao", "Câu hỏi khác", &["học phí".to_string()]);
        let long = score_faq(
            "hoc phi khoa ielts the nao",
            "Câu hỏi khác",
            &["học phí khóa ielts".to_string()],
        );
        assert!(long > short);
    }

    #[test]
    fn weak_overlap_stays_below_threshold() {
        // One shared content token is not an
        // answer: the conversation must escalate.
        let score = score_faq(
            "Trung tam co cho de xe khong a",
            "Học phí khóa IELTS là bao nhiêu?",
            &["học phí".to_string()],
        );
        assert!(score < MATCH_THRESHOLD);
        assert_eq!(score_faq("", "Học phí?", &["học phí".to_string()]), 0);
    }

    #[test]
    fn best_match_is_deterministic_on_ties() {
        let candidates = vec![
            candidate("first", "Học phí?", &["học phí"]),
            candidate("second", "Học phí?", &["học phí"]),
            candidate("third", "Lịch học?", &["lịch học"]),
        ];
        let (best, _) = pick_best_match("hoc phi bao nhieu", &candidates).expect("keyword match");
        assert_eq!(best.id, "first");
        assert!(pick_best_match("cho de xe o dau", &candidates).is_none());
    }

    #[test]
    fn keyword_cleaning_deduplicates_and_caps() {
        let cleaned = clean_keywords(Some(vec![
            " Học Phí ".to_string(),
            "học phí".to_string(),
            String::new(),
            "đăng ký".to_string(),
        ]))
        .expect("keywords clean");
        assert_eq!(cleaned, vec!["học phí".to_string(), "đăng ký".to_string()]);
        assert_eq!(clean_keywords(None).expect("none"), Vec::<String>::new());
        let too_many: Vec<String> = (0..21).map(|index| format!("keyword {index}")).collect();
        assert!(clean_keywords(Some(too_many)).is_err());
        assert!(clean_keywords(Some(vec!["x".repeat(81)])).is_err());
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
        manager_id: String,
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
        let slug = format!("admissions-chatbot-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Admissions Chatbot Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [
            ("manager", "ACADEMIC_MANAGER"),
            ("coordinator", "CLASS_COORDINATOR"),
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
            manager_id: user_ids[0].clone(),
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

    fn tuition_faq() -> FaqInput {
        FaqInput {
            topic: Some("tuition".to_string()),
            question: "Học phí khóa IELTS là bao nhiêu?".to_string(),
            answer: "Học phí khóa IELTS là 6.000.000 đồng một khóa.".to_string(),
            keywords: Some(vec![
                "học phí".to_string(),
                "học phí khóa ielts".to_string(),
            ]),
            priority: Some(10),
        }
    }

    fn visitor(body: &str) -> MessageInput {
        MessageInput {
            sender_kind: Some("visitor".to_string()),
            body: body.to_string(),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn faq_lifecycle_and_bot_match_flow() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // Coordinators work conversations but
        // never manage the FAQ knowledge base.
        let denied = create_faq(&pool, &coordinator, tuition_faq())
            .await
            .expect_err("coordinator cannot manage FAQs");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let faq = create_faq(&pool, &manager, tuition_faq())
            .await
            .expect("create FAQ");
        assert_eq!(faq.status, "draft");
        let duplicate = create_faq(&pool, &manager, tuition_faq())
            .await
            .expect_err("duplicate question rejected");
        assert_eq!(
            duplicate.code,
            "ADMISSIONS_CHATBOT_FAQ_QUESTION_ALREADY_EXISTS"
        );

        // A keyword-less draft cannot publish.
        let bare = create_faq(
            &pool,
            &manager,
            FaqInput {
                topic: None,
                question: "Trung tâm mở cửa mấy giờ?".to_string(),
                answer: "Trung tâm mở cửa từ 8 giờ.".to_string(),
                keywords: None,
                priority: None,
            },
        )
        .await
        .expect("create keyword-less FAQ");
        let not_ready = set_faq_status(
            &pool,
            &manager,
            &bare.id,
            FaqStatusInput {
                status: "published".to_string(),
            },
        )
        .await
        .expect_err("keyword-less FAQ cannot publish");
        assert_eq!(not_ready.code, "ADMISSIONS_CHATBOT_FAQ_NOT_READY");
        delete_faq(&pool, &manager, &bare.id)
            .await
            .expect("delete draft FAQ");

        // A draft FAQ never answers: the visitor
        // message escalates instead.
        let conversation = create_conversation(
            &pool,
            &coordinator,
            ConversationInput {
                channel: Some("website".to_string()),
                assigned_to: None,
            },
        )
        .await
        .expect("open conversation");
        let escalated = record_message(
            &pool,
            &coordinator,
            &conversation.id,
            visitor("Cho em hỏi học phí khóa IELTS ạ"),
        )
        .await
        .expect("record visitor message");
        assert!(escalated.bot_message.is_none());
        assert!(escalated.escalated);
        assert_eq!(escalated.conversation.status, "escalated");
        assert!(escalated.conversation.escalated_at.is_some());

        // Publishing makes the same question
        // answerable, diacritics or not, and the
        // bot reply cites the FAQ.
        let published = set_faq_status(
            &pool,
            &manager,
            &faq.id,
            FaqStatusInput {
                status: "published".to_string(),
            },
        )
        .await
        .expect("publish FAQ");
        assert!(published.published_at.is_some());
        let answered = record_message(
            &pool,
            &coordinator,
            &conversation.id,
            visitor("hoc phi khoa ielts bao nhieu a"),
        )
        .await
        .expect("record matching visitor message");
        let bot = answered.bot_message.expect("bot replies");
        assert_eq!(bot.sender_kind, "bot");
        assert_eq!(bot.matched_faq_id.as_deref(), Some(faq.id.as_str()));
        assert!(bot.match_score.expect("match score") >= MATCH_THRESHOLD);
        assert_eq!(bot.sequence_no, answered.message.sequence_no + 1);
        let counted = get_faq(&pool, &manager, &faq.id)
            .await
            .expect("FAQ after match");
        assert_eq!(counted.match_count, 1);
        assert!(counted.last_matched_at.is_some());

        // A staff reply clears the escalation.
        let replied = record_message(
            &pool,
            &coordinator,
            &conversation.id,
            MessageInput {
                sender_kind: Some("staff".to_string()),
                body: "Em cần tư vấn thêm phần nào không?".to_string(),
            },
        )
        .await
        .expect("staff reply");
        assert!(!replied.escalated);
        assert_eq!(replied.conversation.status, "open");
        assert_eq!(
            replied.message.staff_user_name.as_deref(),
            Some("coordinator")
        );

        // An unmatched question escalates again;
        // closing then blocks new messages until
        // reopened.
        let unmatched = record_message(
            &pool,
            &coordinator,
            &conversation.id,
            visitor("Trung tâm có chỗ để xe máy không ạ"),
        )
        .await
        .expect("unmatched visitor message");
        assert!(unmatched.bot_message.is_none());
        assert!(unmatched.escalated);
        let closed = close_conversation(&pool, &coordinator, &conversation.id)
            .await
            .expect("close conversation");
        assert_eq!(closed.status, "closed");
        assert!(closed.closed_at.is_some());
        let blocked = record_message(
            &pool,
            &coordinator,
            &conversation.id,
            visitor("hoc phi bao nhieu"),
        )
        .await
        .expect_err("closed conversation rejects messages");
        assert_eq!(blocked.code, "ADMISSIONS_CHATBOT_INVALID_TRANSITION");
        let reopened = reopen_conversation(&pool, &coordinator, &conversation.id)
            .await
            .expect("reopen conversation");
        assert_eq!(reopened.status, "open");
        assert!(reopened.closed_at.is_none());

        let (messages, total) = list_messages(&pool, &coordinator, &conversation.id, 20, 0)
            .await
            .expect("list messages");
        // Three visitor messages, one bot reply
        // and one staff reply; the message sent
        // to the closed conversation was rejected
        // and recorded nothing.
        assert_eq!(total, 5);
        assert_eq!(messages.len(), 5);
        assert_eq!(messages[0].sequence_no, 1);
        assert_eq!(messages[4].sequence_no, 5);

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.faqs_total, 1);
        assert_eq!(summary.faqs_published, 1);
        assert_eq!(summary.faq_matches_total, 1);
        assert_eq!(summary.conversations_total, 1);
        assert_eq!(summary.conversations_open, 1);
        assert_eq!(summary.messages_total, 5);
        assert_eq!(summary.visitor_messages, 3);
        assert_eq!(summary.bot_messages, 1);
        assert_eq!(summary.staff_messages, 1);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn faq_archive_freeze_and_manual_escalation() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        let faq = create_faq(&pool, &manager, tuition_faq())
            .await
            .expect("create FAQ");
        set_faq_status(
            &pool,
            &manager,
            &faq.id,
            FaqStatusInput {
                status: "published".to_string(),
            },
        )
        .await
        .expect("publish FAQ");
        // A published FAQ cannot be deleted
        // directly, and staying in place is not a
        // transition.
        let blocked = delete_faq(&pool, &manager, &faq.id)
            .await
            .expect_err("published FAQ cannot be deleted");
        assert_eq!(blocked.code, "ADMISSIONS_CHATBOT_INVALID_TRANSITION");
        let blocked = set_faq_status(
            &pool,
            &manager,
            &faq.id,
            FaqStatusInput {
                status: "published".to_string(),
            },
        )
        .await
        .expect_err("same status is not a transition");
        assert_eq!(blocked.code, "ADMISSIONS_CHATBOT_INVALID_TRANSITION");

        let archived = set_faq_status(
            &pool,
            &manager,
            &faq.id,
            FaqStatusInput {
                status: "archived".to_string(),
            },
        )
        .await
        .expect("archive FAQ");
        assert!(archived.archived_at.is_some());
        assert!(archived.published_at.is_none());
        // Archived FAQs are frozen and never
        // answer.
        let frozen = update_faq(&pool, &manager, &faq.id, tuition_faq())
            .await
            .expect_err("archived FAQ is frozen");
        assert_eq!(frozen.code, "ADMISSIONS_CHATBOT_INVALID_TRANSITION");
        let conversation = create_conversation(
            &pool,
            &coordinator,
            ConversationInput {
                channel: None,
                assigned_to: Some(fixture.coordinator_id.clone()),
            },
        )
        .await
        .expect("open assigned conversation");
        assert_eq!(conversation.channel, "internal");
        assert_eq!(
            conversation.assigned_to.as_deref(),
            Some(fixture.coordinator_id.as_str())
        );
        let escalated = record_message(
            &pool,
            &coordinator,
            &conversation.id,
            visitor("hoc phi khoa ielts bao nhieu"),
        )
        .await
        .expect("archived FAQ does not answer");
        assert!(escalated.bot_message.is_none());
        assert!(escalated.escalated);

        // Re-escalating needs an assignee handoff;
        // reviving the FAQ to draft clears the
        // archive stamp.
        let blocked = escalate_conversation(
            &pool,
            &coordinator,
            &conversation.id,
            EscalateInput { assigned_to: None },
        )
        .await
        .expect_err("bare re-escalation rejected");
        assert_eq!(blocked.code, "ADMISSIONS_CHATBOT_INVALID_TRANSITION");
        let handed = escalate_conversation(
            &pool,
            &manager,
            &conversation.id,
            EscalateInput {
                assigned_to: Some(fixture.manager_id.clone()),
            },
        )
        .await
        .expect("hand escalation to manager");
        assert_eq!(
            handed.assigned_to.as_deref(),
            Some(fixture.manager_id.as_str())
        );
        let revived = set_faq_status(
            &pool,
            &manager,
            &faq.id,
            FaqStatusInput {
                status: "draft".to_string(),
            },
        )
        .await
        .expect("revive FAQ to draft");
        assert!(revived.archived_at.is_none());
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn other_center_is_isolated() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");
        let other_manager = caller(&other, &other.manager_id, "ACADEMIC_MANAGER");

        let faq = create_faq(&pool, &manager, tuition_faq())
            .await
            .expect("create FAQ");
        set_faq_status(
            &pool,
            &manager,
            &faq.id,
            FaqStatusInput {
                status: "published".to_string(),
            },
        )
        .await
        .expect("publish FAQ");
        let conversation = create_conversation(
            &pool,
            &coordinator,
            ConversationInput {
                channel: Some("zalo".to_string()),
                assigned_to: None,
            },
        )
        .await
        .expect("open conversation");

        let hidden = get_faq(&pool, &other_manager, &faq.id)
            .await
            .expect_err("other center cannot see the FAQ");
        assert_eq!(hidden.code, "ADMISSIONS_CHATBOT_FAQ_NOT_FOUND");
        let hidden = get_conversation(&pool, &other_manager, &conversation.id)
            .await
            .expect_err("other center cannot see the conversation");
        assert_eq!(hidden.code, "ADMISSIONS_CHATBOT_CONVERSATION_NOT_FOUND");

        // The other center's bot never answers
        // from this center's published FAQ, and
        // the same question is free there.
        let other_conversation = create_conversation(
            &pool,
            &other_manager,
            ConversationInput {
                channel: Some("zalo".to_string()),
                assigned_to: None,
            },
        )
        .await
        .expect("open other conversation");
        let unmatched = record_message(
            &pool,
            &other_manager,
            &other_conversation.id,
            visitor("hoc phi khoa ielts bao nhieu"),
        )
        .await
        .expect("other center message");
        assert!(unmatched.bot_message.is_none());
        assert!(unmatched.escalated);
        create_faq(&pool, &other_manager, tuition_faq())
            .await
            .expect("same question in other center");
    }
}
