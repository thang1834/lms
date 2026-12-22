//! SQL repository for the admissions chatbot
//! (feature 69): every query is scoped by the
//! caller's `center_id`, and writes run inside
//! the service transaction together with their
//! audit rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

/// One FAQ of a center. The question, answer
/// and keywords are staff-authored content and
/// never enter an audit row.
#[derive(Debug, Clone)]
pub struct FaqRow {
    pub id: String,
    pub topic: String,
    pub question: String,
    pub answer: String,
    pub keywords: Vec<String>,
    pub status: String,
    pub priority: i32,
    pub match_count: i64,
    pub last_matched_at: Option<String>,
    pub published_at: Option<String>,
    pub archived_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One internal conversation. Only a channel
/// label, a status and an optional staff
/// assignee are stored -- no visitor name,
/// phone number or email exists to leak.
#[derive(Debug, Clone)]
pub struct ConversationRow {
    pub id: String,
    pub channel: String,
    pub status: String,
    pub assigned_to: Option<String>,
    pub assigned_to_name: Option<String>,
    pub messages_total: i64,
    pub visitor_messages: i64,
    pub bot_messages: i64,
    pub staff_messages: i64,
    pub escalated_at: Option<String>,
    pub closed_at: Option<String>,
    pub last_message_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One ledger message. A bot message cites the
/// FAQ it answered from and the match score.
#[derive(Debug, Clone)]
pub struct MessageRow {
    pub id: String,
    pub conversation_id: String,
    pub sequence_no: i64,
    pub sender_kind: String,
    pub body: String,
    pub matched_faq_id: Option<String>,
    pub matched_question: Option<String>,
    pub match_score: Option<i32>,
    pub staff_user_name: Option<String>,
    pub created_at: String,
}

/// Chatbot counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub faqs_total: i64,
    pub faqs_draft: i64,
    pub faqs_published: i64,
    pub faqs_archived: i64,
    pub faq_matches_total: i64,
    pub conversations_total: i64,
    pub conversations_open: i64,
    pub conversations_escalated: i64,
    pub conversations_closed: i64,
    pub messages_total: i64,
    pub visitor_messages: i64,
    pub bot_messages: i64,
    pub staff_messages: i64,
}

const FAQ_COLUMNS: &str = "f.id::text AS id, f.topic, f.question, \
    f.answer, f.keywords, f.status, f.priority, \
    f.match_count, \
    f.last_matched_at::text AS last_matched_at, \
    f.published_at::text AS published_at, \
    f.archived_at::text AS archived_at, \
    u.full_name AS created_by_name, \
    f.created_at::text AS created_at, \
    f.updated_at::text AS updated_at";

const FAQ_FROM: &str = "FROM admissions_chatbot_faqs f \
    LEFT JOIN users u ON u.id = f.created_by";

const CONVERSATION_COLUMNS: &str = "c.id::text AS id, c.channel, \
    c.status, c.assigned_to::text AS assigned_to, \
    a.full_name AS assigned_to_name, \
    (SELECT count(*) FROM admissions_chatbot_messages m \
     WHERE m.conversation_id = c.id \
       AND m.deleted_at IS NULL) AS messages_total, \
    (SELECT count(*) FROM admissions_chatbot_messages m \
     WHERE m.conversation_id = c.id \
       AND m.deleted_at IS NULL \
       AND m.sender_kind = 'visitor') AS visitor_messages, \
    (SELECT count(*) FROM admissions_chatbot_messages m \
     WHERE m.conversation_id = c.id \
       AND m.deleted_at IS NULL \
       AND m.sender_kind = 'bot') AS bot_messages, \
    (SELECT count(*) FROM admissions_chatbot_messages m \
     WHERE m.conversation_id = c.id \
       AND m.deleted_at IS NULL \
       AND m.sender_kind = 'staff') AS staff_messages, \
    c.escalated_at::text AS escalated_at, \
    c.closed_at::text AS closed_at, \
    c.last_message_at::text AS last_message_at, \
    u.full_name AS created_by_name, \
    c.created_at::text AS created_at, \
    c.updated_at::text AS updated_at";

const CONVERSATION_FROM: &str = "FROM admissions_chatbot_conversations c \
    LEFT JOIN users a ON a.id = c.assigned_to \
    LEFT JOIN users u ON u.id = c.created_by";

const MESSAGE_COLUMNS: &str = "m.id::text AS id, \
    m.conversation_id::text AS conversation_id, \
    m.sequence_no, m.sender_kind, m.body, \
    m.matched_faq_id::text AS matched_faq_id, \
    f.question AS matched_question, \
    m.match_score, \
    s.full_name AS staff_user_name, \
    m.created_at::text AS created_at";

const MESSAGE_FROM: &str = "FROM admissions_chatbot_messages m \
    LEFT JOIN admissions_chatbot_faqs f \
        ON f.id = m.matched_faq_id \
    LEFT JOIN users s ON s.id = m.staff_user_id";

fn faq_from_row(row: &sqlx::postgres::PgRow) -> Result<FaqRow, ApiError> {
    Ok(FaqRow {
        id: row.try_get("id")?,
        topic: row.try_get("topic")?,
        question: row.try_get("question")?,
        answer: row.try_get("answer")?,
        keywords: row.try_get("keywords")?,
        status: row.try_get("status")?,
        priority: row.try_get("priority")?,
        match_count: row.try_get("match_count")?,
        last_matched_at: row.try_get("last_matched_at")?,
        published_at: row.try_get("published_at")?,
        archived_at: row.try_get("archived_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn conversation_from_row(row: &sqlx::postgres::PgRow) -> Result<ConversationRow, ApiError> {
    Ok(ConversationRow {
        id: row.try_get("id")?,
        channel: row.try_get("channel")?,
        status: row.try_get("status")?,
        assigned_to: row.try_get("assigned_to")?,
        assigned_to_name: row.try_get("assigned_to_name")?,
        messages_total: row.try_get("messages_total")?,
        visitor_messages: row.try_get("visitor_messages")?,
        bot_messages: row.try_get("bot_messages")?,
        staff_messages: row.try_get("staff_messages")?,
        escalated_at: row.try_get("escalated_at")?,
        closed_at: row.try_get("closed_at")?,
        last_message_at: row.try_get("last_message_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn message_from_row(row: &sqlx::postgres::PgRow) -> Result<MessageRow, ApiError> {
    Ok(MessageRow {
        id: row.try_get("id")?,
        conversation_id: row.try_get("conversation_id")?,
        sequence_no: row.try_get("sequence_no")?,
        sender_kind: row.try_get("sender_kind")?,
        body: row.try_get("body")?,
        matched_faq_id: row.try_get("matched_faq_id")?,
        matched_question: row.try_get("matched_question")?,
        match_score: row.try_get("match_score")?,
        staff_user_name: row.try_get("staff_user_name")?,
        created_at: row.try_get("created_at")?,
    })
}

// ---------------------------------------------------------------------
// FAQs
// ---------------------------------------------------------------------

/// Whether another live FAQ of this center
/// already holds the question text, compared
/// case-insensitively like the unique index.
pub async fn question_taken(
    pool: &PgPool,
    center_id: &str,
    question: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM admissions_chatbot_faqs \
         WHERE center_id = $1::uuid \
           AND lower(question) = lower($2) \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR id <> $3::uuid)",
    )
    .bind(center_id)
    .bind(question)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_faqs(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    topic: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<FaqRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admissions_chatbot_faqs \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR topic = $3)",
    )
    .bind(center_id)
    .bind(status)
    .bind(topic)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FAQ_COLUMNS} {FAQ_FROM} \
         WHERE f.center_id = $1::uuid AND f.deleted_at IS NULL \
           AND ($2::text IS NULL OR f.status = $2) \
           AND ($3::text IS NULL OR f.topic = $3) \
         ORDER BY (f.status = 'published') DESC, \
                  f.priority ASC, f.created_at ASC, f.id ASC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(status)
    .bind(topic)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut faqs = Vec::with_capacity(rows.len());
    for row in &rows {
        faqs.push(faq_from_row(row)?);
    }
    Ok((faqs, total))
}

pub async fn get_faq(
    pool: &PgPool,
    center_id: &str,
    faq_id: &str,
) -> Result<Option<FaqRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FAQ_COLUMNS} {FAQ_FROM} \
         WHERE f.id = $1::uuid AND f.center_id = $2::uuid \
           AND f.deleted_at IS NULL"
    )))
    .bind(faq_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(faq_from_row).transpose()
}

/// Validated FAQ fields ready to persist.
pub struct FaqFields {
    pub topic: String,
    pub question: String,
    pub answer: String,
    pub keywords: Vec<String>,
    pub priority: i32,
}

pub async fn insert_faq_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &FaqFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO admissions_chatbot_faqs \
             (center_id, topic, question, answer, \
              keywords, priority, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, \
                 $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.topic)
    .bind(&fields.question)
    .bind(&fields.answer)
    .bind(&fields.keywords)
    .bind(fields.priority)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_faq_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    faq_id: &str,
    fields: &FaqFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE admissions_chatbot_faqs SET \
             topic = $3, question = $4, answer = $5, \
             keywords = $6, priority = $7, \
             updated_at = now(), updated_by = $8::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(faq_id)
    .bind(center_id)
    .bind(&fields.topic)
    .bind(&fields.question)
    .bind(&fields.answer)
    .bind(&fields.keywords)
    .bind(fields.priority)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one FAQ row and returns the fields the
/// lifecycle transitions decide on, so
/// concurrent transitions serialize per FAQ.
pub struct LockedFaq {
    pub topic: String,
    pub status: String,
    pub keywords_count: i64,
}

pub async fn lock_faq_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    faq_id: &str,
) -> Result<Option<LockedFaq>, ApiError> {
    let row = sqlx::query(
        "SELECT topic, status, \
                cardinality(keywords)::bigint AS keywords_count \
         FROM admissions_chatbot_faqs \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(faq_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedFaq {
            topic: row.try_get("topic")?,
            status: row.try_get("status")?,
            keywords_count: row.try_get("keywords_count")?,
        })
    })
    .transpose()
}

/// Moves one FAQ to a new lifecycle status,
/// stamping the publish/archive times where the
/// transition implies them and clearing the
/// stamp of the state it leaves.
pub async fn set_faq_status_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    faq_id: &str,
    status: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE admissions_chatbot_faqs SET \
             status = $3, \
             published_at = CASE WHEN $3 = 'published' \
                                 THEN now() ELSE NULL END, \
             archived_at = CASE WHEN $3 = 'archived' \
                                THEN now() ELSE NULL END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(faq_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_faq_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    faq_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE admissions_chatbot_faqs SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(faq_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// One published FAQ the matcher may answer
/// from, in deterministic tie-break order
/// (priority, then creation, then id).
pub struct MatchCandidate {
    pub id: String,
    pub question: String,
    pub answer: String,
    pub keywords: Vec<String>,
}

pub async fn published_candidates_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
) -> Result<Vec<MatchCandidate>, ApiError> {
    let rows = sqlx::query(
        "SELECT id::text AS id, question, answer, keywords \
         FROM admissions_chatbot_faqs \
         WHERE center_id = $1::uuid \
           AND status = 'published' \
           AND deleted_at IS NULL \
         ORDER BY priority ASC, created_at ASC, id ASC",
    )
    .bind(center_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut candidates = Vec::with_capacity(rows.len());
    for row in &rows {
        candidates.push(MatchCandidate {
            id: row.try_get("id")?,
            question: row.try_get("question")?,
            answer: row.try_get("answer")?,
            keywords: row.try_get("keywords")?,
        });
    }
    Ok(candidates)
}

/// Counts one bot answer on its FAQ.
pub async fn record_faq_match_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    faq_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE admissions_chatbot_faqs SET \
             match_count = match_count + 1, \
             last_matched_at = now() \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(faq_id)
    .bind(center_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Conversations and messages
// ---------------------------------------------------------------------

pub async fn list_conversations(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    channel: Option<&str>,
    assigned_to: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ConversationRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admissions_chatbot_conversations \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR channel = $3) \
           AND ($4::text IS NULL OR assigned_to = $4::uuid)",
    )
    .bind(center_id)
    .bind(status)
    .bind(channel)
    .bind(assigned_to)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CONVERSATION_COLUMNS} {CONVERSATION_FROM} \
         WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
           AND ($2::text IS NULL OR c.status = $2) \
           AND ($3::text IS NULL OR c.channel = $3) \
           AND ($4::text IS NULL OR c.assigned_to = $4::uuid) \
         ORDER BY (c.status = 'escalated') DESC, \
                  (c.status = 'open') DESC, \
                  c.last_message_at DESC NULLS LAST, \
                  c.created_at DESC, c.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(center_id)
    .bind(status)
    .bind(channel)
    .bind(assigned_to)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut conversations = Vec::with_capacity(rows.len());
    for row in &rows {
        conversations.push(conversation_from_row(row)?);
    }
    Ok((conversations, total))
}

pub async fn get_conversation(
    pool: &PgPool,
    center_id: &str,
    conversation_id: &str,
) -> Result<Option<ConversationRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CONVERSATION_COLUMNS} {CONVERSATION_FROM} \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL"
    )))
    .bind(conversation_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(conversation_from_row).transpose()
}

pub async fn insert_conversation_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    channel: &str,
    assigned_to: Option<&str>,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO admissions_chatbot_conversations \
             (center_id, channel, assigned_to, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3::uuid, \
                 $4::uuid, $4::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(channel)
    .bind(assigned_to)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Locks one conversation row and returns the
/// fields the transitions decide on, so message
/// sequence numbers and status changes
/// serialize per conversation.
pub struct LockedConversation {
    pub channel: String,
    pub status: String,
    pub assigned_to: Option<String>,
    pub next_sequence_no: i64,
}

pub async fn lock_conversation_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    conversation_id: &str,
) -> Result<Option<LockedConversation>, ApiError> {
    let row = sqlx::query(
        "SELECT c.channel, c.status, \
                c.assigned_to::text AS assigned_to, \
                (SELECT COALESCE(max(m.sequence_no), 0) + 1 \
                 FROM admissions_chatbot_messages m \
                 WHERE m.conversation_id = c.id \
                   AND m.deleted_at IS NULL) \
                    AS next_sequence_no \
         FROM admissions_chatbot_conversations c \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL FOR UPDATE OF c",
    )
    .bind(conversation_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedConversation {
            channel: row.try_get("channel")?,
            status: row.try_get("status")?,
            assigned_to: row.try_get("assigned_to")?,
            next_sequence_no: row.try_get("next_sequence_no")?,
        })
    })
    .transpose()
}

/// Whether the assignee is an active staff
/// account of this center holding a reader
/// role; anything else leaks nothing about
/// other centers' accounts.
pub async fn assignee_is_reader_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    assignee_user_id: &str,
) -> Result<bool, ApiError> {
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id \
             WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
               AND u.status = 'active' \
               AND r.code IN ('SUPER_ADMIN', \
                   'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'))",
    )
    .bind(assignee_user_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(ok)
}

/// Moves one conversation to a new status,
/// stamping or clearing the escalation/close
/// times and optionally replacing the assignee.
pub async fn set_conversation_state_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    conversation_id: &str,
    status: &str,
    assigned_to: Option<Option<&str>>,
) -> Result<(), ApiError> {
    let (replace_assignee, assignee) = match assigned_to {
        Some(value) => (true, value),
        None => (false, None),
    };
    sqlx::query(
        "UPDATE admissions_chatbot_conversations SET \
             status = $3, \
             escalated_at = CASE \
                 WHEN $3 = 'escalated' \
                     THEN COALESCE(escalated_at, now()) \
                 WHEN $3 = 'open' THEN NULL \
                 ELSE escalated_at END, \
             closed_at = CASE WHEN $3 = 'closed' \
                              THEN now() ELSE NULL END, \
             assigned_to = CASE WHEN $5 \
                                THEN $6::uuid \
                                ELSE assigned_to END, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(conversation_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .bind(replace_assignee)
    .bind(assignee)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Validated message fields ready to persist.
pub struct MessageFields {
    pub sequence_no: i64,
    pub sender_kind: String,
    pub body: String,
    pub matched_faq_id: Option<String>,
    pub match_score: Option<i32>,
    pub staff_user_id: Option<String>,
}

pub async fn insert_message_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    conversation_id: &str,
    fields: &MessageFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO admissions_chatbot_messages \
             (center_id, conversation_id, sequence_no, \
              sender_kind, body, matched_faq_id, \
              match_score, staff_user_id, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, \
                 $6::uuid, $7, $8::uuid, \
                 $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(conversation_id)
    .bind(fields.sequence_no)
    .bind(&fields.sender_kind)
    .bind(&fields.body)
    .bind(&fields.matched_faq_id)
    .bind(fields.match_score)
    .bind(&fields.staff_user_id)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE admissions_chatbot_conversations SET \
             last_message_at = now(), \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(conversation_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn list_messages(
    pool: &PgPool,
    center_id: &str,
    conversation_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MessageRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admissions_chatbot_messages \
         WHERE center_id = $1::uuid \
           AND conversation_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(conversation_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {MESSAGE_COLUMNS} {MESSAGE_FROM} \
         WHERE m.center_id = $1::uuid \
           AND m.conversation_id = $2::uuid \
           AND m.deleted_at IS NULL \
         ORDER BY m.sequence_no ASC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(conversation_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut messages = Vec::with_capacity(rows.len());
    for row in &rows {
        messages.push(message_from_row(row)?);
    }
    Ok((messages, total))
}

pub async fn get_message(
    pool: &PgPool,
    center_id: &str,
    message_id: &str,
) -> Result<Option<MessageRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {MESSAGE_COLUMNS} {MESSAGE_FROM} \
         WHERE m.id = $1::uuid AND m.center_id = $2::uuid \
           AND m.deleted_at IS NULL"
    )))
    .bind(message_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(message_from_row).transpose()
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM admissions_chatbot_faqs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS faqs_total, \
           (SELECT count(*) FROM admissions_chatbot_faqs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'draft') AS faqs_draft, \
           (SELECT count(*) FROM admissions_chatbot_faqs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'published') AS faqs_published, \
           (SELECT count(*) FROM admissions_chatbot_faqs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'archived') AS faqs_archived, \
           (SELECT COALESCE(sum(match_count), 0)::bigint \
            FROM admissions_chatbot_faqs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS faq_matches_total, \
           (SELECT count(*) \
            FROM admissions_chatbot_conversations \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) \
               AS conversations_total, \
           (SELECT count(*) \
            FROM admissions_chatbot_conversations \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'open') AS conversations_open, \
           (SELECT count(*) \
            FROM admissions_chatbot_conversations \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'escalated') \
               AS conversations_escalated, \
           (SELECT count(*) \
            FROM admissions_chatbot_conversations \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'closed') \
               AS conversations_closed, \
           (SELECT count(*) FROM admissions_chatbot_messages \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS messages_total, \
           (SELECT count(*) FROM admissions_chatbot_messages \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND sender_kind = 'visitor') \
               AS visitor_messages, \
           (SELECT count(*) FROM admissions_chatbot_messages \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND sender_kind = 'bot') AS bot_messages, \
           (SELECT count(*) FROM admissions_chatbot_messages \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND sender_kind = 'staff') AS staff_messages",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        faqs_total: row.try_get("faqs_total")?,
        faqs_draft: row.try_get("faqs_draft")?,
        faqs_published: row.try_get("faqs_published")?,
        faqs_archived: row.try_get("faqs_archived")?,
        faq_matches_total: row.try_get("faq_matches_total")?,
        conversations_total: row.try_get("conversations_total")?,
        conversations_open: row.try_get("conversations_open")?,
        conversations_escalated: row.try_get("conversations_escalated")?,
        conversations_closed: row.try_get("conversations_closed")?,
        messages_total: row.try_get("messages_total")?,
        visitor_messages: row.try_get("visitor_messages")?,
        bot_messages: row.try_get("bot_messages")?,
        staff_messages: row.try_get("staff_messages")?,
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
